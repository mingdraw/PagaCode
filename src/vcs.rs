use crate::{
    config::{Policy, tool_path},
    files::{MAX_FILE, Root, Snapshot, check_path, sensitive},
    process,
    protocol::{Result, parse_args},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{process::Command, time::Duration};

fn git(root: &Root, policy: &Policy) -> Result<Command> {
    let exe = policy.git.as_deref().ok_or("git_disabled")?;
    let repo = root.path.join(".git");
    if !repo.is_dir() || repo.canonicalize().ok().as_ref() != Some(&repo) {
        return Err("git_root_required");
    }
    let mut cmd = process::command(exe, &root.path);
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_DIR", tool_path(&repo))
        .env("GIT_WORK_TREE", tool_path(&root.path))
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=none",
            "-c",
            "submodule.recurse=false",
        ]);
    Ok(cmd)
}

pub fn status(root: &Root, p: &Policy) -> Result<Value> {
    let data = process::output(
        git(root, p)?.args([
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--ignore-submodules=all",
            "--untracked-files=all",
        ]),
        4 * 1024 * 1024,
    )?;
    let mut entries = Vec::new();
    let mut omitted = 0;
    let mut budget = 16000usize;
    for record in data.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let Ok(row) = std::str::from_utf8(record) else {
            omitted += 1;
            continue;
        };
        let Some(path) = row.get(3..) else {
            omitted += 1;
            continue;
        };
        if !row.as_bytes()[..3].is_ascii()
            || check_path(path).is_err()
            || entries.len() >= 150
            || path.len() + 40 > budget
        {
            omitted += 1;
            continue;
        }
        budget -= path.len() + 40;
        entries.push(json!({"path":path,"xy":&row[..2]}));
    }
    Ok(json!({"files":entries,"omitted":omitted}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Diff {
    path: String,
    #[serde(default)]
    staged: bool,
}

// Read Git blobs directly. This avoids textconv, external diff tools and
// allowing a project client to supply revisions, flags or pathspec magic.
fn blob(root: &Root, p: &Policy, path: &str, head: bool) -> Result<Option<String>> {
    let data = if head {
        process::output(
            git(root, p)?.args(["ls-tree", "-z", "HEAD", "--", path]),
            8192,
        )?
    } else {
        process::output(
            git(root, p)?.args(["ls-files", "-z", "--stage", "--", path]),
            8192,
        )?
    };
    if data.is_empty() {
        return Ok(None);
    }
    let row = std::str::from_utf8(&data).map_err(|_| "invalid_git_entry")?;
    let (prefix, filename) = row.split_once('\t').ok_or("invalid_git_entry")?;
    if filename.strip_suffix('\0') != Some(path) {
        return Err("ambiguous_git_entry");
    }
    let fields = prefix.split_whitespace().collect::<Vec<_>>();
    if fields.len() != 3
        || !matches!(fields[0], "100644" | "100755")
        || (head && fields[1] != "blob")
        || (!head && fields[2] != "0")
    {
        return Err("invalid_git_entry");
    }
    let id = fields[if head { 2 } else { 1 }];
    if !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid_git_entry");
    }
    let bytes = process::output(git(root, p)?.args(["cat-file", "blob", id]), MAX_FILE)?;
    Ok(Some(Snapshot::from_bytes(bytes, "utf-8")?.text))
}

pub fn diff(root: &Root, p: &Policy, args: Value) -> Result<Value> {
    let req: Diff = parse_args(args)?;
    let path = &req.path;
    check_path(path)?;
    let before = blob(root, p, path, req.staged)?;
    let after = if req.staged {
        blob(root, p, path, false)?
    } else {
        match root.read(path, "utf-8") {
            Ok(doc) => Some(doc.text),
            Err("not_found") => None,
            Err(e) => return Err(e),
        }
    };
    if before.is_none() && after.is_none() {
        return Err("not_found");
    }
    let text = similar::TextDiff::configure()
        .timeout(Duration::from_millis(400))
        .diff_lines(
            before.as_deref().unwrap_or_default(),
            after.as_deref().unwrap_or_default(),
        )
        .unified_diff()
        .context_radius(3)
        .header(
            if before.is_some() { path } else { "/dev/null" },
            if after.is_some() { path } else { "/dev/null" },
        )
        .to_string();
    if sensitive(&text) {
        return Err("sensitive");
    }
    let end = text.floor_char_boundary(text.len().min(24000));
    Ok(json!({"path":path,"staged":req.staged,"diff":&text[..end],"truncated":end<text.len()}))
}
