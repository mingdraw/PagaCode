use crate::files::{check_path, sensitive};
use regex::Regex;
use serde_json::{Value, json};
use std::path::Path;

#[cfg(not(windows))]
fn relative(root: &Path, raw: &str) -> Option<String> {
    let mut path = raw.trim().trim_start_matches("./").to_owned();
    let base = root.to_string_lossy().replace('\\', "/");
    if let Some(p) = path.strip_prefix(&format!("{base}/")) {
        path = p.to_owned();
    }
    if path.len() > 512 || check_path(&path).is_err() {
        return None;
    }
    Some(path)
}

#[cfg(windows)]
fn relative(root: &Path, raw: &str) -> Option<String> {
    windows_relative(&root.to_string_lossy(), raw)
}

/// Match compiler locations only for display. Never use the normalized path
/// to open a file. MSVC may change the case of a drive or omit the device prefix.
#[cfg(any(windows, test))]
fn windows_relative(root: &str, raw: &str) -> Option<String> {
    fn normal(path: &str) -> String {
        let path = path.replace('\\', "/");
        if let Some(unc) = path.strip_prefix("//?/UNC/") {
            return format!("//{unc}");
        }
        path.strip_prefix("//?/").unwrap_or(&path).to_owned()
    }
    let base = normal(root);
    let base = base.trim_end_matches('/');
    let path = normal(raw.trim());
    let path = path.trim_start_matches("./");
    let candidate = if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
        if !path.get(..base.len())?.eq_ignore_ascii_case(base) {
            return None;
        }
        path.get(base.len()..)?.strip_prefix('/')?
    } else {
        path
    };
    if candidate.len() > 512 || check_path(candidate).is_err() {
        return None;
    }
    Some(candidate.to_owned())
}

pub fn summarize(root: &Path, log: &str, mut truncated: bool, messages: bool) -> Value {
    let ansi = Regex::new(r"\x1b\[[0-9;]*[a-zA-Z]").unwrap();
    let gcc = Regex::new(
        r"(?i)^(.+?)[:(](\d+)(?:[:,](\d+))?\)?\s*:?\s*(?:fatal )?(error|warning)\b[: ]*(.*)$",
    )
    .unwrap();
    let maven = Regex::new(r"^\[(ERROR|WARNING)\]\s+(.+?):\[(\d+),(\d+)\]\s*(.*)$").unwrap();
    let rust = Regex::new(r"^(error|warning)(?:\[[^]]+\])?:\s*(.*)$").unwrap();
    let position = Regex::new(r"^\s*-->\s+(.+?):(\d+):(\d+)").unwrap();
    let rust_results = Regex::new(r"(\d+) passed;\s+(\d+) failed;\s+(\d+) ignored").unwrap();
    let junit = Regex::new(
        r"Tests run:\s*(\d+),\s*Failures:\s*(\d+),\s*Errors:\s*(\d+),\s*Skipped:\s*(\d+)",
    )
    .unwrap();
    let generic = Regex::new(r"(\d+)\s+(passed|failed|skipped|errors?)\b").unwrap();
    let mut rows = Vec::new();
    let mut errors = 0;
    let mut warnings = 0;
    let mut tests = Value::Null;
    let mut totals = [0u64; 3];
    let mut pending = None;
    let num = |s: &str| s.parse::<u32>().unwrap_or_default() as u64;
    for raw in log.lines() {
        if raw.len() > 8192 {
            truncated = true;
            continue;
        }
        let line = ansi.replace_all(raw, "");
        let l = line.trim();
        if let Some(c) = rust_results.captures(l) {
            for i in 0..3 {
                totals[i] += num(&c[i + 1]);
            }
            tests = json!({"passed":totals[0],"failed":totals[1],"skipped":totals[2]});
        } else if let Some(c) = junit.captures(l) {
            let failed = num(&c[2]) + num(&c[3]);
            let skipped = num(&c[4]);
            tests = json!({"passed":num(&c[1]).saturating_sub(failed+skipped),"failed":failed,"skipped":skipped});
        } else if (l.starts_with("Tests:") || l.starts_with('=') || l.contains(" in "))
            && generic.is_match(l)
        {
            let mut counts = [0u64; 3];
            for c in generic.captures_iter(l) {
                counts[match &c[2] {
                    "passed" => 0,
                    "skipped" => 2,
                    _ => 1,
                }] += num(&c[1]);
            }
            tests = json!({"passed":counts[0],"failed":counts[1],"skipped":counts[2]});
        }
        if let Some(c) = rust.captures(l) {
            pending = Some((c[1].to_string(), c[2].to_string()));
            continue;
        }
        let (file, line, column, severity, message) = if let Some(c) = gcc.captures(l) {
            (
                c[1].to_owned(),
                num(&c[2]),
                c.get(3).map(|v| num(v.as_str())),
                c[4].to_lowercase(),
                c[5].to_owned(),
            )
        } else if let Some(c) = maven.captures(l) {
            (
                c[2].to_owned(),
                num(&c[3]),
                Some(num(&c[4])),
                c[1].to_lowercase(),
                c[5].to_owned(),
            )
        } else if let Some(c) = position.captures(l)
            && let Some((severity, msg)) = pending.take()
        {
            (c[1].to_owned(), num(&c[2]), Some(num(&c[3])), severity, msg)
        } else {
            continue;
        };
        if severity == "warning" {
            warnings += 1;
        } else {
            errors += 1;
        }
        if rows.len() >= 24 {
            truncated = true;
            continue;
        }
        let Some(path) = relative(root, &file) else {
            continue;
        };
        let mut row = json!({"path":path,"line":line,"column":column,"severity":severity});
        if messages && !sensitive(&message) && !message.chars().any(char::is_control) {
            row["message"] = Value::String(message.chars().take(240).collect());
        }
        rows.push(row);
    }
    json!({"errors":errors,"warnings":warnings,"diagnostics":rows,"tests":tests,"truncated":truncated})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_diagnostics_keep_project_relative_locations() {
        let root = r"\\?\C:\Work Space\项目";
        for path in [
            r"c:\work space\项目\src\示例.cpp",
            r"\\?\C:\Work Space\项目\src\示例.cpp",
            r".\src\示例.cpp",
            "C:/WORK SPACE/项目/src/示例.cpp",
        ] {
            assert_eq!(
                windows_relative(root, path).as_deref(),
                Some("src/示例.cpp")
            );
        }
        for path in [
            r"C:\work space\项目2\other.cpp",
            r"D:\work space\项目\other.cpp",
            r"c:\work space\项目\..\other.cpp",
            r"c:\work space\项目\file.cpp:stream",
            r"\\other\share\file.cpp",
        ] {
            assert!(windows_relative(root, path).is_none());
        }
        assert_eq!(
            windows_relative(r"\\?\UNC\server\share\src", r"\\SERVER\share\src\App.cs").as_deref(),
            Some("App.cs")
        );
        #[cfg(windows)]
        {
            let result = summarize(
                Path::new(root),
                "c:\\WORK SPACE\\项目\\src\\示例.cpp(7,11): error C2065: undeclared identifier\r\n",
                false,
                false,
            );
            assert_eq!(
                result["diagnostics"][0],
                json!({
                    "path": "src/示例.cpp", "line": 7, "column": 11, "severity": "error"
                })
            );
        }
    }

    #[test]
    fn reports_are_bounded_and_filtered() {
        let data = "src/a.c:1:2: warning: avoid this\nerror[E0123]: token=example\n --> src/main.rs:3:5\n[ERROR] src/main.java:[4,9] missing symbol\n../outside.c:1: error: hidden\nTests run: 29, Failures: 1, Errors: 1, Skipped: 3";
        let r = summarize(Path::new("."), data, false, true);
        assert_eq!(r["diagnostics"].as_array().unwrap().len(), 3);
        assert_eq!(r["errors"], 3);
        assert_eq!(r["warnings"], 1);
        assert_eq!(r["tests"]["passed"], 24);
        assert!(!r.to_string().contains("example"));
        assert!(!r.to_string().contains("outside"));
        assert!(
            !summarize(Path::new("."), data, false, false)
                .to_string()
                .contains("symbol")
        );
    }
}
