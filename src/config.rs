use crate::files::{digest, nonce};
use crate::protocol::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    Status,
    View,
    Code,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexMode {
    #[default]
    Memory,
    Sqlite,
    Fts,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub program: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// Optional persistence of bounded, filtered compiler messages (never raw logs).
    #[serde(default)]
    pub retain_messages: bool,
}

fn default_timeout() -> u64 {
    600
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub root: PathBuf,
    /// Display/lookup alias only, never used to open files or start processes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registered_as: Option<PathBuf>,
    #[serde(default)]
    pub access: Access,
    #[serde(default)]
    pub writable: bool,
    #[serde(default)]
    pub index: IndexMode,
    /// Absolute path to an operator-approved Git executable.
    #[serde(default)]
    pub git: Option<PathBuf>,
    #[serde(default)]
    pub tasks: BTreeMap<String, Program>,
    /// Language ID -> approved language server process.
    #[serde(default)]
    pub languages: BTreeMap<String, Program>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Config {
    projects: BTreeMap<String, Policy>,
}

pub struct Grant {
    pub policy: Policy,
    pub state: PathBuf,
    pub config_hash: String,
    pub id: String,
}

pub fn config_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("PAGACODE_CONFIG") {
        let p = PathBuf::from(p);
        return p
            .is_absolute()
            .then_some(p)
            .ok_or("absolute_config_required");
    }
    Ok(std::env::home_dir()
        .ok_or("home_unavailable")?
        .join(".pagacode")
        .join("projects.json"))
}

pub fn private_dir(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir).map_err(|_| "state_unavailable")?;
    let m = fs::symlink_metadata(dir).map_err(|_| "state_unavailable")?;
    if !m.is_dir() {
        return Err("unsafe_state");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o022 != 0 {
            return Err("unsafe_state");
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err("unsafe_state");
        }
    }
    Ok(())
}

fn read_config(path: &Path) -> Result<Vec<u8>> {
    let m = fs::symlink_metadata(path).map_err(|_| "project_config_missing")?;
    if !m.is_file() || m.len() > 512 * 1024 {
        return Err("invalid_config");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o022 != 0 || m.nlink() != 1 {
            return Err("unsafe_config");
        }
    }
    #[cfg(windows)]
    {
        use std::io::Read;
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| "config_unavailable")?;
        let info = crate::files::handle_info(&file).map_err(|_| "unsafe_config")?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || info.nNumberOfLinks != 1 {
            return Err("unsafe_config");
        }
        let mut bytes = Vec::new();
        file.take(512 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "config_unavailable")?;
        if bytes.len() as u64 != m.len() {
            return Err("invalid_config");
        }
        Ok(bytes)
    }
    #[cfg(not(windows))]
    fs::read(path).map_err(|_| "config_unavailable")
}

fn policy_hash(policy: &Policy) -> Result<String> {
    Ok(digest(
        &serde_json::to_vec(policy).map_err(|_| "invalid_config")?,
    ))
}

pub fn revision(id: &str) -> Result<String> {
    let cfg = parse(&read_config(&config_path()?)?)?;
    policy_hash(cfg.projects.get(id).ok_or("policy_changed")?)
}

// Keep filesystem access on the registered canonical path. External tools and
// file URIs normally use drive paths without Windows' verbatim prefix.
pub fn tool_path(path: &Path) -> &Path {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next()
        && matches!(prefix.kind(), std::path::Prefix::VerbatimDisk(_))
        && let Some(s) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
    {
        return Path::new(s);
    }
    path
}

fn matches_root(root: &Path, selector: &str) -> bool {
    let sel = Path::new(selector);
    if cfg!(windows) {
        let normal = |p: &Path| {
            tool_path(p)
                .to_string_lossy()
                .replace('\\', "/")
                .trim_end_matches('/')
                .to_owned()
        };
        normal(root).eq_ignore_ascii_case(&normal(sel))
    } else {
        root == sel
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn parse(bytes: &[u8]) -> Result<Config> {
    // Windows PowerShell 5.1 writes a BOM when saving a UTF-8 configuration.
    #[cfg(windows)]
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let cfg: Config = serde_json::from_slice(bytes).map_err(|_| "invalid_config")?;
    for (id, p) in &cfg.projects {
        if !valid_id(id)
            || !p.root.is_absolute()
            || p.root.parent().is_none()
            || p.registered_as.as_ref().is_some_and(|a| !a.is_absolute())
            || p.tasks.len() > 32
            || p.languages.len() > 24
            || p.git.as_ref().is_some_and(|g| !g.is_absolute())
            || p.tasks.iter().chain(&p.languages).any(|(k, v)| {
                !valid_id(k)
                    || !v.program.is_absolute()
                    || !(1..=86400).contains(&v.timeout_secs)
                    || v.args.len() > 64
                    || v.args.iter().any(|v| v.len() > 4096 || v.contains('\0'))
            })
        {
            return Err("invalid_config");
        }
    }
    Ok(cfg)
}

pub fn grant(selector: &str, access: Access, write: bool, run: bool) -> Result<Grant> {
    let path = config_path()?;
    let parent = path.parent().ok_or("config_unavailable")?;
    let bytes = read_config(&path)?;
    let cfg = parse(&bytes)?;
    let mut options = cfg.projects.into_iter().filter(|(k, p)| {
        k == selector
            || matches_root(&p.root, selector)
            || p.registered_as
                .as_deref()
                .is_some_and(|a| matches_root(a, selector))
    });
    let (id, mut policy) = options.next().ok_or("project_not_registered")?;
    if crate::files::sensitive(selector) {
        return Err("invalid_project");
    }
    if options.next().is_some() {
        return Err("use_project_id");
    }
    if access > policy.access || (write && (!policy.writable || access != Access::Code)) {
        return Err("access_denied");
    }
    // Derive the state namespace from the complete remote policy, before
    // restricting the grant to the caller's requested subset.
    let config_hash = policy_hash(&policy)?;
    policy.access = access;
    policy.writable = write;
    if !run {
        policy.tasks.clear();
        policy.languages.clear();
    }
    if access != Access::Code {
        policy.languages.clear();
    }
    if access == Access::Status {
        policy.git = None;
        policy.index = IndexMode::Memory;
    }
    let root = policy.root.canonicalize().map_err(|_| "root_unavailable")?;
    if !matches_root(&policy.root, root.to_str().ok_or("unsafe_root")?) {
        return Err("root_changed");
    }
    let parent = parent.canonicalize().map_err(|_| "config_unavailable")?;
    private_dir(&parent)?;
    if !root.is_dir()
        || root.parent().is_none()
        || parent.starts_with(&root)
        || root.starts_with(&parent)
    {
        return Err("unsafe_root");
    }
    policy.root = root;
    let state = parent.join(format!("state-{}-{}", id, &config_hash[..16]));
    Ok(Grant {
        policy,
        state,
        config_hash,
        id,
    })
}

pub fn register(args: &[String]) -> Result<()> {
    if args.len() < 2 || !valid_id(&args[0]) || !Path::new(&args[1]).is_absolute() {
        return Err("invalid_project");
    }
    let path = config_path()?;
    let parent = path.parent().ok_or("invalid_config")?;
    let root = Path::new(&args[1])
        .canonicalize()
        .map_err(|_| "root_unavailable")?;
    if !root.is_dir() || root.parent().is_none() {
        return Err("unsafe_root");
    }
    private_dir(parent)?;
    let canonical = parent.canonicalize().map_err(|_| "invalid_config")?;
    if canonical.starts_with(&root) || root.starts_with(&canonical) {
        return Err("unsafe_root");
    }
    let mut p = Policy {
        root: tool_path(&root).to_owned(),
        registered_as: (!matches_root(&root, &args[1])).then(|| PathBuf::from(&args[1])),
        access: Access::Status,
        writable: false,
        index: IndexMode::Sqlite,
        git: None,
        tasks: BTreeMap::new(),
        languages: BTreeMap::new(),
    };
    for arg in &args[2..] {
        match arg.as_str() {
            "--view" => p.access = Access::View,
            "--code" => p.access = Access::Code,
            "--write" => p.writable = true,
            "--memory" => p.index = IndexMode::Memory,
            "--sqlite" => p.index = IndexMode::Sqlite,
            "--fts" => p.index = IndexMode::Fts,
            _ => return Err("invalid_option"),
        }
    }
    if p.writable && p.access != Access::Code {
        return Err("code_required_for_write");
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join("register.lock"))
        .map_err(|_| "config_unavailable")?;
    lock.try_lock().map_err(|_| "config_busy")?;
    let mut cfg = if path.try_exists().map_err(|_| "config_unavailable")? {
        parse(&read_config(&path)?)?
    } else {
        Config::default()
    };
    if cfg.projects.contains_key(&args[0]) {
        return Err("already_registered");
    }
    // Build the local graph before publishing the new registration. Only the
    // operator can do this. A status-only stdio grant can never query it.
    if p.index != IndexMode::Memory {
        let hash = policy_hash(&p)?;
        let state = canonical.join(format!("state-{}-{}", args[0], &hash[..16]));
        let root = crate::files::Root::new(&root)?;
        let mut index = crate::index::Index::new(&root, &state, p.index)?;
        let report = index.refresh(&root)?;
        root.verify_root()?;
        println!(
            "Topology {} incomplete={}",
            report["graph"], report["incomplete"]
        );
    }
    cfg.projects.insert(args[0].clone(), p);
    let tmp = parent.join(format!("{}.tmp", nonce()?));
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut output = opts.open(&tmp).map_err(|_| "config_unavailable")?;
    let bytes = serde_json::to_vec_pretty(&cfg).map_err(|_| "invalid_config")?;
    if bytes.len() > 512 * 1024 {
        drop(output);
        let _ = fs::remove_file(&tmp);
        return Err("config_too_large");
    }
    let result = output.write_all(&bytes).and_then(|_| output.sync_all());
    drop(output);
    if result.and_then(|_| fs::rename(&tmp, &path)).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("config_write_failed");
    }
    println!("Registered {} in {}", args[0], path.display());
    Ok(())
}
