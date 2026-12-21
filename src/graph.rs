//! Bounded, declaration-only project graph. Identifier links are resolved
//! against the current snapshot, so replacing a file never requires rewriting
//! its callers. No snippet, arbitrary literal, or external target is returned.
use crate::files::{check_path, digest, sensitive};
use crate::protocol::{Result, parse_args};
use crate::symbols::{SourceMap, language_id};
use rusqlite::{Connection, Row, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;

fn db_err(_: rusqlite::Error) -> &'static str {
    "index_failed"
}

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS graph_nodes(
            id INTEGER PRIMARY KEY, file INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
            family TEXT NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL, owner TEXT,
            line INTEGER NOT NULL, last INTEGER NOT NULL, parent INTEGER,
            lang TEXT NOT NULL, truncated INTEGER NOT NULL DEFAULT 0);
        CREATE INDEX IF NOT EXISTS graph_symbol ON graph_nodes(name, family);
        CREATE INDEX IF NOT EXISTS graph_file ON graph_nodes(file, name);
        CREATE INDEX IF NOT EXISTS graph_parent ON graph_nodes(parent);
        CREATE TABLE IF NOT EXISTS graph_refs(
            src INTEGER NOT NULL REFERENCES graph_nodes(id) ON DELETE CASCADE,
            family TEXT NOT NULL, target TEXT NOT NULL, qualifier TEXT,
            kind TEXT NOT NULL, line INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS graph_src ON graph_refs(src);
        CREATE INDEX IF NOT EXISTS graph_target ON graph_refs(target, family);
    ",
    )
    .map_err(db_err)?;
    // Version 2 re-parses unchanged files once for the new declaration filters,
    // case-insensitive extensions and call qualifiers. Bounded sync can resume
    // unfinished rows using the same invalid stamp as a manual refresh.
    if db
        .query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
        .map_err(db_err)?
        < 2
    {
        db.execute_batch(
            "BEGIN IMMEDIATE; UPDATE files SET stamp=''; PRAGMA user_version=2; COMMIT;",
        )
        .map_err(db_err)?;
    }
    Ok(())
}

fn family(lang: &str) -> &str {
    match lang {
        "vue" | "javascript" | "typescript" | "typescriptreact" => "js",
        "java" | "kotlin" | "scala" => "jvm",
        "c" | "cpp" => "c",
        _ => lang,
    }
}

pub fn insert(db: &Connection, file: i64, path: &str, facts: &SourceMap) -> Result<()> {
    let lang = language_id(path)?;
    let family = family(lang);
    let module = Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(path);
    let mut nodes = db
        .prepare_cached(
            "INSERT INTO graph_nodes(file,family,name,kind,owner,line,last,parent,lang,truncated)
         VALUES(?,?,?,?,?,?,?,?,?,?)",
        )
        .map_err(db_err)?;
    let mut ids = Vec::with_capacity(facts.symbols.len() + 1);
    nodes
        .execute(params![
            file,
            family,
            module,
            "file",
            None::<&str>,
            1,
            1,
            None::<i64>,
            lang,
            facts.truncated
        ])
        .map_err(db_err)?;
    ids.push(db.last_insert_rowid());
    for (sym, parent) in facts.symbols.iter().zip(&facts.parents) {
        let owner = parent
            .checked_sub(1)
            .map(|i| facts.symbols[i].name.as_str());
        nodes
            .execute(params![
                file,
                family,
                sym.name,
                sym.kind,
                owner,
                sym.line as i64,
                sym.end_line as i64,
                ids[*parent],
                lang,
                false
            ])
            .map_err(db_err)?;
        ids.push(db.last_insert_rowid());
    }
    let mut refs = db
        .prepare_cached(
            "INSERT INTO graph_refs(src,family,target,qualifier,kind,line) VALUES(?,?,?,?,?,?)",
        )
        .map_err(db_err)?;
    let mut seen = HashSet::new();
    for link in &facts.refs {
        if seen.insert((
            link.source,
            &link.target,
            &link.qualifier,
            link.kind,
            link.line,
        )) {
            refs.execute(params![
                ids[link.source],
                family,
                link.target,
                link.qualifier,
                link.kind,
                link.line as i64
            ])
            .map_err(db_err)?;
        }
    }
    Ok(())
}

pub fn summary(db: &Connection) -> Result<Value> {
    // Count all recognized source/configuration files, including formats that
    // currently have file/text indexing but no AST grammar. This makes the
    // registration report useful for mixed repositories and keeps parser
    // capability separate from language discovery.
    let mut languages = BTreeMap::<String, usize>::new();
    let mut files = db
        .prepare_cached("SELECT path FROM files WHERE hash!=''")
        .map_err(db_err)?;
    let paths = files
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(db_err)?;
    for path in paths {
        let path = path.map_err(db_err)?;
        if let Some(lang) = crate::symbols::file_language_id(&path) {
            *languages.entry(lang.to_owned()).or_default() += 1;
        }
    }
    let mut stmt = db
        .prepare_cached(
            "SELECT COALESCE(SUM(CASE WHEN kind!='file' THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN kind='file' THEN truncated ELSE 0 END),0)
             FROM graph_nodes",
        )
        .map_err(db_err)?;
    let mut symbols = 0;
    let mut truncated = 0;
    if let Some(r) = stmt.query([]).map_err(db_err)?.next().map_err(db_err)? {
        symbols = r.get::<_, i64>(0).map_err(db_err)?;
        truncated = r.get::<_, i64>(1).map_err(db_err)?.max(0);
    }
    let refs = db
        .query_row("SELECT COUNT(*) FROM graph_refs", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(db_err)?;
    Ok(
        json!({"languages":languages,"symbols":symbols,"references":refs,"truncated_files":truncated}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    symbol: Option<String>,
    path: Option<String>,
    line: Option<usize>,
    direction: Option<String>,
    relation: Option<String>,
    depth: Option<usize>,
    limit: Option<usize>,
    if_result_sha256: Option<String>,
}

impl Query {
    pub fn parse(args: Value) -> Result<Self> {
        let q: Self = parse_args(args)?;
        if let Some(path) = &q.path {
            check_path(path)?;
        }
        if (q.path.is_none() && q.symbol.is_none())
            || q.symbol.as_ref().is_some_and(|s| {
                s.trim().is_empty()
                    || s.len() > 256
                    || s.chars().any(char::is_control)
                    || sensitive(s)
            })
            || q.line
                .is_some_and(|x| x == 0 || x > 2_097_153 || q.symbol.is_none())
            || !matches!(q.direction.as_deref(), None | Some("in" | "out" | "both"))
            || !matches!(
                q.relation.as_deref(),
                None | Some("all" | "imports" | "calls" | "contains" | "inherits" | "uses")
            )
            || !(1..=3).contains(&q.depth.unwrap_or(1))
            || !(1..=80).contains(&q.limit.unwrap_or(16))
            || q.if_result_sha256
                .as_ref()
                .is_some_and(|s| s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err("invalid_query");
        }
        Ok(q)
    }
}

struct Node {
    id: i64,
    path: String,
    name: String,
    kind: String,
    line: i64,
    end: i64,
    lang: String,
}

impl Node {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            path: row.get(1)?,
            name: row.get(2)?,
            kind: row.get(3)?,
            line: row.get(4)?,
            end: row.get(5)?,
            lang: row.get(6)?,
        })
    }

    fn value(&self) -> Value {
        json!({"path":self.path,"name":self.name,"kind":self.kind,"line":self.line,"end_line":self.end,"lang":self.lang})
    }
}

const COLUMNS: &str = "n.id,f.path,n.name,n.kind,n.line,n.last,n.lang";
fn seeds(db: &Connection, q: &Query, limit: usize) -> Result<Vec<Node>> {
    let filter = match (&q.symbol, &q.path) {
        (Some(_), Some(_)) => "n.kind!='file' AND n.name=?1 AND f.path=?2",
        (Some(_), None) => "n.kind!='file' AND n.name=?1",
        (None, Some(_)) => "n.kind='file' AND f.path=?2",
        _ => return Err("invalid_query"),
    };
    let sql=format!("SELECT {COLUMNS} FROM graph_nodes n JOIN files f ON n.file=f.id WHERE {filter} AND (?3 IS NULL OR n.line=?3)
        ORDER BY f.path,n.line,n.id LIMIT ?4");
    let mut stmt = db.prepare_cached(&sql).map_err(db_err)?;
    stmt.query_map(
        params![q.symbol, q.path, q.line.map(|n| n as i64), limit as i64 + 1],
        Node::read,
    )
    .map_err(db_err)?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(db_err)
}

struct Link {
    node: Node,
    kind: String,
    line: i64,
    ambiguous: bool,
}

fn adjacent(
    db: &Connection,
    id: i64,
    incoming: bool,
    relation: &str,
    limit: usize,
) -> Result<Vec<Link>> {
    let (src, dst) = if incoming {
        ("n", "anchor")
    } else {
        ("anchor", "n")
    };
    let mut out = Vec::new();
    if relation != "contains" {
        // The two indexes support both traversal directions. Grouping and
        // ordering are done after the bounded fetch, not over all possible
        // name pairs for frequently used symbols.
        let sql=format!("SELECT {COLUMNS}, r.kind,r.line,
            EXISTS(SELECT 1 FROM graph_nodes alt WHERE alt.family=r.family AND alt.name=r.target AND alt.id!={dst}.id
                AND (alt.kind='file')=(r.kind='imports') AND (r.qualifier IS NULL OR alt.owner=r.qualifier))
            FROM graph_nodes anchor, graph_refs r, graph_nodes n, files f
            WHERE anchor.id=?1 AND {src}.id=r.src AND {dst}.family=r.family AND {dst}.name=r.target
            AND ({dst}.kind='file')=(r.kind='imports') AND (r.qualifier IS NULL OR {dst}.owner=r.qualifier)
            AND f.id=n.file AND (?2='all' OR r.kind=?2) LIMIT ?3");
        let mut stmt = db.prepare_cached(&sql).map_err(db_err)?;
        let links = stmt
            .query_map(params![id, relation, limit as i64 + 1], |row| {
                Ok(Link {
                    node: Node::read(row)?,
                    kind: row.get(7)?,
                    line: row.get(8)?,
                    ambiguous: row.get(9)?,
                })
            })
            .map_err(db_err)?;
        for link in links {
            out.push(link.map_err(db_err)?);
        }
    }
    if (relation == "all" || relation == "contains") && out.len() <= limit {
        let sql = format!(
            "SELECT {COLUMNS},{dst}.line FROM graph_nodes anchor,graph_nodes n,files f
            WHERE anchor.id=?1 AND {dst}.parent={src}.id AND n.file=f.id LIMIT ?2"
        );
        let mut stmt = db.prepare_cached(&sql).map_err(db_err)?;
        let links = stmt
            .query_map(params![id, (limit + 1 - out.len()) as i64], |row| {
                Ok(Link {
                    node: Node::read(row)?,
                    kind: "contains".into(),
                    line: row.get(7)?,
                    ambiguous: false,
                })
            })
            .map_err(db_err)?;
        for link in links {
            out.push(link.map_err(db_err)?);
        }
    }
    out.sort_by(|a, b| {
        (&a.kind, &a.node.path, a.line, a.node.line).cmp(&(
            &b.kind,
            &b.node.path,
            b.line,
            b.node.line,
        ))
    });
    Ok(out)
}

pub fn query(db: &Connection, q: Query, revision: &str, incomplete: bool) -> Result<Value> {
    let limit = q.limit.unwrap_or(16);
    let depth = q.depth.unwrap_or(1);
    let relation = q.relation.as_deref().unwrap_or("all");
    let direction = q.direction.as_deref().unwrap_or("both");
    let mut nodes = Vec::new();
    let mut roots = Vec::new();
    let mut edges = Vec::new();
    let mut lookup = HashMap::new();
    let mut unique = HashSet::new();
    let mut queue = VecDeque::new();
    let mut truncated = false;
    let mut bytes = 0;
    for node in seeds(db, &q, limit.min(8))? {
        let entry = node.value();
        bytes += entry.to_string().len();
        if nodes.len() >= limit.min(8) || bytes > 15000 {
            truncated = true;
            break;
        }
        let i = nodes.len();
        lookup.insert(node.id, i);
        queue.push_back((node.id, i, 0));
        roots.push(i);
        nodes.push(entry);
    }
    'walk: while let Some((id, i, level)) = queue.pop_front() {
        if level >= depth {
            continue;
        }
        for incoming in [false, true] {
            if (incoming && direction == "out") || (!incoming && direction == "in") {
                continue;
            }
            for link in adjacent(db, id, incoming, relation, limit)? {
                let next = link.node.id;
                let j = *lookup.get(&next).unwrap_or(&nodes.len());
                let (a, b) = if incoming { (j, i) } else { (i, j) };
                if !unique.insert((a, b, link.kind.clone(), link.line)) {
                    continue;
                }
                let mut edge = json!({"from":a,"to":b,"kind":link.kind,"line":link.line});
                if link.ambiguous {
                    edge["ambiguous"] = json!(true);
                }
                let new = (j == nodes.len()).then(|| link.node.value());
                bytes += edge.to_string().len() + new.as_ref().map_or(0, |v| v.to_string().len());
                if bytes > 15000 || edges.len() >= limit {
                    truncated = true;
                    break 'walk;
                }
                if let Some(entry) = new {
                    lookup.insert(next, j);
                    queue.push_back((next, j, level + 1));
                    nodes.push(entry);
                }
                edges.push(edge);
            }
        }
    }
    let mut value = json!({"revision":revision,"resolution":"syntax","roots":roots,"nodes":nodes,
        "edges":edges,"truncated":truncated,"incomplete":incomplete});
    let hash = digest(value.to_string().as_bytes());
    if !incomplete && q.if_result_sha256.as_ref() == Some(&hash) {
        return Ok(json!({"revision":revision,"unchanged":true,"result_sha256":hash}));
    }
    value["result_sha256"] = json!(hash);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbols::{SourceMap, Symbol};

    #[test]
    fn summary_excludes_skipped_files_and_counts_truncated_files() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE files(id INTEGER PRIMARY KEY, path TEXT UNIQUE NOT NULL, stamp TEXT NOT NULL, hash TEXT NOT NULL, symbols TEXT);",
        )
        .unwrap();
        init(&conn).unwrap();
        conn.execute(
            "INSERT INTO files(path,stamp,hash,symbols) VALUES('secret.rs','s1','',NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO files(path,stamp,hash,symbols) VALUES('src/main.rs','s2','abc','[]')",
            [],
        )
        .unwrap();
        let file_id = conn.last_insert_rowid();
        let mut facts = SourceMap::default();
        facts.symbols.push(Symbol {
            name: "run".into(),
            kind: "function_item".into(),
            line: 1,
            end_line: 3,
        });
        facts.parents.push(0);
        facts.truncated = true;
        insert(&conn, file_id, "src/main.rs", &facts).unwrap();
        let report = summary(&conn).unwrap();
        assert_eq!(report["languages"], json!({"rust": 1}));
        assert_eq!(report["symbols"], 1);
        assert_eq!(report["truncated_files"], 1);
    }
}
