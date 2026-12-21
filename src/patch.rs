use crate::config::private_dir;
use crate::files::{MAX_FILE, Root, Snapshot, check_path, digest, nonce};
use crate::protocol::{Result, parse_args};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::fs::OpenOptions;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    old_text: String,
    new_text: String,
    expected_count: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    path: String,
    encoding: Option<String>,
    expected_sha256: Option<String>,
    #[serde(default)]
    create: bool,
    content: Option<String>,
    edits: Option<Vec<Edit>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    files: Vec<Change>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    change_id: String,
}

struct Item {
    path: String,
    encoding: String,
    original: Option<Vec<u8>>,
    expected: Option<String>,
    content: Vec<u8>,
    updated: String,
    diff: String,
}
struct Batch {
    id: String,
    at: Instant,
    items: Vec<Item>,
    applied: bool,
}

#[derive(Default)]
pub struct PatchBook(VecDeque<Batch>);

fn prepare(root: &Root, change: Change, diff: &mut String) -> Result<Option<Item>> {
    let Change {
        path,
        encoding,
        expected_sha256,
        create,
        content,
        edits,
    } = change;
    check_path(&path)?;
    let encoding = encoding.unwrap_or_else(|| "utf-8".into());
    let doc = if create {
        if expected_sha256.is_some() {
            return Err("invalid_create");
        }
        root.matches(&path, &encoding, None)?;
        Snapshot::from_bytes(Vec::new(), &encoding)?
    } else {
        let doc = root.read(&path, &encoding)?;
        if expected_sha256.as_deref().is_some_and(|s| s != doc.sha) {
            return Err("conflict");
        }
        doc
    };
    let crlf = doc.text.contains("\r\n");
    let normalize = |text: String| {
        if crlf {
            text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            text
        }
    };
    let changed = match (content, edits) {
        (Some(text), None) if create || expected_sha256.is_some() => normalize(text),
        (None, Some(edits)) if !create && (1..=32).contains(&edits.len()) => {
            let mut value = doc.text.clone();
            for edit in edits {
                let old = normalize(edit.old_text);
                let new = normalize(edit.new_text);
                if old.is_empty() {
                    return Err("empty_match");
                }
                let count = value.matches(&old).count();
                if count == 0 || count != edit.expected_count.unwrap_or(1) || count > 10000 {
                    return Err("match_count");
                }
                if new.len() > old.len()
                    && (new.len() - old.len())
                        .checked_mul(count)
                        .is_none_or(|add| add > MAX_FILE.saturating_sub(value.len()))
                {
                    return Err("too_large");
                }
                value = value.replace(&old, &new);
            }
            value
        }
        _ => return Err("invalid_patch"),
    };
    let content = doc.encode(&changed)?;
    if !create && content == doc.bytes {
        return Ok(None);
    }
    let old = if create { "/dev/null" } else { path.as_str() };
    let mut delta = similar::TextDiff::configure()
        .timeout(Duration::from_millis(250))
        .diff_lines(&doc.text, &changed)
        .unified_diff()
        .context_radius(3)
        .header(old, &path)
        .to_string();
    if create && delta.is_empty() {
        delta = format!("--- /dev/null\n+++ {path}\n");
    }
    diff.push_str(&delta);
    if diff.len() > 24000 {
        return Err("split_large_diff");
    }
    Ok(Some(Item {
        path,
        encoding,
        expected: (!create).then_some(doc.sha),
        original: (!create).then_some(doc.bytes),
        updated: digest(&content),
        content,
        diff: delta,
    }))
}

impl PatchBook {
    fn purge(&mut self) {
        self.0
            .retain(|b| b.at.elapsed() < Duration::from_secs(if b.applied { 3600 } else { 600 }));
    }
    pub fn preview(&mut self, root: &Root, args: Value) -> Result<Value> {
        self.purge();
        let req: Preview = parse_args(args)?;
        if !(1..=12).contains(&req.files.len()) {
            return Err("invalid_batch");
        }
        let mut paths = HashSet::new();
        let mut items = Vec::new();
        let mut diff = String::new();
        let mut total = 0;
        for c in req.files {
            if !paths.insert(c.path.to_lowercase()) {
                return Err("duplicate_path");
            }
            if let Some(item) = prepare(root, c, &mut diff)? {
                total += item.original.as_ref().map_or(0, Vec::len) + item.content.len();
                if total > 4 * MAX_FILE {
                    return Err("split_large_batch");
                }
                items.push(item);
            }
        }
        if items.is_empty() {
            return Ok(json!({"changed":false}));
        }
        let id = nonce()?;
        let summary = items
            .iter()
            .map(|i| json!({"path":i.path,"original_sha256":i.expected,"sha256":i.updated}))
            .collect::<Vec<_>>();
        let reply = json!({"change_id":id,"files":summary,"diff":diff,"changed":true});
        if self.0.iter().filter(|b| !b.applied).count() >= 4
            && let Some(i) = self.0.iter().position(|b| !b.applied)
        {
            self.0.remove(i);
        }
        self.0.push_back(Batch {
            id,
            at: Instant::now(),
            items,
            applied: false,
        });
        Ok(reply)
    }

    pub fn describe(&mut self, args: Value) -> Result<Value> {
        self.purge();
        let id: Id = parse_args(args)?;
        let b = self
            .0
            .iter()
            .find(|b| b.id == id.change_id)
            .ok_or("change_expired")?;
        let diff = b.items.iter().map(|i| i.diff.as_str()).collect::<String>();
        Ok(
            json!({"applied":b.applied,"diff":diff,"files":b.items.iter().map(|i|&i.path).collect::<Vec<_>>()}),
        )
    }

    pub fn commit(
        &mut self,
        root: &Root,
        state: &Path,
        args: Value,
        rollback: bool,
    ) -> Result<Value> {
        self.purge();
        let req: Id = parse_args(args)?;
        let idx = self
            .0
            .iter()
            .position(|b| b.id == req.change_id && b.applied == rollback)
            .ok_or("change_expired")?;
        private_dir(state)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(state.join("changes.lock"))
            .map_err(|_| "lock_failed")?;
        lock.try_lock().map_err(|_| "project_busy")?;
        let mut batch = self.0.remove(idx).ok_or("change_expired")?;
        let expected = |i: &Item| {
            if rollback {
                Some(i.updated.clone())
            } else {
                i.expected.clone()
            }
        };
        for item in &batch.items {
            if root
                .matches(&item.path, &item.encoding, expected(item).as_deref())
                .is_err()
            {
                self.0.push_back(batch);
                return Err("conflict");
            }
        }
        let mut done = Vec::new();
        let mut failure = None;
        for item in &batch.items {
            let content = if rollback {
                item.original.as_deref()
            } else {
                Some(item.content.as_slice())
            };
            if let Err(reason) = root.replace(
                &item.path,
                &item.encoding,
                expected(item).as_deref(),
                content,
            ) {
                failure = Some((item.path.clone(), reason));
                break;
            }
            done.push(item.path.clone());
        }
        let mut result =
            json!({"change_id":batch.id,"files":done,"count":done.len(),"rolled_back":rollback});
        if let Some((path, reason)) = failure {
            result["failed_path"] = json!(path);
            result["error"] = json!(reason);
        }
        if rollback {
            batch.items.drain(..done.len());
        } else if !done.is_empty() {
            batch.items.truncate(done.len());
            batch.applied = true;
            batch.at = Instant::now();
            for i in &mut batch.items {
                i.content.clear();
                i.content.shrink_to_fit();
            }
        }
        if !batch.items.is_empty() {
            self.0.push_back(batch);
        }
        while self.0.iter().filter(|b| b.applied).count() > 8 {
            if let Some(old) = self.0.iter().position(|b| b.applied) {
                self.0.remove(old);
            }
        }
        Ok(result)
    }
}
