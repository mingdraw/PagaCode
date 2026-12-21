use crate::{
    config::{self, Access, Grant, private_dir},
    files::nonce,
    protocol::{Result, parse_args},
    report,
};
use command_group::{CommandGroup, GroupChild};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// Tools are configured on the target. Never evaluate a command, environment variable
// or working directory supplied by the client.
pub fn command(exe: &Path, root: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.current_dir(config::tool_path(root))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear();
    for key in [
        "HOME",
        "USER",
        "USERPROFILE",
        "SystemRoot",
        "WINDIR",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMDATA",
        "PATH",
        "PATHEXT",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "JAVA_HOME",
        "GOROOT",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "ANDROID_HOME",
        "FLUTTER_ROOT",
        "DEVELOPER_DIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

pub struct Group(pub GroupChild);
impl Drop for Group {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn capture(mut stream: impl Read + Send + 'static, max: usize) -> mpsc::Receiver<(Vec<u8>, bool)> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0; 16384];
        let mut truncated = false;
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let used = n.min(max - out.len());
                    out.extend_from_slice(&buf[..used]);
                    truncated |= used != n;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    truncated = true;
                    break;
                }
            }
        }
        let _ = tx.send((out, truncated));
    });
    rx
}

pub fn output(cmd: &mut Command, limit: usize) -> Result<Vec<u8>> {
    let mut group = Group(cmd.group_spawn().map_err(|_| "program_unavailable")?);
    let rx = capture(
        group.0.inner().stdout.take().ok_or("missing_stdout")?,
        limit,
    );
    let start = Instant::now();
    loop {
        if let Some(status) = group.0.try_wait().map_err(|_| "program_failed")? {
            if !status.success() {
                return Err("program_failed");
            }
            let (data, limited) = rx
                .recv_timeout(Duration::from_secs(1))
                .map_err(|_| "pipe_timeout")?;
            if limited {
                return Err("output_too_large");
            }
            return Ok(data);
        }
        if start.elapsed() > Duration::from_secs(12) {
            return Err("program_timeout");
        }
        thread::sleep(Duration::from_millis(15));
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    task_id: String,
    name: String,
    state: String,
    started: u64,
    finished: Option<u64>,
    exit_code: Option<i32>,
    report: Option<Value>,
}
impl Job {
    fn active(&self) -> bool {
        matches!(self.state.as_str(), "queued" | "running")
    }
    fn public(&self, access: Access, details: bool) -> Value {
        let mut value = json!({"task_id":self.task_id,"name":self.name,"state":self.state,"started":self.started,"finished":self.finished,"exit_code":self.exit_code});
        if details && let Some(r) = &self.report {
            value["tests"] = r["tests"].clone();
            value["errors"] = r["errors"].clone();
            value["warnings"] = r["warnings"].clone();
            value["truncated"] = r["truncated"].clone();
            if access == Access::Code {
                value["diagnostics"] = r["diagnostics"].clone();
            }
        }
        value
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    task_id: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn valid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn path(dir: &Path, id: &str, ext: &str) -> PathBuf {
    dir.join(format!("{id}.{ext}"))
}
fn locked(p: &Path) -> Result<File> {
    if p.is_symlink() {
        return Err("unsafe_state");
    }
    let f = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(p)
        .map_err(|_| "state_unavailable")?;
    f.try_lock().map_err(|_| "task_busy")?;
    Ok(f)
}

fn save(dir: &Path, job: &Job) -> Result<()> {
    let tmp = path(dir, &nonce()?, "tmp");
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp).map_err(|_| "state_unavailable")?;
    let bytes = serde_json::to_vec(job).map_err(|_| "encode_failed")?;
    let result = f.write_all(&bytes).and_then(|_| f.sync_all());
    drop(f);
    if result
        .and_then(|_| fs::rename(&tmp, path(dir, &job.task_id, "json")))
        .is_err()
    {
        let _ = fs::remove_file(&tmp);
        return Err("state_unavailable");
    }
    Ok(())
}

fn load(dir: &Path, id: &str) -> Result<Job> {
    if !valid(id) {
        return Err("invalid_task_id");
    }
    let p = path(dir, id, "json");
    let md = fs::symlink_metadata(&p).map_err(|_| "task_unknown")?;
    if !md.is_file() || md.len() > 128 * 1024 {
        return Err("invalid_state");
    }
    let job: Job = serde_json::from_slice(&fs::read(p).map_err(|_| "task_unknown")?)
        .map_err(|_| "invalid_state")?;
    if job.task_id != id {
        return Err("invalid_state");
    }
    Ok(job)
}

fn recover(dir: &Path, id: &str) -> Result<Job> {
    let mut job = load(dir, id)?;
    if job.active()
        && (job.state == "running" || now().saturating_sub(job.started) > 15)
        && let Ok(_guard) = locked(&path(dir, id, "lock"))
    {
        job = load(dir, id)?;
        if job.active() {
            job.state = "interrupted".into();
            job.finished = Some(now());
            save(dir, &job)?;
        }
    }
    Ok(job)
}
fn jobs(dir: &Path) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    for entry in fs::read_dir(dir)
        .map_err(|_| "state_unavailable")?
        .flatten()
    {
        let file = entry.path();
        if file.extension().is_some_and(|e| e == "json")
            && let Some(id) = file.file_stem().and_then(|s| s.to_str())
            && valid(id)
        {
            jobs.push(recover(dir, id)?);
        }
    }
    jobs.sort_by_key(|j| std::cmp::Reverse(j.started));
    Ok(jobs)
}

fn start(grant: &Grant, dir: &Path, args: Value) -> Result<Value> {
    let spec: Start = parse_args(args)?;
    if !grant.policy.tasks.contains_key(&spec.name) {
        return Err("unknown_preset");
    }
    let _guard = locked(&dir.join("start.lock"))?;
    let all = jobs(dir)?;
    if all.iter().filter(|j| j.active()).count() >= 4 {
        return Err("too_many_tasks");
    }
    for job in all.iter().filter(|j| !j.active()).skip(47) {
        for ext in ["json", "lock", "cancel"] {
            let _ = fs::remove_file(path(dir, &job.task_id, ext));
        }
    }
    let mut job = Job {
        task_id: nonce()?,
        name: spec.name,
        state: "queued".into(),
        started: now(),
        finished: None,
        exit_code: None,
        report: None,
    };
    save(dir, &job)?;
    let mut cmd = Command::new(std::env::current_exe().map_err(|_| "worker_missing")?);
    cmd.args(["__worker", &grant.id, &job.task_id, &grant.config_hash])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and detaches this worker from the SSH transport.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x00000008 | 0x00000200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    }
    match cmd.spawn() {
        Ok(mut child) => {
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(_) => {
            job.state = "failed".into();
            job.finished = Some(now());
            save(dir, &job)?;
            return Err("worker_unavailable");
        }
    }
    Ok(job.public(grant.policy.access, false))
}

pub fn task(grant: &Grant, op: &str, args: Value) -> Result<Value> {
    private_dir(&grant.state)?;
    let dir = grant.state.join("tasks");
    private_dir(&dir)?;
    let access = grant.policy.access;
    match op {
        "task_start" => start(grant, &dir, args),
        "task_list" if args == json!({}) => Ok(
            json!({"tasks":jobs(&dir)?.iter().map(|j|j.public(access,false)).collect::<Vec<_>>()}),
        ),
        "task_cancel" | "task_status" => {
            let id: Id = parse_args(args)?;
            let job = recover(&dir, &id.task_id)?;
            let mut result = job.public(access, true);
            if op == "task_cancel" && job.active() {
                let p = path(&dir, &job.task_id, "cancel");
                if let Err(e) = OpenOptions::new().write(true).create_new(true).open(p)
                    && e.kind() != std::io::ErrorKind::AlreadyExists
                {
                    return Err("cancel_failed");
                }
                result["cancel_requested"] = json!(true);
            }
            Ok(result)
        }
        _ => Err("invalid_arguments"),
    }
}

pub fn worker(project: &str, id: &str, revision: &str) -> Result<()> {
    let grant = config::grant(project, Access::Status, false, true)?;
    if !valid(id) || revision != grant.config_hash {
        return Err("policy_changed");
    }
    private_dir(&grant.state)?;
    let dir = grant.state.join("tasks");
    private_dir(&dir)?;
    let _guard = locked(&path(&dir, id, "lock"))?;
    let mut job = load(&dir, id)?;
    if job.state != "queued" {
        return Err("task_inactive");
    }
    let spec = grant.policy.tasks.get(&job.name).ok_or("unknown_preset")?;
    let cancel = path(&dir, id, "cancel");
    let root = &grant.policy.root;
    let run = |job: &mut Job| -> Result<&'static str> {
        if cancel.exists() {
            return Ok("cancelled");
        }
        job.state = "running".into();
        save(&dir, job)?;
        let mut cmd = command(&spec.program, root);
        cmd.args(&spec.args).stderr(Stdio::piped());
        let mut group = Group(cmd.group_spawn().map_err(|_| "failed")?);
        let out = capture(group.0.inner().stdout.take().ok_or("failed")?, 1024 * 1024);
        let err = capture(group.0.inner().stderr.take().ok_or("failed")?, 1024 * 1024);
        let start = Instant::now();
        let mut check = Instant::now();
        let state = loop {
            if let Some(status) = group.0.try_wait().map_err(|_| "failed")? {
                job.exit_code = status.code();
                break if status.success() {
                    "succeeded"
                } else {
                    "failed"
                };
            }
            if cancel.exists() {
                break "cancelled";
            }
            if start.elapsed() >= Duration::from_secs(spec.timeout_secs) {
                break "timed_out";
            }
            if check.elapsed() >= Duration::from_secs(1) {
                if config::revision(project).as_deref() != Ok(revision) {
                    break "policy_changed";
                }
                check = Instant::now();
            }
            thread::sleep(Duration::from_millis(80));
        };
        drop(group);
        let (mut buf, cut1) = out
            .recv_timeout(Duration::from_secs(1))
            .unwrap_or((vec![], true));
        let (stderr, cut2) = err
            .recv_timeout(Duration::from_secs(1))
            .unwrap_or((vec![], true));
        buf.push(b'\n');
        buf.extend(stderr);
        job.report = Some(report::summarize(
            root,
            &String::from_utf8_lossy(&buf),
            cut1 || cut2,
            spec.retain_messages,
        ));
        Ok(state)
    };
    job.state = run(&mut job).unwrap_or("failed").into();
    job.finished = Some(now());
    save(&dir, &job)?;
    let _ = fs::remove_file(cancel);
    Ok(())
}
