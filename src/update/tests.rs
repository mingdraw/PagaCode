use super::*;
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use std::io::Cursor;
use tempfile::tempdir;

fn release(target: &str, bytes: &[u8]) -> Value {
    let ext = if target.contains("windows") {
        "zip"
    } else {
        "tar.gz"
    };
    let name = format!("pagacode_v1.12.3_{target}.{ext}");
    json!({
        "draft":false, "prerelease":false, "tag_name":"v1.12.3",
        "assets":[{
            "name":name, "size":bytes.len(), "state":"uploaded",
            "digest":format!("sha256:{:x}",Sha256::digest(bytes)),
            "browser_download_url":format!("{DOWNLOADS}/v1.12.3/{name}"),
        }]
    })
}

fn fixture(data: &[u8]) -> Value {
    release(target(env::consts::OS, env::consts::ARCH).unwrap(), data)
}

fn program_member(version: &str) -> String {
    let platform = target(env::consts::OS, env::consts::ARCH).unwrap();
    format!(
        "pagacode_v{version}_{platform}/pagacode{}",
        env::consts::EXE_SUFFIX
    )
}

fn fetch<'a>(
    meta: &'a Value,
    archive: Option<&'a [u8]>,
) -> impl Fn(&str, Option<u64>) -> Result<Cursor<Vec<u8>>> + 'a {
    move |url, size| {
        if url == LATEST {
            assert_eq!(size, None);
            Ok(Cursor::new(serde_json::to_vec(meta).unwrap()))
        } else {
            let body = archive.expect("unexpected asset download");
            assert_eq!(url, meta["assets"][0]["browser_download_url"]);
            assert_eq!(size.unwrap(), meta["assets"][0]["size"]);
            Ok(Cursor::new(body.to_vec()))
        }
    }
}

#[test]
fn matches_only_uploaded_official_packages() {
    for (os, arch, platform) in [
        ("macos", "aarch64", "darwin_arm64"),
        ("macos", "x86_64", "darwin_amd64"),
        ("linux", "aarch64", "linux_arm64"),
        ("linux", "x86_64", "linux_amd64"),
        ("windows", "aarch64", "windows_arm64"),
        ("windows", "x86_64", "windows_amd64"),
    ] {
        assert_eq!(target(os, arch), Ok(platform));
        let mut meta = release(platform, b"pkg");
        let parse = |m: &Value| Release::parse(m.to_string().as_bytes()).unwrap().0;
        assert!(parse(&meta).package(platform).is_ok());
        assert!(parse(&meta).package("unsupported").is_err());
        for (key, value) in [
            ("state", json!("open")),
            ("size", json!(0)),
            ("size", json!(MAX_ARCHIVE + 1)),
            (
                "browser_download_url",
                json!("https://other.example.org/program"),
            ),
            ("digest", Value::Null),
            ("digest", json!("sha256:xyz")),
            ("name", json!("pagacode.zip.sha256")),
        ] {
            let mut bad = meta.clone();
            bad["assets"][0][key] = value;
            assert!(parse(&bad).package(platform).is_err(), "{key}");
        }
        let duplicate = meta["assets"][0].clone();
        meta["assets"].as_array_mut().unwrap().push(duplicate);
        assert!(parse(&meta).package(platform).is_err());
    }
    assert!(target("windows", "x86").is_err());
    assert!(target("android", "aarch64").is_err());
}

#[test]
fn rejects_invalid_release_metadata() {
    for tag in [
        "v01.2.3",
        "v1.0",
        "v1.2.3-rc.1",
        "v1.2.3+build",
        "1.2.3",
        "v1.2.3/../x",
    ] {
        let mut m = fixture(b"x");
        m["tag_name"] = json!(tag);
        assert!(Release::parse(m.to_string().as_bytes()).is_err(), "{tag}");
    }
    for key in ["draft", "prerelease"] {
        let mut m = fixture(b"x");
        m[key] = json!(true);
        assert!(Release::parse(m.to_string().as_bytes()).is_err());
        m.as_object_mut().unwrap().remove(key);
        assert!(Release::parse(m.to_string().as_bytes()).is_err());
    }
    assert!(Release::parse(std::io::repeat(b' ')).is_err());
}

fn installed(dir: &Path) -> std::path::PathBuf {
    let path = dir.join(format!("旧 程序{}", env::consts::EXE_SUFFIX));
    fs::write(&path, b"old").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
    }
    path
}

#[test]
fn check_equal_and_newer_installs_do_not_download() {
    let dir = tempdir().unwrap();
    let path = installed(dir.path());
    let meta = fixture(b"archive");
    for (current, check) in [
        ("1.9.9", true),
        ("1.12.3", false),
        ("1.12.3+dev", false),
        ("2.0.0", false),
    ] {
        update(&path, current, check, fetch(&meta, None)).unwrap();
    }
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

fn archive_bytes(windows: bool, name: &str, data: &[u8]) -> Vec<u8> {
    if windows {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
        writer.finish().unwrap().into_inner()
    } else {
        let mut writer = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_cksum();
        writer.append_data(&mut header, name, data).unwrap();
        writer.into_inner().unwrap().finish().unwrap()
    }
}

#[test]
fn extracts_only_the_regular_program_in_the_matching_release_directory() {
    let tar_base = "pagacode_v1.12.3_linux_amd64";
    let zip_base = "pagacode_v1.12.3_windows_arm64";
    for (base, extension, name) in [
        (zip_base, "zip", "pagacode.exe"),
        (tar_base, "tar.gz", "pagacode"),
    ] {
        let windows = extension == "zip";
        let archive = format!("{base}.{extension}");
        let member = format!("{base}/{name}");
        let mut out = Vec::new();
        let data = archive_bytes(windows, &member, b"program");
        archive::extract(Cursor::new(data), &mut out, &archive).unwrap();
        assert_eq!(out, b"program");
        for wrong in [
            name.to_string(),
            format!("subdir/{name}"),
            format!("{base}/nested/{name}"),
            member.replace("1.12.3", "1.12.4"),
        ] {
            let other = archive_bytes(windows, &wrong, b"wrong");
            assert!(archive::extract(Cursor::new(other), &mut out, &archive).is_err());
        }
        let empty = archive_bytes(windows, &member, b"");
        assert!(archive::extract(Cursor::new(empty), &mut out, &archive).is_err());
        assert_eq!(out, b"program");
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.add_symlink(
        format!("{zip_base}/pagacode.exe"),
        "other",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    assert!(
        archive::extract(
            zip.finish().unwrap(),
            &mut Vec::new(),
            &format!("{zip_base}.zip")
        )
        .is_err()
    );
    for link in [false, true] {
        let mut writer = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        if link {
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("other").unwrap();
        }
        for _ in 0..2 {
            writer
                .append_data(&mut header, format!("{tar_base}/pagacode"), &b"x"[..])
                .unwrap();
        }
        let data = writer.into_inner().unwrap().finish().unwrap();
        assert!(
            archive::extract(
                Cursor::new(data),
                &mut Vec::new(),
                &format!("{tar_base}.tar.gz")
            )
            .is_err()
        );
    }
}

#[test]
fn damaged_or_unrunnable_download_preserves_original_and_cleans_up() {
    let dir = tempdir().unwrap();
    let path = installed(dir.path());
    let meta = fixture(b"broken");
    for body in [&b"broken"[..], b"broKen", b"longer body", b"bad"] {
        assert!(update(&path, "1.9.0", false, fetch(&meta, Some(body))).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
    }
    let bytes = archive_bytes(cfg!(windows), &program_member("1.12.3"), b"not executable");
    assert!(update(&path, "1.9.0", false, fetch(&fixture(&bytes), Some(&bytes))).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn windows_restore_on_failed_second_rename() {
    let dir = tempdir().unwrap();
    let path = installed(dir.path());
    let stage = tempfile::tempdir_in(dir.path()).unwrap();
    let missing = stage.path().join("missing.exe");
    assert!(activate_windows(&path, &missing, stage).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn running_image_can_be_replaced() {
    // Exercise the same open handle and image locks as a live update, even
    // on Windows. Only a disposable copy of this test runner is replaced.
    const MARKER: &str = "PAGACODE_TEST_IMAGE";
    let this = env::current_exe().unwrap();
    if let Some(copy) = env::var_os(MARKER) {
        let path = Path::new(&copy);
        assert_eq!(this.file_name().unwrap(), "running-test.exe");
        assert!(same_file::is_same_file(path, &this).unwrap());
        let original = File::open(path).unwrap();
        original.try_lock().unwrap();
        let stage = tempfile::tempdir_in(path.parent().unwrap()).unwrap();
        let candidate = stage.path().join("candidate.exe");
        fs::write(&candidate, b"new").unwrap();
        activate(path, &candidate, stage).unwrap();
        return;
    }
    let dir = tempdir().unwrap();
    let path = dir.path().join("running-test.exe");
    fs::copy(this, &path).unwrap();
    let result = Command::new(&path)
        .args(["--exact", "update::tests::running_image_can_be_replaced"])
        .env(MARKER, &path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert_eq!(fs::read(path).unwrap(), b"new");
}

#[test]
fn validates_the_candidate_before_replacing_only_the_executable() {
    let dir = tempdir().unwrap();
    let path = installed(dir.path());
    let config = dir.path().join("projects.json");
    fs::write(&config, b"unmodified").unwrap();
    let name = format!("pagacode{}", env::consts::EXE_SUFFIX);
    let build = tempdir().unwrap();
    let candidate = build.path().join(&name);
    let source = build.path().join("fixture.rs");
    fs::write(
        &source,
        r#"fn main() {
        assert_eq!(std::env::args().nth(1).as_deref(), Some("--version"));
        println!("PagaCode 1.12.3 protocol 1");
    }"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&candidate)
            .status()
            .unwrap()
            .success()
    );
    let binary = fs::read(&candidate).unwrap();
    let data = archive_bytes(cfg!(windows), &program_member("1.12.3"), &binary);
    let metadata = fixture(&data);
    let mut bad_digest = metadata.clone();
    bad_digest["assets"][0]["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
    let error = update(&path, "1.0.0", false, fetch(&bad_digest, Some(&data))).unwrap_err();
    assert!(error.contains("SHA-256"));
    assert_eq!(fs::read(&path).unwrap(), b"old");
    let wrong_version = archive_bytes(cfg!(windows), &program_member("1.12.4"), &binary);
    let mismatch = fixture(&wrong_version)
        .to_string()
        .replace("1.12.3", "1.12.4");
    let mismatch = serde_json::from_str(&mismatch).unwrap();
    let error = update(
        &path,
        "1.0.0",
        false,
        fetch(&mismatch, Some(&wrong_version)),
    )
    .unwrap_err();
    assert!(error.contains("version check"));
    assert_eq!(fs::read(&path).unwrap(), b"old");

    update(&path, "1.12.3-rc.1", false, fetch(&metadata, Some(&data))).unwrap();
    assert_eq!(fs::read(&path).unwrap(), binary);
    assert_eq!(fs::read(&config).unwrap(), b"unmodified");
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o751
        );
    }
}
