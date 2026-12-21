use crate::config::{IndexMode, private_dir, tool_path};
use crate::files::{MAX_FILE, Root, check_path, codec, digest, nonce, sensitive};
use crate::graph;
use crate::protocol::{Result, parse_args};
use crate::symbols::{self, Symbol};
use globset::Glob;
use ignore::WalkBuilder;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_ITEMS: usize = 100_000;
const MAX_SCAN: u64 = 256 * 1024 * 1024;
const GENERATED: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    ".next",
    ".cache",
    ".dart_tool",
    ".gradle",
    ".venv",
    "__pycache__",
];

#[derive(Clone, PartialEq, Eq)]
struct Entry {
    stamp: String,
    size: u64,
}

impl Entry {
    fn from_metadata(md: &std::fs::Metadata) -> Option<Self> {
        if !md.is_file() || md.len() > MAX_FILE as u64 {
            return None;
        }
        let mut stamp = format!("{}:{:?}", md.len(), md.modified().ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if md.nlink() != 1 {
                return None;
            }
            stamp.push_str(&format!(":{}:{}:{}", md.ino(), md.ctime(), md.ctime_nsec()));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if md.file_attributes() & 0x400 != 0 {
                return None;
            }
            stamp.push_str(&format!(":{}", md.creation_time()));
        }
        Some(Self {
            stamp,
            size: md.len(),
        })
    }
}

#[derive(Default)]
struct Pending {
    paths: HashSet<String>,
    rescan: bool,
}

impl Pending {
    fn record(&mut self, root: &Path, event: notify::Result<notify::Event>) {
        if self.rescan {
            return;
        }
        let Ok(event) = event else {
            self.rescan = true;
            return;
        };
        if event.need_rescan() || event.paths.is_empty() {
            self.rescan = true;
            return;
        }
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        for path in event.paths {
            let Some(rel) = tool_path(&path)
                .strip_prefix(tool_path(root))
                .ok()
                .and_then(Path::to_str)
            else {
                self.rescan = true;
                break;
            };
            if rel.is_empty() || self.paths.len() >= 2048 {
                self.rescan = true;
                break;
            }
            let rel = if cfg!(windows) {
                rel.replace('\\', "/")
            } else {
                rel.to_owned()
            };
            if check_path(&rel).is_err() || rel.split('/').any(|part| GENERATED.contains(&part)) {
                continue;
            }
            self.paths.insert(rel);
        }
    }
}

pub struct Index {
    conn: Connection,
    mode: IndexMode,
    files: BTreeMap<String, Entry>,
    revision: String,
    dirty: Arc<Mutex<Pending>>,
    changed: HashSet<String>,
    watcher: Option<RecommendedWatcher>,
    last_scan: Option<Instant>,
    skipped: usize,
    sync_skipped: usize,
    without_symbols: usize,
    limited: bool,
    indexed: bool,
    pending_index: bool,
    data_version: i64,
    graph: Option<Value>,
}

#[derive(Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
enum Kind {
    File,
    Symbol,
    #[default]
    Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    #[serde(default)]
    kind: Kind,
    #[serde(default)]
    query: String,
    glob: Option<String>,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    ignore_case: bool,
    #[serde(default)]
    refresh: bool,
    #[serde(default)]
    offset: usize,
    revision: Option<String>,
    start_path: Option<String>,
    if_result_sha256: Option<String>,
    limit: Option<usize>,
    encoding: Option<String>,
}

impl Search {
    // Symbol names are exact slices of the indexed source. A literal hit in
    // the source is necessary, but the parsed declaration must still match.
    fn uses_fts(&self) -> bool {
        matches!(self.kind, Kind::Text | Kind::Symbol)
            && !self.ignore_case
            && !self.regex
            && self.query.chars().nth(2).is_some()
            && self.encoding.as_deref().unwrap_or("utf-8") == "utf-8"
    }
}

fn db_err(_: rusqlite::Error) -> &'static str {
    "index_failed"
}

impl Index {
    pub fn new(root: &Root, state: &Path, mode: IndexMode) -> Result<Self> {
        let conn = if mode == IndexMode::Memory {
            Connection::open_in_memory()
        } else {
            private_dir(state)?;
            let path = state.join("files-v1.sqlite");
            if path.is_symlink() {
                return Err("unsafe_state");
            }
            Connection::open(path)
        }
        .map_err(db_err)?;
        conn.busy_timeout(Duration::from_secs(3)).map_err(db_err)?;
        conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;
            CREATE TABLE IF NOT EXISTS files(id INTEGER PRIMARY KEY, path TEXT UNIQUE NOT NULL, stamp TEXT NOT NULL, hash TEXT NOT NULL, symbols TEXT);").map_err(db_err)?;
        if mode == IndexMode::Fts {
            conn.execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS grams USING fts5(body,content='',contentless_delete=1,tokenize='trigram case_sensitive 1');").map_err(db_err)?;
        }
        graph::init(&conn)?;
        let data_version = conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(db_err)?;
        let dirty = Arc::new(Mutex::new(Pending::default()));
        let changed = dirty.clone();
        let watched = root.path.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            changed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record(&watched, event);
        })
        .ok()
        .and_then(|mut w| {
            w.watch(&root.path, RecursiveMode::Recursive)
                .ok()
                .map(|_| w)
        });
        Ok(Self {
            conn,
            mode,
            files: BTreeMap::new(),
            revision: nonce()?,
            dirty,
            changed: HashSet::new(),
            watcher,
            last_scan: None,
            skipped: 0,
            sync_skipped: 0,
            without_symbols: 0,
            limited: false,
            indexed: false,
            pending_index: false,
            data_version,
            graph: None,
        })
    }

    pub fn invalidate(&self) {
        self.dirty.lock().unwrap_or_else(|e| e.into_inner()).rescan = true;
    }

    fn settle_dirty(&self, root: &Root) -> bool {
        let mut p = self.dirty.lock().unwrap_or_else(|e| e.into_inner());
        if p.rescan {
            return true;
        }
        if !cfg!(windows) && !p.paths.is_empty() && p.paths.len() <= 64 {
            p.paths.retain(|path| {
                if self.changed.contains(path)
                    || matches!(path.rsplit('/').next(), Some(".ignore" | ".gitignore"))
                {
                    return true;
                }
                let Some(old) = self.files.get(path) else {
                    return true;
                };
                std::fs::symlink_metadata(root.path.join(path))
                    .ok()
                    .and_then(|md| Entry::from_metadata(&md))
                    .as_ref()
                    != Some(old)
            });
        }
        !p.paths.is_empty()
    }

    pub fn status(&self) -> Value {
        let dirty = {
            let p = self.dirty.lock().unwrap_or_else(|e| e.into_inner());
            p.rescan || !p.paths.is_empty()
        };
        json!({"index":self.mode,"watching":self.watcher.is_some(),"files":self.files.len(),
            "indexed":self.indexed,"dirty":dirty,"skipped":self.skipped+self.sync_skipped,
            "incomplete":self.limited||self.pending_index,"revision":self.revision,"graph":self.graph})
    }

    fn scan(&mut self, root: &Root, force: bool, until: Instant) -> Result<()> {
        let mut dirty = std::mem::take(&mut *self.dirty.lock().unwrap_or_else(|e| e.into_inner()));
        let version = self
            .conn
            .query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
            .map_err(db_err)?;
        if self.data_version != version {
            self.data_version = version;
            self.indexed = false;
            self.revision = nonce()?;
            dirty.rescan = true;
        }
        // File notifications can be coalesced. Reconcile the tree periodically,
        // and on creates, renames, removals or ignore-file changes.
        if !force
            && !dirty.rescan
            && !self.limited
            && self.last_scan.is_some_and(|t| {
                t.elapsed() < Duration::from_secs(if self.watcher.is_some() { 15 } else { 1 })
            })
        {
            let mut reconcile = false;
            let mut altered = false;
            for p in &dirty.paths {
                let Some(old) = self.files.get_mut(p) else {
                    reconcile = true;
                    break;
                };
                if matches!(p.rsplit('/').next(), Some(".ignore" | ".gitignore")) {
                    reconcile = true;
                    break;
                }
                let Some(fresh) = std::fs::symlink_metadata(root.path.join(p))
                    .ok()
                    .and_then(|md| Entry::from_metadata(&md))
                else {
                    reconcile = true;
                    break;
                };
                if *old != fresh || cfg!(windows) {
                    *old = fresh;
                    if cfg!(windows) {
                        self.changed.insert(p.clone());
                    }
                    altered = true;
                    self.indexed = false;
                }
            }
            if altered {
                self.revision = nonce()?;
            }
            if !reconcile {
                return Ok(());
            }
        }
        let mut found = BTreeMap::new();
        let mut skipped = 0;
        let mut limited = false;
        let mut walker = WalkBuilder::new(&root.path);
        walker
            .hidden(false)
            .follow_links(false)
            .parents(false)
            .git_global(false)
            .git_exclude(false)
            .max_depth(Some(64))
            .sort_by_file_name(|a, b| a.cmp(b))
            .filter_entry(|e| {
                e.depth() == 0
                    || (!e.path_is_symlink()
                        && e.file_name().to_str().is_some_and(|name| {
                            check_path(name).is_ok()
                                && !(e.file_type().is_some_and(|f| f.is_dir())
                                    && GENERATED.contains(&name))
                        }))
            });
        for (i, entry) in walker.build().enumerate() {
            if i >= MAX_ITEMS || Instant::now() >= until {
                limited = true;
                break;
            }
            let Ok(e) = entry else {
                skipped += 1;
                continue;
            };
            if !e.file_type().is_some_and(|f| f.is_file()) {
                continue;
            }
            let Some(rel) = e
                .path()
                .strip_prefix(&root.path)
                .ok()
                .and_then(Path::to_str)
            else {
                skipped += 1;
                continue;
            };
            let path = if cfg!(windows) {
                rel.replace('\\', "/")
            } else {
                rel.to_owned()
            };
            if check_path(&path).is_err() {
                continue;
            }
            let Ok(md) = e.metadata() else {
                skipped += 1;
                continue;
            };
            let Some(entry) = Entry::from_metadata(&md) else {
                skipped += 1;
                continue;
            };
            found.insert(path, entry);
        }
        self.changed.retain(|p| found.contains_key(p));
        if cfg!(windows) {
            self.changed.extend(
                dirty
                    .paths
                    .iter()
                    .filter(|p| found.contains_key(*p))
                    .cloned(),
            );
        }
        if found != self.files || force || self.last_scan.is_none() || !self.changed.is_empty() {
            self.revision = nonce()?;
            self.indexed = false;
        }
        self.files = found;
        self.skipped = skipped;
        self.limited = limited;
        self.last_scan = Some(Instant::now());
        Ok(())
    }

    fn sync(&mut self, root: &Root, force: bool, until: Instant) -> Result<()> {
        if self.indexed && !force {
            return Ok(());
        }
        let fts = self.mode == IndexMode::Fts;
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_err)?;
        if force {
            // A forced refresh may span more than one bounded request. Mark
            // all old rows stale before the first batch so later calls resume.
            tx.execute("UPDATE files SET stamp=''", [])
                .map_err(db_err)?;
        }
        let mut known = {
            let mut stmt = tx
                .prepare("SELECT path,id,stamp,hash='',symbols IS NULL FROM files")
                .map_err(db_err)?;
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, bool>(4)?,
                    ),
                ))
            })
            .map_err(db_err)?
            .collect::<rusqlite::Result<HashMap<_, _>>>()
            .map_err(db_err)?
        };
        let mut scanned = 0;
        let mut skipped = 0;
        let mut without_symbols = 0;
        let mut complete = true;
        let mut processed = Vec::new();
        for (path, entry) in &self.files {
            if Instant::now() >= until {
                complete = false;
                break;
            }
            if !self.changed.contains(path)
                && let Some((_, s, ignore, missing)) = known.get(path)
                && s == &entry.stamp
            {
                skipped += usize::from(*ignore);
                without_symbols += usize::from(!ignore && *missing);
                known.remove(path);
                continue;
            }
            scanned += entry.size;
            if scanned > MAX_SCAN {
                complete = false;
                break;
            }
            if let Some((id, _, _, _)) = known.remove(path) {
                if fts {
                    tx.execute("DELETE FROM grams WHERE rowid=?", [id])
                        .map_err(db_err)?;
                }
                tx.execute("DELETE FROM files WHERE id=?", [id])
                    .map_err(db_err)?;
            }
            let doc = match root.read(path, "utf-8") {
                Ok(doc) => doc,
                Err(
                    "binary_or_large" | "undecodable" | "sensitive" | "linked_file"
                    | "mount_denied" | "link_denied",
                ) => {
                    // Remember only the stamp, never text or a digest of skipped content.
                    tx.execute(
                        "INSERT INTO files(path,stamp,hash) VALUES(?,?,'')",
                        params![path, entry.stamp],
                    )
                    .map_err(db_err)?;
                    if self.changed.contains(path) {
                        processed.push(path.clone());
                    }
                    skipped += 1;
                    continue;
                }
                Err(_) => {
                    // A transient I/O failure must not leave a stale candidate
                    // or permanently exclude this path from the index.
                    skipped += 1;
                    complete = false;
                    continue;
                }
            };
            let analysis = symbols::analyze(path, &doc.text).ok();
            let symbols = analysis
                .as_ref()
                .and_then(|s| serde_json::to_string(&s.symbols).ok());
            without_symbols += usize::from(symbols.is_none());
            tx.execute(
                "INSERT INTO files(path,stamp,hash,symbols) VALUES(?,?,?,?)",
                params![path, entry.stamp, doc.sha, symbols],
            )
            .map_err(db_err)?;
            let file_id = tx.last_insert_rowid();
            if let Some(facts) = analysis {
                graph::insert(&tx, file_id, path, &facts)?;
            }
            if fts {
                tx.execute(
                    "INSERT INTO grams(rowid,body) VALUES(?,?)",
                    params![file_id, doc.text],
                )
                .map_err(db_err)?;
            }
            if self.changed.contains(path) {
                processed.push(path.clone());
            }
        }
        for (p, (id, _, _, _)) in known {
            if self.limited || (!complete && self.files.contains_key(&p)) {
                continue;
            }
            if fts {
                tx.execute("DELETE FROM grams WHERE rowid=?", [id])
                    .map_err(db_err)?;
            }
            tx.execute("DELETE FROM files WHERE id=?", [id])
                .map_err(db_err)?;
        }
        let graph = graph::summary(&tx)?;
        tx.commit().map_err(db_err)?;
        self.graph = Some(graph);
        for p in processed {
            self.changed.remove(&p);
        }
        self.indexed = complete && !self.limited;
        self.pending_index = !complete;
        self.sync_skipped = skipped;
        self.without_symbols = without_symbols;
        Ok(())
    }

    pub fn refresh(&mut self, root: &Root) -> Result<Value> {
        let end = Instant::now() + Duration::from_secs(20);
        self.scan(root, true, end)?;
        self.sync(root, true, end)?;
        self.settle_dirty(root);
        Ok(self.status())
    }

    pub fn graph(&mut self, root: &Root, args: Value) -> Result<Value> {
        let query = graph::Query::parse(args)?;
        let end = Instant::now() + Duration::from_secs(18);
        self.scan(root, false, end)?;
        self.sync(root, false, end)?;
        // Don't join stale nodes left by a partial incremental rebuild.
        if !self.indexed {
            return Ok(
                json!({"revision":self.revision,"roots":[],"nodes":[],"edges":[],"incomplete":true}),
            );
        }
        let pending = self.settle_dirty(root)
            || self
                .graph
                .as_ref()
                .is_some_and(|g| g["truncated_files"] != 0);
        let tx = self.conn.transaction().map_err(db_err)?;
        let version = tx
            .query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
            .map_err(db_err)?;
        if version != self.data_version {
            return Err("stale_cursor");
        }
        graph::query(&tx, query, &self.revision, pending)
    }

    fn candidates(&self, s: &Search) -> Result<Option<HashSet<String>>> {
        if self.mode != IndexMode::Fts || !self.indexed || !s.uses_fts() {
            return Ok(None);
        }
        let phrase = format!("\"{}\"", s.query.replace('"', "\"\""));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT path FROM files WHERE id IN(SELECT rowid FROM grams WHERE grams MATCH ?1)
                 AND (?2=0 OR symbols IS NOT NULL)",
            )
            .map_err(db_err)?;
        let set = stmt
            .query_map(params![phrase, s.kind == Kind::Symbol], |r| {
                r.get::<_, String>(0)
            })
            .map_err(db_err)?
            .collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(db_err)?;
        Ok(Some(set))
    }

    pub fn search(&mut self, root: &Root, args: Value) -> Result<Value> {
        self.search_bounded(root, args, MAX_SCAN)
    }

    fn search_bounded(&mut self, root: &Root, args: Value, scan_limit: u64) -> Result<Value> {
        let req: Search = parse_args(args)?;
        let limit = req.limit.unwrap_or(30);
        if req.query.len() > 1024
            || (req.query.is_empty() && req.kind == Kind::Text)
            || req.query.chars().any(char::is_control)
            || sensitive(&req.query)
            || !(1..=150).contains(&limit)
            || req
                .if_result_sha256
                .as_deref()
                .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("invalid_query");
        }
        if let Some(path) = &req.start_path {
            check_path(path)?;
        }
        let glob = req
            .glob
            .as_ref()
            .map(|v| {
                if v.len() > 512 {
                    Err("invalid_glob")
                } else {
                    Glob::new(v)
                        .map(|g| g.compile_matcher())
                        .map_err(|_| "invalid_glob")
                }
            })
            .transpose()?;
        let pattern = if req.regex {
            req.query.clone()
        } else {
            regex::escape(&req.query)
        };
        let matcher = regex::RegexBuilder::new(&pattern)
            .case_insensitive(req.ignore_case)
            .size_limit(1024 * 1024)
            .build()
            .map_err(|_| "invalid_regex")?;
        let until = Instant::now() + Duration::from_secs(20);
        self.scan(root, req.refresh, until)?;
        if (req.offset != 0 || req.start_path.is_some())
            && req.revision.as_ref() != Some(&self.revision)
        {
            return Err("stale_cursor");
        }
        let encoding = req.encoding.as_deref().unwrap_or("utf-8");
        codec(encoding)?;
        if req.kind == Kind::Symbol && encoding != "utf-8" {
            return Err("symbols_require_utf8");
        }
        if req.kind == Kind::Symbol
            || (self.mode == IndexMode::Fts && (req.uses_fts() || req.refresh))
        {
            self.sync(root, req.refresh, until - Duration::from_secs(8))?;
        }
        let candidates = self.candidates(&req)?;
        let mut budget = 16000usize;
        let mut rows = Vec::new();
        let mut seen = 0;
        let mut more = false;
        let mut limited = self.limited || (req.kind == Kind::Symbol && self.pending_index);
        let mut resume = None;
        let mut skipped = self.skipped
            + if candidates.is_some() {
                // Count unsupported files independently of query matches. A
                // symbol-only grant must not expose hits in a text-only file.
                self.sync_skipped
                    + if req.kind == Kind::Symbol {
                        self.without_symbols
                    } else {
                        0
                    }
            } else {
                0
            };
        let mut scanned = 0;
        let mut emit = |row: Value| {
            seen += 1;
            if seen <= req.offset {
                return true;
            }
            let cost = row.to_string().len();
            if rows.len() >= limit || (cost > budget && !rows.is_empty()) {
                more = true;
                return false;
            }
            budget = budget.saturating_sub(cost);
            rows.push(row);
            true
        };
        let mut stmt = self
            .conn
            .prepare_cached("SELECT symbols FROM files WHERE path=? AND stamp=?")
            .map_err(db_err)?;
        'files: for (p, e) in self
            .files
            .range(req.start_path.clone().unwrap_or_default()..)
        {
            if Instant::now() >= until {
                limited = true;
                resume = Some(p);
                break;
            }
            if glob.as_ref().is_some_and(|g| !g.is_match(p))
                || candidates.as_ref().is_some_and(|c| !c.contains(p))
            {
                continue;
            }
            match req.kind {
                Kind::File => {
                    if matcher.is_match(p) && !emit(json!({"path":p,"bytes":e.size})) {
                        break;
                    }
                }
                Kind::Symbol => {
                    let raw = if self.changed.contains(p) {
                        None
                    } else {
                        stmt.query_row(params![p, e.stamp], |r| r.get::<_, Option<String>>(0))
                            .optional()
                            .map_err(db_err)?
                            .flatten()
                    };
                    let Some(raw) = raw else {
                        skipped += 1;
                        continue;
                    };
                    let symbols: Vec<Symbol> =
                        serde_json::from_str(&raw).map_err(|_| "index_failed")?;
                    for sym in symbols {
                        if matcher.is_match(&sym.name)
                            && !emit(
                                json!({"path":p,"name":sym.name,"kind":sym.kind,"line":sym.line,"end_line":sym.end_line}),
                            )
                        {
                            break 'files;
                        }
                    }
                }
                Kind::Text => {
                    scanned += e.size;
                    if scanned > scan_limit {
                        limited = true;
                        resume = Some(p);
                        break;
                    }
                    let Ok(doc) = root.read(p, encoding) else {
                        skipped += 1;
                        continue;
                    };
                    if !req.regex && !matcher.is_match(&doc.text) {
                        continue;
                    }
                    for (i, l) in doc.text.lines().enumerate() {
                        let Some(m) = matcher.find(l) else {
                            continue;
                        };
                        let before = &l[..m.start()];
                        let offset = before.char_indices().rev().nth(80).map_or(0, |(n, _)| n);
                        let excerpt: String = l[offset..].chars().take(320).collect();
                        if !emit(
                            json!({"path":p,"line":i+1,"column":before.encode_utf16().count()+1,"text":excerpt}),
                        ) {
                            break 'files;
                        }
                    }
                }
            }
        }
        let mut result = json!({"revision":self.revision,"rows":rows,"skipped":skipped,"incomplete":limited||self.settle_dirty(root)});
        if more {
            result["next_offset"] = json!(seen - 1);
        } else if let Some(path) = resume {
            result["next_path"] = json!(path);
            result["next_offset"] = json!(req.offset.saturating_sub(seen));
        }
        let hash = digest(result.to_string().as_bytes());
        if result["incomplete"] == false && req.if_result_sha256.as_ref() == Some(&hash) {
            return Ok(json!({"revision":self.revision,"unchanged":true,"result_sha256":hash}));
        }
        result["result_sha256"] = json!(hash);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_cursor_resumes_at_first_unscanned_file() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["a", "b", "c"] {
            std::fs::write(dir.path().join(file), "ok\n").unwrap();
        }
        let root = Root::new(&dir.path().canonicalize().unwrap()).unwrap();
        let mut idx = Index::new(&root, dir.path(), IndexMode::Memory).unwrap();
        let mut query = json!({"query":"ok"});
        for (file, next) in [("a", Some("b")), ("b", Some("c")), ("c", None)] {
            let page = idx.search_bounded(&root, query, 3).unwrap();
            assert_eq!(page["rows"][0]["path"], file);
            assert_eq!(page["next_path"].as_str(), next);
            query = json!({"query":"ok","start_path":next,"offset":page["next_offset"],"revision":page["revision"]});
        }
    }

    #[test]
    fn scan_only_queries_defer_fts_and_symbol_candidates_still_require_declarations() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn alpha() { /* needle */ }\n").unwrap();
        std::fs::write(dir.path().join("b.rs"), "fn needle() {}\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "privateHit\n").unwrap();
        let root = Root::new(&dir.path().canonicalize().unwrap()).unwrap();
        let state = tempfile::tempdir().unwrap();
        let mut idx = Index::new(&root, state.path(), IndexMode::Fts).unwrap();
        for query in [
            json!({"query":"^fn", "regex":true}),
            json!({"query":"fn"}),
            json!({"query":"NEEDLE", "ignore_case":true}),
        ] {
            let r = idx.search(&root, query).unwrap();
            assert_eq!(r["rows"].as_array().unwrap().len(), 2);
            assert!(!idx.indexed);
        }
        let hit = idx
            .search(&root, json!({"kind":"symbol","query":"needle"}))
            .unwrap();
        assert!(idx.indexed);
        assert_eq!(hit["rows"].as_array().unwrap().len(), 1);
        assert_eq!(hit["rows"][0]["path"], "b.rs");
        let req: Search = parse_args(json!({"kind":"symbol","query":"alpha"})).unwrap();
        assert_eq!(
            idx.candidates(&req).unwrap().unwrap(),
            HashSet::from(["a.rs".to_owned()])
        );
        for word in ["privateHit", "notHere"] {
            let page = idx
                .search(&root, json!({"kind":"symbol","query":word}))
                .unwrap();
            assert_eq!(page["rows"], json!([]));
            assert_eq!(page["skipped"], 1);
        }
    }

    #[test]
    fn reopening_v1_index_rebuilds_unchanged_sources_with_current_symbol_rules() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Main.JAVA"),
            "class Main { void hello() {} }",
        )
        .unwrap();
        let root = Root::new(&dir.path().canonicalize().unwrap()).unwrap();
        for mode in [IndexMode::Sqlite, IndexMode::Fts] {
            let state = tempfile::tempdir().unwrap();
            let mut old = Index::new(&root, state.path(), mode).unwrap();
            old.refresh(&root).unwrap();
            // The old parser stored a matching file stamp but no declarations
            // for uppercase extensions. No filesystem event follows an upgrade.
            old.conn.execute_batch(
                "UPDATE files SET symbols=NULL; DELETE FROM graph_nodes; PRAGMA user_version=1;",
            ).unwrap();
            drop(old);
            let mut reopened = Index::new(&root, state.path(), mode).unwrap();
            let page = reopened
                .search(&root, json!({"kind":"symbol","query":"hello"}))
                .unwrap();
            assert_eq!(page["rows"][0]["path"], "Main.JAVA", "{page}");
            assert_eq!(reopened.status()["graph"]["symbols"], 2);
            drop(reopened);
            let current = Index::new(&root, state.path(), mode).unwrap();
            let stamp: String = current
                .conn
                .query_row(
                    "SELECT stamp FROM files WHERE path='Main.JAVA'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(!stamp.is_empty(), "a current cache should be reused");
        }
    }

    #[test]
    fn transient_read_failure_is_retried_before_using_fts_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.rs");
        std::fs::write(&path, "fn retry(){}").unwrap();
        let root = Root::new(&dir.path().canonicalize().unwrap()).unwrap();
        let state = tempfile::tempdir().unwrap();
        let mut idx = Index::new(&root, state.path(), IndexMode::Fts).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        idx.scan(&root, false, deadline).unwrap();
        std::fs::remove_file(&path).unwrap();
        idx.sync(&root, false, deadline).unwrap();
        assert!(!idx.indexed && idx.pending_index);
        std::fs::write(&path, "fn retry(){}").unwrap();
        idx.sync(&root, false, deadline).unwrap();
        assert!(idx.indexed);
        assert_eq!(
            idx.search(&root, json!({"query":"retry"})).unwrap()["rows"][0]["path"],
            "x.rs"
        );
    }

    #[test]
    fn settle_dirty_clears_unchanged_paths_but_preserves_real_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "fn alpha() {}\n").unwrap();
        let root = Root::new(&dir.path().canonicalize().unwrap()).unwrap();
        let mut idx = Index::new(&root, dir.path(), IndexMode::Memory).unwrap();
        let first = idx.search(&root, json!({"query":"alpha"})).unwrap();
        assert_eq!(first["incomplete"], false);

        idx.dirty.lock().unwrap().paths.insert("a.rs".to_owned());
        let same = idx
            .search(
                &root,
                json!({"query":"alpha","if_result_sha256":first["result_sha256"]}),
            )
            .unwrap();
        if cfg!(windows) {
            // The Windows watcher forces a content recheck even when the file
            // stamp matches because modification timestamps can be preserved.
            assert_ne!(same["revision"], first["revision"]);
            assert_eq!(same["rows"], first["rows"]);
        } else {
            assert_eq!(same["unchanged"], true);
        }

        std::fs::write(&file, "fn updated() {}\n").unwrap();
        idx.dirty.lock().unwrap().paths.insert("a.rs".to_owned());
        assert!(idx.settle_dirty(&root));
        let updated = idx.search(&root, json!({"query":"updated"})).unwrap();
        assert_eq!(updated["rows"][0]["path"], "a.rs");

        idx.dirty.lock().unwrap().paths.insert("new.rs".to_owned());
        assert!(idx.settle_dirty(&root));

        idx.dirty.lock().unwrap().paths.clear();
        idx.dirty
            .lock()
            .unwrap()
            .paths
            .insert(".gitignore".to_owned());
        assert!(idx.settle_dirty(&root));
    }
}
