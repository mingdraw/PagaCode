use crate::{
    config::{Policy, Program, tool_path},
    files::{Root, sensitive},
    process::{self, Group},
    protocol::{Result, bounded_line, parse_args},
    symbols::language_id,
};
use command_group::CommandGroup;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{BufReader, Read, Write},
    process::{ChildStdout, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
use url::Url;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    path: String,
    method: String,
    line: Option<usize>,
    column: Option<usize>,
}

fn read_message(stream: &mut BufReader<ChildStdout>) -> Result<Value> {
    let mut length = None;
    for _ in 0..12 {
        let line = bounded_line(stream, 1024)?.ok_or("lsp_closed")?;
        let header = std::str::from_utf8(&line)
            .map_err(|_| "lsp_framing")?
            .trim();
        if header.is_empty() {
            let len = length.ok_or("lsp_framing")?;
            if !(2..=4 * 1024 * 1024).contains(&len) {
                return Err("lsp_framing");
            }
            let mut bytes = vec![0; len];
            stream.read_exact(&mut bytes).map_err(|_| "lsp_closed")?;
            return serde_json::from_slice(&bytes).map_err(|_| "lsp_framing");
        }
        let (key, value) = header.split_once(':').ok_or("lsp_framing")?;
        if key.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err("lsp_framing");
            }
            length = Some(value.trim().parse::<usize>().map_err(|_| "lsp_framing")?);
        }
    }
    Err("lsp_framing")
}

struct Server {
    _group: Group,
    write: SyncSender<Value>,
    read: Receiver<Result<Value>>,
    next_id: u64,
    language: String,
}
impl Server {
    fn launch(root: &Root, lang: &str, spec: &Program, until: Instant) -> Result<Self> {
        let mut cmd = process::command(&spec.program, &root.path);
        cmd.args(&spec.args).stdin(Stdio::piped());
        let mut group = Group(cmd.group_spawn().map_err(|_| "lsp_unavailable")?);
        let mut stdin = group.0.inner().stdin.take().ok_or("lsp_unavailable")?;
        let mut stdout = BufReader::new(group.0.inner().stdout.take().ok_or("lsp_unavailable")?);
        let (write, outgoing) = mpsc::sync_channel::<Value>(8);
        let (incoming, read) = mpsc::sync_channel(8);
        thread::spawn(move || {
            while let Ok(msg) = outgoing.recv() {
                let body = msg.to_string();
                if write!(&mut stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body)
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        thread::spawn(move || {
            loop {
                let msg = read_message(&mut stdout);
                let done = msg.is_err();
                if incoming.send(msg).is_err() || done {
                    break;
                }
            }
        });
        let mut s = Self {
            _group: group,
            write,
            read,
            next_id: 0,
            language: lang.into(),
        };
        let uri = Url::from_directory_path(tool_path(&root.path))
            .map_err(|_| "invalid_uri")?
            .to_string();
        let init=s.request("initialize",json!({
            "processId":std::process::id(),"rootUri":uri,
            "workspaceFolders":[{"uri":uri,"name":"project"}],
            "capabilities":{"general":{"positionEncodings":["utf-16"]},"textDocument":{"hover":{"contentFormat":["plaintext"]},"diagnostic":{}}}
        }),until)?;
        if init["capabilities"]["positionEncoding"]
            .as_str()
            .is_some_and(|v| v != "utf-16")
        {
            return Err("unsupported_position_encoding");
        }
        s.notify("initialized", json!({}))?;
        Ok(s)
    }
    fn send(&self, msg: Value) -> Result<()> {
        self.write.try_send(msg).map_err(|_| "lsp_busy")
    }
    fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}))
    }
    fn request(&mut self, method: &str, params: Value, until: Instant) -> Result<Value> {
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.next_id,"method":method,"params":params}))?;
        loop {
            if Instant::now() >= until {
                return Err("lsp_timeout");
            }
            let response = self
                .read
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .map_err(|_| "lsp_timeout")??;
            let Some(id) = response.get("id") else {
                continue;
            };
            if let Some(method) = response["method"].as_str() {
                // Never honor workspace/applyEdit, showDocument or executeCommand.
                let reply = match method {
                    "workspace/configuration" => {
                        json!({"id":id,"jsonrpc":"2.0","result":vec![Value::Null;response["params"]["items"].as_array().map_or(0,|a|a.len().min(128))]})
                    }
                    "window/workDoneProgress/create" | "client/registerCapability" => {
                        json!({"id":id,"jsonrpc":"2.0","result":null})
                    }
                    _ => {
                        json!({"id":id,"jsonrpc":"2.0","error":{"code":-32601,"message":"Unsupported"}})
                    }
                };
                self.send(reply)?;
            } else if id.as_u64() == Some(self.next_id) {
                return response.get("result").cloned().ok_or("lsp_request_failed");
            }
        }
    }
}

#[cfg(any(windows, test))]
fn windows_location_relative(root: &str, file: &str) -> Option<String> {
    fn normal(path: &str) -> String {
        let path = path.replace('\\', "/");
        if let Some(unc) = path.strip_prefix("//?/UNC/") {
            return format!("//{unc}");
        }
        path.strip_prefix("//?/").unwrap_or(&path).to_owned()
    }
    let base = normal(root);
    let base = base.trim_end_matches('/');
    let path = normal(file);
    if !path.get(..base.len())?.eq_ignore_ascii_case(base) {
        return None;
    }
    let rel = path.get(base.len()..)?.strip_prefix('/')?;
    crate::files::check_path(rel).ok()?;
    Some(rel.to_owned())
}

fn location(root: &Root, uri: &str) -> Option<String> {
    let file = Url::parse(uri).ok()?.to_file_path().ok()?;
    #[cfg(windows)]
    let rel = windows_location_relative(root.path.to_str()?, file.to_str()?)?;
    #[cfg(not(windows))]
    let rel = tool_path(&file)
        .strip_prefix(tool_path(&root.path))
        .ok()?
        .to_str()?
        .to_owned();
    root.read(&rel, "utf-8").ok()?;
    Some(rel)
}
fn point(pos: &Value) -> Option<(u64, u64)> {
    Some((
        pos["line"].as_u64()?.checked_add(1)?,
        pos["character"].as_u64()?.checked_add(1)?,
    ))
}

fn compact(root: &Root, method: &str, value: Value) -> Result<Value> {
    if method == "hover" {
        let contents = &value["contents"];
        let parts = contents
            .as_array()
            .map_or(std::slice::from_ref(contents), Vec::as_slice);
        let mut text = String::new();
        for entry in parts {
            if let Some(t) = entry.as_str().or_else(|| entry["value"].as_str()) {
                if sensitive(t) {
                    return Err("sensitive");
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(t);
            }
        }
        let end = text.floor_char_boundary(text.len().min(8192));
        return Ok(json!({"text":&text[..end],"truncated":end<text.len()}));
    }
    let entries = if method == "diagnostic" {
        &value["items"]
    } else {
        &value
    };
    let mut rows = Vec::new();
    let mut omitted = 0;
    let mut budget = 16000usize;
    let mut paths = std::collections::HashMap::new();
    for item in entries
        .as_array()
        .map_or(std::slice::from_ref(entries), Vec::as_slice)
    {
        if item.is_null() {
            continue;
        }
        if rows.len() >= 80 || budget == 0 || paths.len() >= 100 {
            omitted += 1;
            continue;
        }
        let Some((line, col)) = point(&item["range"]["start"])
            .or_else(|| point(&item["targetSelectionRange"]["start"]))
        else {
            omitted += 1;
            continue;
        };
        let mut row = json!({"line":line,"column":col});
        if method == "diagnostic" {
            if let Some(message) = item["message"].as_str()
                && !sensitive(message)
            {
                row["message"] = Value::String(message.chars().take(360).collect());
                row["severity"] = json!(item["severity"].as_u64());
            } else {
                omitted += 1;
                continue;
            }
        } else {
            let Some(uri) = item["uri"].as_str().or_else(|| item["targetUri"].as_str()) else {
                omitted += 1;
                continue;
            };
            let Some(path) = paths.entry(uri).or_insert_with(|| location(root, uri)) else {
                omitted += 1;
                continue;
            };
            row["path"] = json!(path);
        }
        budget = budget.saturating_sub(row.to_string().len());
        rows.push(row);
    }
    Ok(json!({"rows":rows,"omitted":omitted}))
}

#[derive(Default)]
pub struct Client(Option<Server>);
impl Client {
    pub fn reset(&mut self) {
        self.0 = None;
    }
    pub fn query(&mut self, root: &Root, policy: &Policy, args: Value) -> Result<Value> {
        let q: Query = parse_args(args)?;
        if !matches!(
            q.method.as_str(),
            "definition" | "references" | "hover" | "diagnostic"
        ) {
            return Err("invalid_method");
        }
        let lang = language_id(&q.path)?;
        let spec = policy.languages.get(lang).ok_or("language_disabled")?;
        let doc = root.read(&q.path, "utf-8")?;
        let uri = Url::from_file_path(tool_path(&root.path).join(&q.path))
            .map_err(|_| "invalid_uri")?
            .to_string();
        let mut params = json!({"textDocument":{"uri":uri}});
        if q.method != "diagnostic" {
            let line = q
                .line
                .and_then(|i| i.checked_sub(1))
                .ok_or("invalid_line")?;
            let col = q
                .column
                .and_then(|i| i.checked_sub(1))
                .ok_or("invalid_column")?;
            let source = doc.text.lines().nth(line).ok_or("invalid_line")?;
            if crate::files::byte_column(source, col).is_none() {
                return Err("invalid_column");
            }
            params["position"] = json!({"line":line,"character":col});
        }
        if q.method == "references" {
            params["context"] = json!({"includeDeclaration":true});
        }
        let until = Instant::now() + Duration::from_secs(spec.timeout_secs.min(25));
        // A broken or timed-out server is dropped so a late reply cannot satisfy the next call.
        let mut server = match self.0.take() {
            Some(s) if s.language == lang => s,
            _ => Server::launch(root, lang, spec, until)?,
        };
        server.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":1,"languageId":lang,"text":doc.text}}),
        )?;
        let value = server.request(&format!("textDocument/{}", q.method), params, until)?;
        server.notify("textDocument/didClose", json!({"textDocument":{"uri":uri}}))?;
        self.0 = Some(server);
        compact(root, &q.method, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_location_relative_handles_case_verbatim_unc_and_rejects_outside() {
        let root = r"\\?\C:\Work\项目";
        assert_eq!(
            windows_location_relative(root, r"c:\work\项目\src\Main.c").as_deref(),
            Some("src/Main.c")
        );
        assert_eq!(
            windows_location_relative(root, r"\\?\C:\WORK\项目\src\Main.c").as_deref(),
            Some("src/Main.c")
        );
        assert_eq!(
            windows_location_relative(r"\\?\UNC\server\share\repo", r"\\SERVER\Share\repo\a.c")
                .as_deref(),
            Some("a.c")
        );
        for bad in [
            r"C:\Work2\项目\src\Main.c",
            r"C:\Work\项目\..\secret.c",
            r"src\Main.c",
        ] {
            assert!(windows_location_relative(root, bad).is_none(), "{bad}");
        }
    }
}
