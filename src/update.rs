//! Local CLI only. Neither the SSH protocol nor worker startup checks for updates.
mod archive;
#[cfg(test)]
mod tests;

use crate::protocol::Result;
use same_file::Handle;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{Read, Seek, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

const LATEST: &str = "https://api.github.com/repos/mingdraw/PagaCode/releases/latest";
const DOWNLOADS: &str = "https://github.com/mingdraw/PagaCode/releases/download";
const MAX_METADATA: u64 = 1 << 20;
const MAX_ARCHIVE: u64 = 128 << 20;
const USAGE: &str = "usage: pagacode update [--check]";

pub fn run(args: &[String]) -> Result<()> {
    let check = match args {
        [] => false,
        [flag] if flag == "--check" => true,
        [flag] if matches!(flag.as_str(), "help" | "-h" | "--help") => {
            println!(
                "PagaCode update\n  pagacode update --check  Check the latest stable GitHub Release without installing it\n  pagacode update          Verify and replace this executable, keeping project settings\nReconnect existing SSH project sessions to use the new version."
            );
            return Ok(());
        }
        _ => return Err(USAGE),
    };
    let path = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| "cannot locate the current PagaCode executable")?;
    update(&path, env!("CARGO_PKG_VERSION"), check, get)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

fn target(os: &str, arch: &str) -> Result<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc"),
        _ => Err("no PagaCode release for this platform"),
    }
}

impl Release {
    fn parse(input: impl Read) -> Result<(Self, Version)> {
        const INVALID: &str = "invalid stable GitHub Release";
        let mut bytes = Vec::new();
        input
            .take(MAX_METADATA + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        if bytes.len() as u64 > MAX_METADATA {
            return Err(INVALID);
        }
        let release: Self = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        let tag = release.tag_name.strip_prefix('v').ok_or(INVALID)?;
        let version = Version::parse(tag).map_err(|_| INVALID)?;
        if release.draft
            || release.prerelease
            || !version.pre.is_empty()
            || !version.build.is_empty()
        {
            return Err(INVALID);
        }
        Ok((release, version))
    }

    fn package(&self, target: &str) -> Result<&Asset> {
        let ext = if target.contains("-windows-") {
            "zip"
        } else {
            "tar.gz"
        };
        let name = format!("PagaCode-{}-{target}.{ext}", &self.tag_name[1..]);
        let mut items = self.assets.iter().filter(|a| a.name == name);
        let asset = items
            .next()
            .ok_or("missing PagaCode release package for this platform")?;
        if items.next().is_some()
            || asset.state != "uploaded"
            || !(1..=MAX_ARCHIVE).contains(&asset.size)
            || asset.browser_download_url != format!("{DOWNLOADS}/{}/{name}", self.tag_name)
        {
            return Err("invalid or ambiguous PagaCode release package");
        }
        asset.sha256()?;
        Ok(asset)
    }
}

impl Asset {
    fn sha256(&self) -> Result<&str> {
        self.digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("missing or invalid release SHA-256")
    }

    fn download(&self, input: impl Read, directory: &Path) -> Result<File> {
        let mut file =
            tempfile::tempfile_in(directory).map_err(|_| "cannot create temporary archive")?;
        let mut reader = input.take(self.size + 1);
        let mut hash = Sha256::new();
        let mut buf = [0; 64 * 1024];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|_| "release download interrupted")?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            file.write_all(&buf[..n])
                .map_err(|_| "cannot write temporary archive")?;
        }
        if reader.limit() != 1
            || !self
                .sha256()?
                .eq_ignore_ascii_case(&format!("{:x}", hash.finalize()))
        {
            return Err("release size or SHA-256 mismatch, update cancelled");
        }
        file.rewind().map_err(|_| "cannot read temporary archive")?;
        Ok(file)
    }
}

fn get(url: &str, size: Option<u64>) -> Result<impl Read + use<>> {
    let timeout = if size.is_some() { 180 } else { 20 };
    let agent = ureq::Agent::config_builder()
        .user_agent("PagaCode-Updater")
        .https_only(true)
        .max_redirects(5)
        .timeout_global(Some(Duration::from_secs(timeout)))
        .build()
        .new_agent();
    let accept = if size.is_some() {
        "application/octet-stream"
    } else {
        "application/vnd.github+json"
    };
    let response = agent
        .get(url)
        .header("Accept", accept)
        .header("Accept-Encoding", "identity")
        .call()
        // Never print a signed redirect URL or proxy credentials.
        .map_err(|e| match e {
            ureq::Error::StatusCode(403 | 429) => {
                "GitHub access denied or rate limited, try again later"
            }
            ureq::Error::StatusCode(404) => "GitHub release not found",
            _ => "GitHub request failed, check HTTPS connectivity",
        })?;
    if response.status() != 200 {
        return Err("unexpected GitHub response");
    }
    let body = response.into_body();
    if let (Some(expected), Some(actual)) = (size, body.content_length())
        && actual != expected
    {
        return Err("unexpected release download size");
    }
    Ok(body.into_reader())
}

fn update<R: Read>(
    path: &Path,
    current: &str,
    check: bool,
    fetch: impl Fn(&str, Option<u64>) -> Result<R>,
) -> Result<()> {
    let old = Version::parse(current).map_err(|_| "unknown installed version")?;
    let original = File::open(path)
        .and_then(Handle::from_file)
        .map_err(|_| "cannot open the current executable")?;
    let (release, version) = Release::parse(fetch(LATEST, None)?)?;
    println!("PagaCode {old}, latest stable release v{version}");
    if !version.cmp_precedence(&old).is_gt() {
        println!("No update needed.");
        return Ok(());
    }
    if cfg!(all(target_os = "linux", not(target_env = "gnu"))) {
        return Err("Linux release packages require glibc");
    }
    let asset = release.package(target(env::consts::OS, env::consts::ARCH)?)?;
    if check {
        println!("Run 'pagacode update' to install v{version}.");
        return Ok(());
    }

    let parent = path.parent().ok_or("invalid executable path")?;
    let mut temp = tempfile::Builder::new();
    temp.prefix(".pagacode-update-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = temp
        .tempdir_in(parent)
        .map_err(|_| "cannot write to the installation directory")?;
    println!("Downloading {} ({} bytes)…", asset.name, asset.size);
    let data = fetch(&asset.browser_download_url, Some(asset.size))?;
    let file = asset.download(data, dir.path())?;
    let candidate = dir
        .path()
        .join(format!("pagacode{}", env::consts::EXE_SUFFIX));
    let mut output = File::create_new(&candidate).map_err(|_| "cannot stage PagaCode")?;
    archive::extract(file, &mut output, asset.name.ends_with(".zip"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = original
            .as_file()
            .metadata()
            .map_err(|_| "cannot read executable permissions")?
            .permissions()
            .mode();
        output
            .set_permissions(fs::Permissions::from_mode(mode & 0o777))
            .map_err(|_| "cannot set executable permissions")?;
    }
    output
        .sync_all()
        .map_err(|_| "cannot save the new executable")?;
    drop(output);
    verify(&candidate, &version)?;
    original
        .as_file()
        .try_lock()
        .map_err(|_| "another update is in progress")?;
    if Handle::from_path(path).as_ref().ok() != Some(&original) {
        return Err("installed program changed during update, check again");
    }
    activate(path, &candidate, dir)?;
    println!("Updated to PagaCode {version}. Reconnect existing SSH project sessions to use it.");
    Ok(())
}

fn verify(candidate: &Path, version: &Version) -> Result<()> {
    const FAILED: &str = "new PagaCode failed the version check, update cancelled";
    let mut process = Command::new(candidate)
        .arg("--version")
        .current_dir(candidate.parent().ok_or(FAILED)?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    match process.wait_timeout(Duration::from_secs(10)) {
        Ok(Some(status)) if status.success() => {}
        Ok(Some(_)) => return Err(FAILED),
        _ => {
            let _ = process.kill();
            let _ = process.wait();
            return Err(FAILED);
        }
    }
    let mut text = String::new();
    process
        .stdout
        .take()
        .ok_or(FAILED)?
        .take(256)
        .read_to_string(&mut text)
        .map_err(|_| FAILED)?;
    let prefix = format!("PagaCode {version} protocol ");
    text.trim()
        .strip_prefix(&prefix)
        .and_then(|p| p.parse::<u32>().ok())
        .filter(|n| *n > 0)
        .map(|_| ())
        .ok_or(FAILED)
}

fn activate(path: &Path, candidate: &Path, dir: tempfile::TempDir) -> Result<()> {
    if !cfg!(windows) {
        // Same filesystem, one atomic rename. A failed rename leaves the old file intact.
        return fs::rename(candidate, path).map_err(|_| "cannot replace the installed executable");
    }
    activate_windows(path, candidate, dir)
}

fn activate_windows(path: &Path, candidate: &Path, dir: tempfile::TempDir) -> Result<()> {
    let backup = dir.path().join("previous.exe");
    fs::rename(path, &backup)
        .map_err(|_| "cannot move the installed program, close active sessions and retry")?;
    if fs::rename(candidate, path).is_err() {
        if fs::rename(&backup, path).is_err() {
            let _ = dir.keep();
            eprintln!("Restore the original executable from {}", backup.display());
            return Err("cannot replace or restore PagaCode");
        }
        return Err("replacement failed, original PagaCode restored");
    }
    if fs::remove_file(&backup).is_err() {
        let _ = dir.keep();
        eprintln!(
            "Windows is still using the old executable. After its processes exit, remove {}",
            backup.display()
        );
    }
    Ok(())
}
