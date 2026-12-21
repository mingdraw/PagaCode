use crate::protocol::{Result, parse_args};
use cap_std::fs::{Dir, Metadata, MetadataExt, OpenOptions};
use encoding_rs::{Encoding, UTF_8};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const MAX_FILE: usize = 2 * 1024 * 1024;
pub fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
pub fn nonce() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "no_entropy")?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

pub fn sensitive(text: &str) -> bool {
    static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?i)-----BEGIN [^\n]*PRIVATE KEY|(?:password|passwd|secret|api[_-]?key|token|authorization|primary_conninfo)\b["']?\s*[:=]\s*\S|://[^\s/:@]+:[^\s/@]+@|\bbearer\s+[a-z0-9._~+/=-]{8,}"#
    ).unwrap()
    });
    SENSITIVE.is_match(text)
}

pub fn unsafe_label(text: &str) -> bool {
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)[\x00-\x1f\x7f]|://|private key|(?:password|secret|api[_-]?key|token|authorization)\s*[:=]",
        )
        .unwrap()
    });
    UNSAFE.is_match(text) || sensitive(text)
}

fn forbidden(s: &str) -> bool {
    let name = s.to_ascii_lowercase();
    let stem = name.split('.').next().unwrap_or("");
    s.is_empty()
        || s.ends_with(['.', ' '])
        || s.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
        || s.chars().any(char::is_control)
        || s.len() > 255
        || matches!(
            name.as_str(),
            "." | ".."
                | ".git"
                | ".hg"
                | ".svn"
                | ".env"
                | ".ssh"
                | ".gnupg"
                | ".aws"
                | ".kube"
                | ".docker"
                | ".netrc"
                | ".npmrc"
                | ".pypirc"
                | ".git-credentials"
                | ".gitconfig"
                | ".pgpass"
                | ".my.cnf"
                | ".pagacode"
                | ".htpasswd"
                | "credentials"
                | "secrets"
                | "secret"
                | "shadow"
                | "gshadow"
                | "master.passwd"
                | "id_dsa"
                | "id_ecdsa"
        )
        || matches!(stem, "aux" | "con" | "nul" | "prn" | "conout$" | "conin$")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
        || name.starts_with(".env.")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("ssh_host_")
        || name.contains(".pagashell.")
        || name.starts_with(".pagacode-")
        || [
            ".key",
            ".pem",
            ".p12",
            ".pfx",
            ".kdbx",
            ".jks",
            ".keychain-db",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

pub fn check_path(path: &str) -> Result<()> {
    if path.len() > 2048
        || path.split('/').count() > 64
        || path.split('/').any(forbidden)
        || unsafe_label(path)
    {
        return Err("invalid_path");
    }
    Ok(())
}

fn plain(meta: &Metadata) -> bool {
    #[cfg(windows)]
    if meta.file_attributes() & 0x400 != 0 {
        return false;
    }
    !meta.is_symlink()
}

#[cfg(windows)]
pub(crate) fn handle_info(
    file: &impl std::os::windows::io::AsRawHandle,
) -> Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle;
    let mut info = std::mem::MaybeUninit::uninit();
    // SAFETY: the borrowed file owns the handle and the API fills the whole structure on success.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err("io_failed");
    }
    Ok(unsafe { info.assume_init() })
}

#[cfg(windows)]
fn permissions(file: &cap_std::fs::File) -> Result<Vec<u32>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, GetKernelObjectSecurity,
        OWNER_SECURITY_INFORMATION,
    };
    let mask = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut needed = 0;
    // SAFETY: first query the required length, then supply a DWORD-aligned buffer
    // of that size. Never accept a partial or inaccessible descriptor.
    unsafe {
        GetKernelObjectSecurity(
            file.as_raw_handle(),
            mask,
            std::ptr::null_mut(),
            0,
            &mut needed,
        );
    }
    if !(1..=128 * 1024).contains(&needed) {
        return Err("unsafe_acl");
    }
    let mut acl = vec![0u32; (needed as usize).div_ceil(4)];
    if unsafe {
        GetKernelObjectSecurity(
            file.as_raw_handle(),
            mask,
            acl.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err("unsafe_acl");
    }
    Ok(acl)
}

fn validate_file(file: &cap_std::fs::File, meta: &Metadata) -> Result<()> {
    if !plain(meta) || !meta.is_file() || meta.len() > MAX_FILE as u64 {
        return Err("invalid_file");
    }
    #[cfg(unix)]
    {
        let _ = file;
        if meta.nlink() != 1 {
            return Err("linked_file");
        }
    }
    #[cfg(windows)]
    if handle_info(file)?.nNumberOfLinks != 1 {
        return Err("linked_file");
    }
    Ok(())
}

pub struct Root {
    pub path: PathBuf,
    dir: Dir,
    #[cfg(unix)]
    device: u64,
}

pub struct Snapshot {
    pub bytes: Vec<u8>,
    pub sha: String,
    pub text: String,
    pub encoding: String,
    bom: bool,
}

pub fn codec(label: &str) -> Result<&'static Encoding> {
    match label {
        "utf-8" | "gb18030" | "big5" | "windows-1252" => {
            Encoding::for_label(label.as_bytes()).ok_or("invalid_encoding")
        }
        _ => Err("invalid_encoding"),
    }
}

impl Snapshot {
    pub fn from_bytes(bytes: Vec<u8>, enc: &str) -> Result<Self> {
        if bytes.len() > MAX_FILE || bytes.iter().any(|b| matches!(b,0..=8|11|14..=31|127)) {
            return Err("binary_or_large");
        }
        let encoding = codec(enc)?;
        let bom = encoding == UTF_8 && bytes.starts_with(&[239, 187, 191]);
        let slice = if bom { &bytes[3..] } else { &bytes };
        let text = encoding
            .decode_without_bom_handling_and_without_replacement(slice)
            .ok_or("undecodable")?
            .into_owned();
        if sensitive(&text) {
            return Err("sensitive");
        }
        Ok(Self {
            sha: digest(&bytes),
            bytes,
            text,
            encoding: enc.to_owned(),
            bom,
        })
    }

    pub fn encode(&self, text: &str) -> Result<Vec<u8>> {
        let enc = codec(&self.encoding)?;
        let (original, _, lossy) = enc.encode(&self.text);
        if lossy || original.as_ref() != &self.bytes[if self.bom { 3 } else { 0 }..] {
            return Err("unsafe_reencode");
        }
        let (body, _, lossy) = enc.encode(text);
        if lossy || body.len() > MAX_FILE || sensitive(text) {
            return Err("unsafe_content");
        }
        let mut bytes = Vec::new();
        if self.bom {
            bytes.extend([239, 187, 191]);
        }
        bytes.extend(body.iter());
        if Self::from_bytes(bytes.clone(), &self.encoding)?.text != text {
            return Err("unsafe_reencode");
        }
        Ok(bytes)
    }
}

impl Root {
    pub fn new(path: &Path) -> Result<Self> {
        let dir = Dir::open_ambient_dir(path, cap_std::ambient_authority())
            .map_err(|_| "root_unavailable")?;
        #[cfg(unix)]
        let device = dir.dir_metadata().map_err(|_| "root_unavailable")?.dev();
        Ok(Self {
            dir,
            path: path.to_owned(),
            #[cfg(unix)]
            device,
        })
    }

    pub fn verify_root(&self) -> Result<()> {
        let now = std::fs::canonicalize(&self.path).map_err(|_| "root_changed")?;
        if now != self.path {
            return Err("root_changed");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let md = std::fs::metadata(&now).map_err(|_| "root_changed")?;
            if md.dev() != self.device
                || md.ino() != self.dir.dir_metadata().map_err(|_| "root_changed")?.ino()
            {
                return Err("root_changed");
            }
        }
        #[cfg(windows)]
        {
            let dir = Dir::open_ambient_dir(&now, cap_std::ambient_authority())
                .map_err(|_| "root_changed")?;
            let identity = |d: &Dir| {
                let info = handle_info(d)?;
                Ok::<_, &'static str>((
                    info.dwVolumeSerialNumber,
                    info.nFileIndexHigh,
                    info.nFileIndexLow,
                ))
            };
            if identity(&dir)? != identity(&self.dir)? {
                return Err("root_changed");
            }
        }
        Ok(())
    }

    fn check_component(&self, md: &Metadata) -> Result<()> {
        if !plain(md) {
            return Err("link_denied");
        }
        #[cfg(unix)]
        if md.dev() != self.device {
            return Err("mount_denied");
        }
        Ok(())
    }

    fn parent<'a>(&self, path: &'a str) -> Result<(Dir, &'a str)> {
        check_path(path)?;
        let mut parent = self.dir.try_clone().map_err(|_| "root_unavailable")?;
        let mut parts = path.split('/');
        let leaf = parts.next_back().ok_or("invalid_path")?;
        for name in parts {
            let md = parent
                .symlink_metadata(name)
                .map_err(|_| "parent_missing")?;
            self.check_component(&md)?;
            if !md.is_dir() {
                return Err("invalid_parent");
            }
            parent = parent.open_dir(name).map_err(|_| "invalid_parent")?;
        }
        Ok((parent, leaf))
    }

    pub fn read(&self, path: &str, encoding: &str) -> Result<Snapshot> {
        let (parent, name) = self.parent(path)?;
        let meta = parent.symlink_metadata(name).map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                "not_found"
            } else {
                "io_failed"
            }
        })?;
        self.check_component(&meta)?;
        if !meta.is_file() {
            return Err("invalid_file");
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = parent.open_with(name, &options).map_err(|_| "io_failed")?;
        let md = file.metadata().map_err(|_| "io_failed")?;
        self.check_component(&md)?;
        validate_file(&file, &md)?;
        #[cfg(unix)]
        if md.ino() != meta.ino() {
            return Err("conflict");
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "io_failed")?;
        if bytes.len() as u64 != md.len() {
            return Err("conflict");
        }
        Snapshot::from_bytes(bytes, encoding)
    }

    pub fn matches(&self, path: &str, encoding: &str, expected: Option<&str>) -> Result<()> {
        match (self.read(path, encoding), expected) {
            (Err("not_found"), None) => Ok(()),
            (Ok(snapshot), Some(sha)) if snapshot.sha == sha => Ok(()),
            _ => Err("conflict"),
        }
    }

    pub fn replace(
        &self,
        path: &str,
        enc: &str,
        expected: Option<&str>,
        data: Option<&[u8]>,
    ) -> Result<()> {
        self.verify_root()?;
        let (parent, name) = self.parent(path)?;
        self.matches(path, enc, expected)?;
        let Some(data) = data else {
            if expected.is_none() {
                return Err("invalid_operation");
            }
            return parent.remove_file(name).map_err(|_| "write_failed");
        };
        let tmp = format!(".pagacode-{}", nonce()?);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = parent.open_with(&tmp, &opts).map_err(|_| "cannot_stage")?;
        let outcome = (|| {
            #[cfg(windows)]
            if expected.is_some() {
                // A rename would otherwise silently replace a custom DACL with
                // the directory's inherited permissions. Check before writing.
                let old = parent.open(name).map_err(|_| "conflict")?;
                if permissions(&old)? != permissions(&file)? {
                    return Err("unsafe_acl");
                }
            }
            file.write_all(data).map_err(|_| "write_failed")?;
            if expected.is_some() {
                let md = parent.symlink_metadata(name).map_err(|_| "conflict")?;
                self.check_component(&md)?;
                if md.permissions().readonly() {
                    return Err("read_only");
                }
                #[cfg(unix)]
                {
                    use cap_std::fs::PermissionsExt;
                    let fresh = file.metadata().map_err(|_| "write_failed")?;
                    if md.uid() != fresh.uid() || md.gid() != fresh.gid() || md.mode() & 0o7000 != 0
                    {
                        return Err("unsafe_owner_or_mode");
                    }
                    file.set_permissions(cap_std::fs::Permissions::from_mode(md.mode() & 0o777))
                        .map_err(|_| "write_failed")?;
                }
            }
            file.sync_all().map_err(|_| "write_failed")?;
            drop(file);
            self.matches(path, enc, expected)?;
            if expected.is_some() {
                parent
                    .rename(&tmp, &parent, name)
                    .map_err(|_| "write_failed")?;
            } else {
                parent
                    .hard_link(&tmp, &parent, name)
                    .map_err(|_| "create_conflict")?;
            }
            Ok(())
        })();
        let _ = parent.remove_file(&tmp);
        outcome
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    files: Vec<Range>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Range {
    path: String,
    start_line: Option<usize>,
    max_lines: Option<usize>,
    start_column: Option<usize>,
    symbol: Option<String>,
    if_sha256: Option<String>,
    encoding: Option<String>,
}

// Zero-based UTF-16 columns may not split a surrogate pair.
pub fn byte_column(text: &str, mut col: usize) -> Option<usize> {
    for (byte, ch) in text.char_indices() {
        if col == 0 {
            return Some(byte);
        }
        col = col.checked_sub(ch.len_utf16())?;
    }
    (col == 0).then_some(text.len())
}

pub fn read_ranges(root: &Root, args: Value) -> Result<Value> {
    let req: ReadArgs = parse_args(args)?;
    if !(1..=12).contains(&req.files.len()) {
        return Err("invalid_batch");
    }
    let budget = 16000 / req.files.len();
    let mut batch = Vec::new();
    let mut files = std::collections::HashMap::new();
    for r in req.files {
        let encoding = r.encoding.as_deref().unwrap_or("utf-8");
        let key = (r.path.clone(), encoding.to_string());
        let snapshot = match files.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(root.read(&r.path, encoding)?),
        };
        let mut row = json!({"path":r.path,"sha256":snapshot.sha,"encoding":encoding});
        if r.if_sha256.as_ref() == Some(&snapshot.sha) {
            row["unchanged"] = json!(true);
            batch.push(row);
            continue;
        }
        let mut start = r.start_line.unwrap_or(1);
        let mut count = r.max_lines.unwrap_or(40);
        if !(1..=500).contains(&count) || start == 0 {
            return Err("invalid_range");
        }
        if let Some(sym) = r.symbol {
            if r.start_line.is_some() || r.start_column.is_some() {
                return Err("invalid_range");
            }
            let found = crate::symbols::parse(&r.path, &snapshot.text)?;
            let mut candidates = found.iter().filter(|s| s.name == sym);
            let s = candidates.next().ok_or("symbol_not_found")?;
            if candidates.next().is_some() {
                return Err("ambiguous_symbol");
            }
            start = s.line;
            count = (s.end_line - start + 1).min(r.max_lines.unwrap_or(500));
        }
        let lines: Vec<_> = snapshot
            .text
            .split_inclusive('\n')
            .skip(start - 1)
            .take(count + 1)
            .collect();
        let col = r.start_column.unwrap_or(1);
        let first = lines
            .first()
            .copied()
            .unwrap_or("")
            .trim_end_matches(['\r', '\n']);
        let skip = byte_column(first, col.checked_sub(1).ok_or("invalid_column")?)
            .ok_or("invalid_column")?;
        let mut text = String::new();
        for (i, line) in lines.iter().enumerate() {
            let mut column = if i == 0 { col } else { 1 };
            let part = if i == 0 { &line[skip..] } else { line };
            if i == count {
                row["next_start_line"] = json!(start + i);
                break;
            }
            let mut chars = part.chars().peekable();
            while let Some(c) = chars.next() {
                // Keep CRLF together so a continuation always points at a
                // column addressable by the next read.
                let size = if c == '\r' && chars.peek() == Some(&'\n') {
                    2
                } else {
                    c.len_utf8()
                };
                if text.len() + size > budget {
                    row["next_start_line"] = json!(start + i);
                    row["next_column"] = json!(column);
                    break;
                }
                text.push(c);
                column += c.len_utf16();
            }
            if row.get("next_column").is_some() {
                break;
            }
        }
        row["start_line"] = json!(start);
        row["content"] = Value::String(text);
        batch.push(row);
    }
    Ok(json!({"files":batch}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_path_rejects_unsafe_labels_matching_client_validator() {
        for bad in [
            "private key.txt",
            "docs/My Private Key.md",
            "my_token=.txt",
            "apikey=.json",
            "API-Key\u{a0}=.txt",
            "passwd=example.txt",
            "secret= .txt",
        ] {
            assert!(check_path(bad).is_err(), "{bad}");
        }
        for ok in [
            "src/PrivateKey.java",
            "src/token_store.rs",
            "src/secrets.rs",
            "src/api_key_handler.rs",
        ] {
            assert!(check_path(ok).is_ok(), "{ok}");
        }
    }
}
