use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_pagacode");
struct Project {
    _temp: TempDir,
    root: PathBuf,
    config: PathBuf,
}
impl Project {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("code 项目");
        fs::create_dir_all(root.join("src")).unwrap();
        let config = tmp.path().join("config/projects.json");
        let result = Command::new(BIN)
            .env("PAGACODE_CONFIG", &config)
            .args(["register", "demo"])
            .arg(&root)
            .args(["--code", "--write", "--fts"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        Self {
            _temp: tmp,
            root,
            config,
        }
    }
    fn write(&self, path: &str, body: &str) {
        fs::write(self.root.join(path), body).unwrap();
    }
    fn edit(&self, change: impl FnOnce(&mut Value)) {
        let mut doc: Value = serde_json::from_slice(&fs::read(&self.config).unwrap()).unwrap();
        change(&mut doc["projects"]["demo"]);
        fs::write(&self.config, serde_json::to_vec(&doc).unwrap()).unwrap();
    }
    fn install_fixture(&self) {
        let exe = self
            ._temp
            .path()
            .join(format!("sample{}", std::env::consts::EXE_SUFFIX));
        // Cross-compiled test images may include the target fixture without rustc.
        if let Some(tool) = std::env::var_os("PAGACODE_TEST_TOOL") {
            fs::copy(tool, &exe).unwrap();
        } else {
            let result = Command::new("rustc")
                .args(["--edition=2024", "tests/fixtures/tool.rs", "-o"])
                .arg(&exe)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        self.edit(|p|{
            p["tasks"]=json!({"check":{"program":exe,"args":["test"]},"slow":{"program":exe,"args":["slow"]},"timeout":{"program":exe,"args":["slow"],"timeout_secs":1}});
            p["languages"]=json!({"rust":{"program":exe,"args":["lsp"],"timeout_secs":5}});
        });
    }
    fn connect(&self) -> Client {
        let mut child = Command::new(BIN)
            .arg("serve")
            .env("PAGACODE_CONFIG", &self.config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let read = BufReader::new(child.stdout.take().unwrap());
        Client { child, read, n: 0 }
    }
    fn open(&self, access: &str) -> Client {
        let mut c = self.connect();
        let info=c.ok("hello",json!({"protocol":1,"project":"demo","access":access,"writable":access=="code","run":true}));
        assert_eq!(info["project"], "demo");
        c
    }
}
struct Client {
    child: Child,
    read: BufReader<ChildStdout>,
    n: u64,
}
impl Drop for Client {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}
impl Client {
    fn call(&mut self, op: &str, args: Value) -> Value {
        self.n += 1;
        writeln!(
            self.child.stdin.as_mut().unwrap(),
            "{}",
            json!({"id":self.n,"op":op,"args":args})
        )
        .unwrap();
        let mut line = String::new();
        self.read.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], self.n);
        response
    }
    fn ok(&mut self, op: &str, args: Value) -> Value {
        let doc = self.call(op, args);
        assert!(doc.get("result").is_some(), "{op}: {doc}");
        doc["result"].clone()
    }
    fn wait(&mut self, id: &Value) -> Value {
        self.wait_for(id, Duration::from_secs(8))
    }
    fn wait_for(&mut self, id: &Value, timeout: Duration) -> Value {
        let start = Instant::now();
        loop {
            let r = self.ok("task_status", json!({"task_id":id}));
            if !matches!(r["state"].as_str(), Some("queued" | "running")) {
                return r;
            }
            assert!(start.elapsed() < timeout, "task did not finish: {r}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
fn update_is_an_explicit_cli_command_only() {
    for args in [&["--help"][..], &["update", "--help"]] {
        let output = Command::new(BIN).args(args).output().unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("pagacode update"));
    }
    for args in [["update", "--unknown"], ["serve", "update"]] {
        let output = Command::new(BIN).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    let project = Project::new();
    let mut session = project.open("code");
    assert_eq!(session.call("update", json!({}))["error"], "access_denied");
    assert_eq!(
        session.ok("status", json!({}))["version"],
        env!("CARGO_PKG_VERSION")
    );
}

#[test]
fn registration_builds_declaration_graph_without_returning_source() {
    let p = Project::new();
    p.write("src/Base.java", "class Base {}");
    p.write(
        "src/Tax.java",
        "class Tax { static int fee() { return 1; } }",
    );
    p.write(
        "src/Other.java",
        "class Other { static int fee() { return 0; } }",
    );
    p.write("src/Order.java", "class Order extends Base {\n int total(){ return Tax.fee(); }\n int checkout(){ return total(); }\n}");
    p.write(
        "src/Fake.java",
        "class Fake { String token=\"never\"; int hidden(){return total();} }",
    );
    p.write("src/No.js", "function bad(){ total(); }");
    p.write(
        "src/client.ts",
        "import {pay} from './pay';\nexport function submit(){ /* total() */ pay(); }",
    );
    p.write(
        "src/pay.ts",
        "export function pay(){ return 'not a symbol'; }",
    );
    p.write("src/index.html", "<main>demo</main>");
    p.write("src/theme.css", "main { color: red; }");
    p.write("src/settings.yaml", "name: demo\n");
    p.write("Dockerfile", "FROM scratch\n");
    let registered = Command::new(BIN)
        .env("PAGACODE_CONFIG", &p.config)
        .args(["register", "prebuilt"])
        .arg(&p.root)
        .arg("--view")
        .output()
        .unwrap();
    assert!(registered.status.success());
    let path = fs::read_dir(p.config.parent().unwrap())
        .unwrap()
        .flatten()
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("state-prebuilt-")
        })
        .unwrap()
        .path();
    let db = rusqlite::Connection::open_with_flags(
        path.join("files-v1.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM graph_refs WHERE target='fee' AND kind='calls'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    drop(db);
    let mut c = p.connect();
    let info = c.ok(
        "hello",
        json!({"protocol":1,"project":"prebuilt","access":"view"}),
    );
    assert_eq!(info["graph"], true);
    let cache = c.ok("refresh", json!({}));
    assert_eq!(cache["graph"]["languages"]["java"], 4);
    assert_eq!(cache["graph"]["languages"]["html"], 1);
    assert_eq!(cache["graph"]["languages"]["css"], 1);
    assert_eq!(cache["graph"]["languages"]["yaml"], 1);
    assert_eq!(cache["graph"]["languages"]["dockerfile"], 1);
    let req = json!({"symbol":"checkout","depth":2,"relation":"calls","direction":"out"});
    let r = c.ok("graph", req.clone());
    assert_eq!(r["edges"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!(r["nodes"][2]["path"], "src/Tax.java");
    assert!(!r.to_string().contains("return"));
    let mut again = req.clone();
    again["if_result_sha256"] = r["result_sha256"].clone();
    assert_eq!(c.ok("graph", again)["unchanged"], true);
    let incoming = c.ok(
        "graph",
        json!({"symbol":"total","relation":"calls","direction":"in"}),
    );
    assert_eq!(incoming["nodes"].as_array().unwrap().len(), 2, "{incoming}");
    assert_eq!(incoming["edges"][0]["from"], 1);
    let base = c.ok("graph", json!({"symbol":"Order","relation":"inherits"}));
    assert_eq!(base["nodes"][1]["name"], "Base", "{base}");
    let imports = c.ok(
        "graph",
        json!({"path":"src/client.ts","relation":"imports"}),
    );
    assert_eq!(imports["nodes"][1]["path"], "src/pay.ts", "{imports}");
    let file = c.ok(
        "graph",
        json!({"path":"src/Order.java","relation":"contains","depth":2,"limit":2}),
    );
    assert_eq!(file["truncated"], true, "{file}");
    assert_eq!(
        c.call("graph", json!({"path":"../outside"}))["error"],
        "invalid_path"
    );
    assert_eq!(
        c.call("graph", json!({"symbol":"total","raw":true}))["error"],
        "invalid_arguments"
    );
    for bad in [json!({}), json!({"symbol":"total","depth":4})] {
        assert_eq!(c.call("graph", bad)["error"], "invalid_query");
    }
    let mut status = p.open("status");
    assert_eq!(status.call("graph", req.clone())["error"], "access_denied");
    p.write(
        "src/Order.java",
        "class Order { int checkout() { return fee(); } }",
    );
    c.ok("refresh", json!({}));
    let ambiguous = c.ok("graph", req.clone());
    assert_eq!(ambiguous["edges"][0]["ambiguous"], true);
    assert_eq!(ambiguous["edges"].as_array().unwrap().len(), 2);
    fs::remove_file(p.root.join("src/Tax.java")).unwrap();
    drop(c);
    let mut c = p.connect();
    c.ok(
        "hello",
        json!({"protocol":1,"project":"prebuilt","access":"view"}),
    );
    let changed = c.ok("graph", req);
    assert_eq!(changed["edges"].as_array().unwrap().len(), 1, "{changed}");
    assert_eq!(changed["nodes"][1]["path"], "src/Other.java");
    assert!(changed["edges"][0].get("ambiguous").is_none());
}

// Exercise exactly the command sent by PagaShell, without Bash, a PTY or
// PowerShell pipelines that could transform UTF-8. These are shell tests,
// not a substitute for an administrator-approved SSH deployment check.
#[cfg(windows)]
#[test]
fn windows_native_shell_cmd() {
    check_windows_shell("cmd.exe", &["/d", "/s", "/c", "pagacode serve"]);
}

#[cfg(windows)]
#[test]
fn windows_native_shell_powershell() {
    check_windows_shell(
        r"WindowsPowerShell\v1.0\powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "pagacode serve",
        ],
    );
}

#[cfg(windows)]
fn check_windows_shell(exe: &str, args: &[&str]) {
    let p = Project::new();
    let config = fs::read_to_string(&p.config).unwrap();
    fs::write(&p.config, format!("\u{feff}{config}")).unwrap();
    p.write("src/中文.txt", "line 1\r\n第二行\r\n");
    let bin = PathBuf::from(BIN).canonicalize().unwrap();
    let directory = bin
        .parent()
        .unwrap()
        .to_str()
        .unwrap()
        .trim_start_matches(r"\\?\");
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let path = std::env::join_paths(
        std::iter::once(PathBuf::from(directory))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let frames = [
        json!({"id":1,"op":"hello","args":{"protocol":1,"project":p.root,"access":"code"}}),
        json!({"id":2,"op":"read","args":{"files":[{"path":"src/中文.txt","max_lines":2}]}}),
    ];
    let mut child = Command::new(system.join(exe))
        .args(args)
        .env("PATH", &path)
        .env("PAGACODE_CONFIG", &p.config)
        .current_dir(p._temp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for frame in &frames {
        write!(stdin, "{frame}\r\n").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{exe} exited with {}",
        output.status
    );
    let data = String::from_utf8(output.stdout).unwrap();
    let replies: Vec<Value> = data
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["result"]["os"], "windows");
    assert_eq!(replies[0]["result"]["project"], "demo");
    assert_eq!(replies[1]["result"]["files"][0]["path"], "src/中文.txt");
    assert_eq!(
        replies[1]["result"]["files"][0]["content"],
        "line 1\r\n第二行\r\n"
    );
}

#[test]
fn refuses_a_hard_link_to_the_policy() {
    let p = Project::new();
    fs::hard_link(&p.config, p.root.join("alias.json")).unwrap();
    let reply = p.connect().call(
        "hello",
        json!({"project":"demo","protocol":1,"access":"status"}),
    );
    assert_eq!(reply["error"], "unsafe_config");
}

#[test]
fn session_is_bound_and_revocable() {
    let p = Project::new();
    let mut c = p.connect();
    assert_eq!(c.call("status", json!({}))["error"], "hello_required");
    assert_eq!(
        c.call(
            "hello",
            json!({"project":"demo","protocol":2,"access":"code"})
        )["error"],
        "protocol_mismatch"
    );
    assert_eq!(
        c.call(
            "hello",
            json!({"project":"unknown","protocol":1,"access":"code"})
        )["error"],
        "project_not_registered"
    );
    c.ok(
        "hello",
        json!({"protocol":1,"project":"demo","access":"status"}),
    );
    assert_eq!(c.call("hello", json!({}))["error"], "already_bound");
    for op in [
        "read",
        "search",
        "refresh",
        "preview",
        "apply",
        "task_start",
        "lsp",
        "git_status",
        "exec",
    ] {
        assert_eq!(c.call(op, json!({}))["error"], "access_denied");
    }
    let mut view = p.open("view");
    assert_eq!(
        view.call("search", json!({"query":"x"}))["error"],
        "access_denied"
    );
    view.ok("search", json!({"kind":"file"}));
    p.edit(|policy| policy["access"] = json!("status"));
    assert_eq!(view.call("status", json!({}))["error"], "policy_changed");
    assert_eq!(
        p.connect().call(
            "hello",
            json!({"protocol":1,"project":"demo","access":"code"})
        )["error"],
        "access_denied"
    );
}

#[test]
fn paths_and_sensitive_content_are_rejected() {
    let p = Project::new();
    p.write("secret.txt", "password=hidden");
    p.write("normal.txt", "accepted");
    fs::hard_link(p.root.join("normal.txt"), p.root.join("alias")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&p.config, p.root.join("linked")).unwrap();
    let mut c = p.open("code");
    for path in [
        "../config/projects.json",
        "/etc/passwd",
        "C:/src",
        "a\\b",
        "file:alternate",
        "nul.txt",
        "folder/./file",
        ".git/config",
        ".env",
        "secret.txt",
        "alias",
        "linked",
        "dir//name",
    ] {
        let r = c.call("read", json!({"files":[{"path":path}]}));
        assert!(r["error"].is_string(), "{path}: {r}");
        assert!(!r.to_string().contains("hidden"));
    }
    assert_eq!(
        c.call("search", json!({"query":"hidden"}))["result"]["rows"],
        json!([])
    );
    assert_eq!(
        c.call("search", json!({"kind":"file","root":"../"}))["error"],
        "invalid_arguments"
    );
}

#[test]
fn fts_symbols_cursors_and_local_reads() {
    let p = Project::new();
    p.write(
        "src/mod.rs",
        "fn hello() {\n    // testString 中文😀\n}\nfn goodbye() {}\n",
    );
    p.write("src/other.rs", "fn goodbye() {}\n");
    let mut c = p.open("code");
    let first = c.ok("search", json!({"query":"goodbye","limit":1}));
    assert_eq!(first["next_offset"], 1);
    let next = c.ok(
        "search",
        json!({"query":"goodbye","limit":1,"offset":1,"revision":first["revision"]}),
    );
    assert_eq!(next["rows"][0]["path"], "src/other.rs");
    let symbol = c.ok("search", json!({"kind":"symbol","query":"hello"}));
    assert_eq!(symbol["rows"][0]["end_line"], 3);
    let doc=c.ok("read",json!({"files":[{"path":"src/mod.rs","symbol":"hello"},{"path":"src/mod.rs","start_line":4}]}));
    assert_eq!(
        doc["files"][0]["content"],
        "fn hello() {\n    // testString 中文😀\n}\n"
    );
    let same = c.ok(
        "read",
        json!({"files":[{"path":"src/mod.rs","if_sha256":doc["files"][0]["sha256"]}]}),
    );
    assert_eq!(same["files"][0]["unchanged"], true);
    assert!(!same.to_string().contains("testString"));
    p.write("src/mod.rs", "fn changed() {}");
    c.ok("refresh", json!({}));
    assert_eq!(c.ok("search", json!({"query":"hello"}))["rows"], json!([]));
    assert_eq!(
        c.call(
            "search",
            json!({"query":"goodbye","offset":1,"revision":first["revision"]})
        )["error"],
        "stale_cursor"
    );
    drop(c);
    assert_eq!(
        p.open("code").ok("search", json!({"query":"changed"}))["rows"][0]["line"],
        1
    );
}

#[test]
fn registration_by_directory_and_unrelated_policy_updates() {
    let p = Project::new();
    let mut client = p.connect();
    let dir = p.root.canonicalize().unwrap();
    let info = client.ok("hello", json!({"protocol":1,"project":dir,"access":"code"}));
    assert_eq!(info["project"], "demo");
    let other = p._temp.path().join("other");
    fs::create_dir(&other).unwrap();
    let status = Command::new(BIN)
        .env("PAGACODE_CONFIG", &p.config)
        .args(["register", "other"])
        .arg(&other)
        .output()
        .unwrap();
    assert!(status.status.success());
    assert_eq!(client.ok("status", json!({}))["project"], "demo");
    let mut client = p.connect();
    client.ok(
        "hello",
        json!({"protocol":1,"project":p.root,"access":"code"}),
    );
}

#[test]
fn external_changes_regex_and_conditional_search() {
    let p = Project::new();
    p.write("a.txt", "entry\nbefore\n");
    let mut c = p.open("code");
    let query = |word: &str| json!({"kind":"text","query":word});
    let first = c.ok("search", query("before"));
    let same = c.ok(
        "search",
        json!({"query":"before","if_result_sha256":first["result_sha256"]}),
    );
    assert!(
        same.get("rows").is_none() && same["unchanged"] == true,
        "{same}"
    );
    let line = c.ok("search", json!({"query":"^before$","regex":true}));
    assert_eq!(line["rows"][0]["line"], 2);
    for (new_text, hits) in [(Some("entry\nafter!\n"), 1), (None, 0)] {
        if let Some(text) = new_text {
            p.write("a.txt", text);
        } else {
            fs::remove_file(p.root.join("a.txt")).unwrap();
        }
        let start = Instant::now();
        loop {
            let found = c.ok("search", query("after!"));
            if found["rows"].as_array().unwrap().len() == hits
                && found["revision"] != first["revision"]
                && found["incomplete"] == false
            {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(6), "{found}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
fn unicode_continuations_and_legacy_encodings() {
    let p = Project::new();
    p.write("huge.txt", &format!("{}\r\nend\n", "x".repeat(15999)));
    p.write("emoji.txt", "🦀中\n");
    fs::write(p.root.join("legacy.txt"), [0xd6, 0xd0, 0xce, 0xc4]).unwrap();
    let mut c = p.open("code");
    let r = c.ok("read", json!({"files":[{"path":"huge.txt"}]}));
    let next = &r["files"][0];
    let more=c.ok("read",json!({"files":[{"path":"huge.txt","start_line":next["next_start_line"],"start_column":next["next_column"]}]}));
    assert_eq!(more["files"][0]["content"], "\r\nend\n");
    assert_eq!(
        c.call(
            "read",
            json!({"files":[{"path":"emoji.txt","start_column":2}]})
        )["error"],
        "invalid_column"
    );
    assert_eq!(
        c.ok(
            "read",
            json!({"files":[{"path":"emoji.txt","start_column":3}]})
        )["files"][0]["content"],
        "中\n"
    );
    let read = json!({"files":[{"path":"legacy.txt","encoding":"gb18030"}]});
    assert_eq!(c.ok("read", read.clone())["files"][0]["content"], "中文");
    let created = c.ok("preview",json!({"files":[{"path":"legacy.txt","encoding":"gb18030","edits":[{"old_text":"文","new_text":"国"}]}]}));
    c.ok("apply", json!({"change_id":created["change_id"]}));
    assert_eq!(
        fs::read(p.root.join("legacy.txt")).unwrap(),
        [0xd6, 0xd0, 0xb9, 0xfa]
    );
}

#[test]
fn preview_hash_conflict_batch_apply_and_rollback() {
    let p = Project::new();
    let mut c = p.open("code");
    p.write("a.txt", "\u{feff}first\r\nsecond\r\n");
    let patch = json!({"files":[{"path":"a.txt","edits":[{"old_text":"second\n","new_text":"last\n"}]},{"path":"b.txt","create":true,"content":"hello\n"}]});
    let preview = c.ok("preview", patch.clone());
    let arg = json!({"change_id":preview["change_id"]});
    assert_eq!(c.ok("describe", arg.clone())["diff"], preview["diff"]);
    assert!(!p.root.join("b.txt").exists());
    p.write("a.txt", "edited elsewhere");
    assert_eq!(c.call("apply", arg.clone())["error"], "conflict");
    assert!(!p.root.join("b.txt").exists());
    p.write("a.txt", "\u{feff}first\r\nsecond\r\n");
    assert_eq!(c.ok("apply", arg.clone())["count"], 2);
    assert_eq!(
        fs::read_to_string(p.root.join("a.txt")).unwrap(),
        "\u{feff}first\r\nlast\r\n"
    );
    assert_eq!(
        c.ok("search", json!({"query":"hello"}))["rows"][0]["path"],
        "b.txt"
    );
    assert_eq!(c.ok("rollback", arg.clone())["count"], 2);
    assert_eq!(
        fs::read_to_string(p.root.join("a.txt")).unwrap(),
        "\u{feff}first\r\nsecond\r\n"
    );
    assert!(!p.root.join("b.txt").exists());
    assert_eq!(c.call("rollback", arg)["error"], "change_expired");
}

#[test]
fn detached_tasks_cancellation_and_language_requests() {
    let p = Project::new();
    p.install_fixture();
    p.write("src/mod.rs", "fn hello() {}");
    let mut c = p.open("code");
    assert_eq!(
        c.call("task_start", json!({"name":"check","args":["unexpected"]}))["error"],
        "invalid_arguments"
    );
    let task = c.ok("task_start", json!({"name":"check"}));
    drop(c);
    let mut c = p.open("code");
    let task_id = &task["task_id"];
    let result = c.wait(task_id);
    assert_eq!(result["state"], "succeeded", "{result}");
    assert_eq!(result["tests"]["passed"], 17);
    assert_eq!(result["diagnostics"][0]["line"], 3);
    assert!(!result.to_string().contains("unused code"));
    let status = p.open("status").wait(task_id);
    assert!(status.get("diagnostics").is_none());
    let slow = c.ok("task_start", json!({"name":"slow"}));
    c.ok("task_cancel", json!({"task_id":slow["task_id"]}));
    assert_eq!(c.wait(&slow["task_id"])["state"], "cancelled");
    let slow = c.ok("task_start", json!({"name":"timeout"}));
    assert_eq!(c.wait(&slow["task_id"])["state"], "timed_out");
    assert_eq!(
        c.ok("task_list", json!({}))["tasks"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let query = |method: &str| json!({"path":"src/mod.rs","line":1,"column":4,"method":method});
    assert_eq!(c.ok("lsp", query("hover"))["text"], "fn hello()");
    assert_eq!(c.ok("lsp", query("diagnostic"))["rows"][0]["column"], 8);
    assert_eq!(c.ok("lsp", query("definition"))["omitted"], 1);
    assert_eq!(
        c.call("lsp", query("executeCommand"))["error"],
        "invalid_method"
    );
}

#[test]
#[ignore = "requires the host Cargo and Rust toolchain on the test machine"]
fn native_build_and_diagnostics() {
    let p = Project::new();
    p.write(
        "Cargo.toml",
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    p.write(
        "src/lib.rs",
        "pub fn count() -> u32 { 42 }\n#[test]\nfn verifies() { assert_eq!(count(), 42); }\n",
    );
    p.edit(|policy| {
        policy["tasks"] = json!({"test":{
            "program":env!("CARGO"),
            "args":["test","--lib","--offline","--color","never"],
            "timeout_secs":60
        }});
    });
    let mut c = p.open("code");
    let plan = c.ok(
        "preview",
        json!({"files":[{
            "path":"src/lib.rs",
            "edits":[{"old_text":"{ 42 }","new_text":"{ unresolved_name }"}]
        }]}),
    );
    let change = json!({"change_id":plan["change_id"]});
    assert_eq!(c.ok("apply", change.clone())["count"], 1);
    let task = c.ok("task_start", json!({"name":"test"}));
    let failed = c.wait_for(&task["task_id"], Duration::from_secs(65));
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_ne!(failed["exit_code"], 0);
    assert_eq!(failed["diagnostics"][0]["path"], "src/lib.rs", "{failed}");
    assert_eq!(failed["diagnostics"][0]["line"], 1);
    assert_eq!(failed["diagnostics"][0]["severity"], "error");
    assert!(!failed.to_string().contains("unresolved_name"));
    let restricted = p.open("status").wait(&task["task_id"]);
    assert_eq!(restricted["errors"], failed["errors"]);
    assert!(restricted.get("diagnostics").is_none());
    assert_eq!(c.ok("rollback", change)["count"], 1);
    let task = c.ok("task_start", json!({"name":"test"}));
    drop(c);
    let passed = p
        .open("code")
        .wait_for(&task["task_id"], Duration::from_secs(65));
    assert_eq!(passed["state"], "succeeded", "{passed}");
    assert_eq!(passed["exit_code"], 0);
    assert_eq!(passed["tests"], json!({"passed":1,"failed":0,"skipped":0}));
}

#[test]
#[ignore = "set PAGACODE_CLANGD to a trusted absolute clangd path"]
fn native_clangd() {
    let p = Project::new();
    let exe = std::env::var_os("PAGACODE_CLANGD").expect("PAGACODE_CLANGD");
    p.edit(|policy| {
        policy["languages"] = json!({"c":{"program":PathBuf::from(exe),
            "args":["--background-index=false","--clang-tidy=false"],"timeout_secs":15}});
    });
    p.write(
        "src/main.c",
        "int sum(int a,int b){return a+b;}\nint main(void){return sum(1,2);}\n",
    );
    let mut c = p.open("code");
    let query = |method: &str| json!({"path":"src/main.c","line":2,"column":24,"method":method});
    let hover = c.ok("lsp", query("hover"));
    assert!(
        hover["text"].as_str().is_some_and(|s| s.contains("sum")),
        "{hover}"
    );
    let definition = c.ok("lsp", query("definition"));
    assert_eq!(definition["rows"][0]["path"], "src/main.c", "{definition}");
    assert_eq!(definition["rows"][0]["line"], 1);
}

#[test]
fn scoped_git_status_and_diff() {
    let p = Project::new();
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
        .find(|path| path.is_file())
        .unwrap();
    p.edit(|policy| policy["git"] = json!(git));
    let run = |args: &[&str]| {
        let status = Command::new(&git)
            .current_dir(&p.root)
            .args([
                "-c",
                "user.name=PagaCode Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=none",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
    };
    run(&["init"]);
    p.write("demo.txt", "base\n");
    run(&["add", "demo.txt"]);
    run(&["commit", "-m", "base"]);
    p.write("demo.txt", "stage\n");
    run(&["add", "demo.txt"]);
    p.write("demo.txt", "working\n");
    p.write(".env", "hidden");
    let mut c = p.open("code");
    let status = c.ok("git_status", json!({}));
    assert_eq!(status["files"][0]["xy"], "MM");
    assert!(!status.to_string().contains(".env"));
    assert!(
        c.ok("git_diff", json!({"path":"demo.txt","staged":true}))["diff"]
            .as_str()
            .unwrap()
            .contains("+stage")
    );
    assert!(
        c.ok("git_diff", json!({"path":"demo.txt"}))["diff"]
            .as_str()
            .unwrap()
            .contains("+working")
    );
}

#[test]
fn graph_resolves_optional_chaining_and_pointer_calls() {
    let p = Project::new();
    p.write(
        "src/Tax.ts",
        "export class Tax { static fee() { return 1; } }",
    );
    p.write(
        "src/Other.ts",
        "export class Other { static fee() { return 0; } }",
    );
    p.write("src/call.ts", "function run() { return Tax?.fee(); }");
    p.write(
        "src/ledger.cpp",
        "class Ledger { void pay() {} };\nvoid runCpp(Ledger* Ledger) { Ledger->pay(); }",
    );
    p.write("src/Main.JAVA", "class Main { void hello() {} }");
    let mut c = p.open("code");
    let ts_graph = c.ok(
        "graph",
        json!({"symbol":"run","relation":"calls","direction":"out"}),
    );
    assert_eq!(ts_graph["edges"].as_array().unwrap().len(), 1, "{ts_graph}");
    assert_eq!(ts_graph["nodes"][1]["path"], "src/Tax.ts");
    let cpp_graph = c.ok(
        "graph",
        json!({"symbol":"runCpp","relation":"calls","direction":"out"}),
    );
    assert_eq!(
        cpp_graph["edges"].as_array().unwrap().len(),
        1,
        "{cpp_graph}"
    );
    assert_eq!(cpp_graph["nodes"][1]["name"], "pay");
    let java_sym = c.ok("search", json!({"kind":"symbol","query":"hello"}));
    assert_eq!(java_sym["rows"][0]["path"], "src/Main.JAVA");
}
