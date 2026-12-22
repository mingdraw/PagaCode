use crate::{
    config::{self, Access, Grant},
    files::{self, Root},
    index::Index,
    lsp,
    patch::PatchBook,
    process, vcs,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

pub type Result<T> = std::result::Result<T, &'static str>;
const VERSION: u32 = 1;
const MAX_REQUEST: usize = 512 * 1024;
const MAX_REPLY: usize = 128 * 1024;

pub fn parse_args<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|_| "invalid_arguments")
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    op: String,
    args: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    protocol: u32,
    project: String,
    access: Access,
    #[serde(default)]
    writable: bool,
    #[serde(default)]
    run: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

struct Session {
    grant: Grant,
    root: Root,
    index: Option<Index>,
    patches: PatchBook,
    server: lsp::Client,
}

impl Session {
    fn open(args: Value) -> Result<Self> {
        let h: Hello = parse_args(args)?;
        if h.protocol != VERSION {
            return Err("protocol_mismatch");
        }
        let grant = config::grant(&h.project, h.access, h.writable, h.run)?;
        let root = Root::new(&grant.policy.root)?;
        Ok(Self {
            grant,
            root,
            index: None,
            patches: PatchBook::default(),
            server: lsp::Client::default(),
        })
    }

    fn info(&self) -> Value {
        let p = &self.grant.policy;
        json!({"protocol":VERSION,"version":env!("CARGO_PKG_VERSION"),"os":std::env::consts::OS,
            "arch":std::env::consts::ARCH,"project":self.grant.id,"access":p.access,
            "writable":p.writable,"git":p.git.is_some(),"index":p.index,"graph":p.access>=Access::View,
            "tasks":p.tasks.keys().collect::<Vec<_>>(),"languages":p.languages.keys().collect::<Vec<_>>(),
            "cache":self.index.as_ref().map(Index::status)})
    }
    fn validate(&self) -> Result<()> {
        if config::revision(&self.grant.id)? != self.grant.config_hash {
            return Err("policy_changed");
        }
        self.root.verify_root()
    }

    fn invoke(&mut self, op: &str, args: Value) -> Result<Value> {
        self.validate()?;
        let p = &self.grant.policy;
        let code = p.access == Access::Code;
        let view = p.access >= Access::View;
        let write = code && p.writable;
        let reply = match op {
            "status" => {
                parse_args::<Empty>(args)?;
                Ok(self.info())
            }
            "search" | "refresh" | "graph" if view => {
                if !code
                    && op == "search"
                    && !matches!(args["kind"].as_str(), Some("file" | "symbol"))
                {
                    return Err("access_denied");
                }
                if self.index.is_none() {
                    self.index = Some(Index::new(&self.root, &self.grant.state, p.index)?);
                }
                let index = self.index.as_mut().ok_or("index_failed")?;
                if op == "refresh" {
                    parse_args::<Empty>(args)?;
                    index.refresh(&self.root)
                } else if op == "graph" {
                    index.graph(&self.root, args)
                } else {
                    index.search(&self.root, args)
                }
            }
            "read" if code => files::read_ranges(&self.root, args),
            "preview" if write => self.patches.preview(&self.root, args),
            "describe" if write => self.patches.describe(args),
            "apply" | "rollback" if write => {
                let result =
                    self.patches
                        .commit(&self.root, &self.grant.state, args, op == "rollback");
                if let Some(idx) = &self.index {
                    idx.invalidate();
                }
                self.server.reset();
                result
            }
            "git_status" if view => {
                parse_args::<Empty>(args)?;
                vcs::status(&self.root, p)
            }
            "git_diff" if code => vcs::diff(&self.root, p, args),
            "lsp" if code && !p.languages.is_empty() => self.server.query(&self.root, p, args),
            "task_start" | "task_list" | "task_status" | "task_cancel" if !p.tasks.is_empty() => {
                process::task(&self.grant, op, args)
            }
            _ => Err("access_denied"),
        }?;
        self.validate()?;
        Ok(reply)
    }
}

fn respond(session: &mut Option<Session>, line: &[u8]) -> Value {
    let Ok(req) = serde_json::from_slice::<Request>(line) else {
        return json!({"id":null,"error":"invalid_frame"});
    };
    let result = match (req.op.as_str(), session.as_mut()) {
        ("hello", None) => Session::open(req.args).map(|s| {
            let info = s.info();
            *session = Some(s);
            info
        }),
        (_, None) => Err("hello_required"),
        ("hello", Some(_)) => Err("already_bound"),
        (_, Some(s)) => s.invoke(&req.op, req.args),
    };
    match result {
        Ok(v) => json!({"id":req.id,"result":v}),
        Err(code) => json!({"id":req.id,"error":code}),
    }
}

pub fn bounded_line<R: BufRead>(input: &mut R, limit: usize) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let buf = match input.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("read_failed"),
        };
        if buf.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Err("missing_newline")
            };
        }
        let end = buf.iter().position(|b| *b == b'\n');
        let len = end.unwrap_or(buf.len());
        if len + line.len() > limit {
            return Err("frame_too_large");
        }
        line.extend_from_slice(&buf[..len]);
        input.consume(len + usize::from(end.is_some()));
        if end.is_some() {
            return Ok(Some(line));
        }
    }
}
fn serve() -> Result<()> {
    let mut session = None;
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    while let Some(line) = bounded_line(&mut input, MAX_REQUEST)? {
        let reply = respond(&mut session, &line);
        let mut bytes = serde_json::to_vec(&reply).map_err(|_| "encode_failed")?;
        if bytes.len() > MAX_REPLY {
            bytes = json!({"id":reply["id"],"error":"split_large_response"})
                .to_string()
                .into_bytes();
        }
        bytes.push(b'\n');
        out.write_all(&bytes)
            .and_then(|_| out.flush())
            .map_err(|_| "write_failed")?;
    }
    Ok(())
}
pub fn main_cli() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.first().map(String::as_str) {
        Some("serve") if args.len() == 1 => serve(),
        Some("register") => config::register(&args[1..]),
        Some("ssh") => crate::windows_ssh::run(&args[1..]),
        Some("update") => crate::update::run(&args[1..]),
        Some("__worker") if args.len() == 4 => process::worker(&args[1], &args[2], &args[3]),
        Some("--version") => {
            println!(
                "PagaCode {} protocol {}",
                env!("CARGO_PKG_VERSION"),
                VERSION
            );
            Ok(())
        }
        Some("--help") | None => {
            println!(
                "PagaCode\n  pagacode register ID ABSOLUTE_DIRECTORY [--view|--code] [--write] [--sqlite|--fts|--memory]\n  pagacode ssh status  # Windows only\n  pagacode ssh enable [--allow-from IP]  # local administrator approval\n  pagacode serve    # stdio JSON Lines, no network listener\n  pagacode update [--check]  # latest stable GitHub Release\n  pagacode --version"
            );
            Ok(())
        }
        _ => Err("invalid_command"),
    }
}
