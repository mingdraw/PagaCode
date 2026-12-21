use crate::protocol::Result;
use serde::{Deserialize, Serialize};
use std::{
    ops::ControlFlow,
    path::Path,
    time::{Duration, Instant},
};
use tree_sitter::{Language, Node, ParseOptions, Parser, Tree};

/// Classifies common repository files for the cache summary. The graph parser
/// intentionally supports a smaller, compiler-like set below, while these
/// additional IDs let the registration index describe mixed repositories
/// without pretending that every format has AST-level resolution.
pub fn file_language_id(path: &str) -> Option<&'static str> {
    let file = Path::new(path)
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match file.as_str() {
        "dockerfile" | "containerfile" => return Some("dockerfile"),
        "makefile" | "gnumakefile" => return Some("make"),
        "jenkinsfile" => return Some("groovy"),
        _ => {}
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "java" => Some("java"),
        "dart" => Some("dart"),
        "go" => Some("go"),
        "rs" => Some("rust"),
        "js" | "jsx" | "cjs" | "mjs" => Some("javascript"),
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("typescriptreact"),
        "py" | "pyi" => Some("python"),
        "c" | "h" => Some("c"),
        "cpp" | "hpp" | "cc" | "cxx" | "hxx" | "hh" => Some("cpp"),
        "vue" => Some("vue"),
        "cs" => Some("csharp"),
        "kt" | "kts" => Some("kotlin"),
        "swift" => Some("swift"),
        "rb" | "rake" => Some("ruby"),
        "sh" | "bash" => Some("bash"),
        "php" | "phtml" => Some("php"),
        "lua" => Some("lua"),
        "scala" | "sc" => Some("scala"),
        "html" | "htm" => Some("html"),
        "css" | "scss" | "sass" | "less" => Some("css"),
        "json" | "jsonc" => Some("json"),
        "yaml" | "yml" => Some("yaml"),
        "toml" => Some("toml"),
        "xml" | "xsd" | "xsl" | "xslt" => Some("xml"),
        "sql" => Some("sql"),
        "md" | "mdx" => Some("markdown"),
        "rst" => Some("restructuredtext"),
        "tf" | "tfvars" | "hcl" => Some("terraform"),
        "proto" => Some("protobuf"),
        "ps1" | "psm1" | "psd1" => Some("powershell"),
        "pl" | "pm" | "pod" => Some("perl"),
        "r" => Some("r"),
        "zig" => Some("zig"),
        "m" => Some("objectivec"),
        "mm" => Some("objectivecpp"),
        "groovy" | "gvy" => Some("groovy"),
        "ex" | "exs" => Some("elixir"),
        "erl" | "hrl" => Some("erlang"),
        "hs" | "lhs" => Some("haskell"),
        "jl" => Some("julia"),
        "fs" | "fsx" => Some("fsharp"),
        "sol" => Some("solidity"),
        "v" | "vh" | "sv" | "svh" => Some("verilog"),
        "ini" | "cfg" | "conf" => Some("ini"),
        _ => None,
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub end_line: usize,
}

pub fn language_id(path: &str) -> Result<&'static str> {
    let ext = Path::new(path)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "java" => Ok("java"),
        "dart" => Ok("dart"),
        "go" => Ok("go"),
        "rs" => Ok("rust"),
        "js" | "jsx" | "cjs" | "mjs" => Ok("javascript"),
        "ts" | "mts" | "cts" => Ok("typescript"),
        "tsx" => Ok("typescriptreact"),
        "py" | "pyi" => Ok("python"),
        "c" | "h" => Ok("c"),
        "cpp" | "hpp" | "cc" | "cxx" | "hxx" | "hh" => Ok("cpp"),
        "vue" => Ok("vue"),
        "cs" => Ok("csharp"),
        "kt" | "kts" => Ok("kotlin"),
        "swift" => Ok("swift"),
        "rb" | "rake" => Ok("ruby"),
        "sh" | "bash" => Ok("bash"),
        "php" | "phtml" => Ok("php"),
        "lua" => Ok("lua"),
        "scala" | "sc" => Ok("scala"),
        _ => Err("unsupported_language"),
    }
}

fn language(path: &str) -> Result<Language> {
    Ok(match language_id(path)? {
        "java" => tree_sitter_java::LANGUAGE,
        "dart" => tree_sitter_dart::LANGUAGE,
        "rust" => tree_sitter_rust::LANGUAGE,
        "go" => tree_sitter_go::LANGUAGE,
        "javascript" => tree_sitter_javascript::LANGUAGE,
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        "typescriptreact" => tree_sitter_typescript::LANGUAGE_TSX,
        "python" => tree_sitter_python::LANGUAGE,
        "c" => tree_sitter_c::LANGUAGE,
        "cpp" => tree_sitter_cpp::LANGUAGE,
        "vue" => tree_sitter_html::LANGUAGE,
        "csharp" => tree_sitter_c_sharp::LANGUAGE,
        "kotlin" => tree_sitter_kotlin_ng::LANGUAGE,
        "swift" => tree_sitter_swift::LANGUAGE,
        "ruby" => tree_sitter_ruby::LANGUAGE,
        "bash" => tree_sitter_bash::LANGUAGE,
        "php" => tree_sitter_php::LANGUAGE_PHP,
        "lua" => tree_sitter_lua::LANGUAGE,
        "scala" => tree_sitter_scala::LANGUAGE,
        _ => return Err("unsupported_language"),
    }
    .into())
}

fn name_node(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "function_definition" if node.child_by_field_name("declarator").is_some() => {
            let mut id = node.child_by_field_name("declarator")?;
            while let Some(inner) = id.child_by_field_name("declarator") {
                id = inner;
            }
            return Some(id.child_by_field_name("name").unwrap_or(id));
        }
        "function_item"
        | "method"
        | "singleton_method"
        | "class"
        | "module"
        | "module_definition"
        | "object_definition"
        | "trait_definition"
        | "protocol_declaration"
        | "local_function_statement"
        | "struct_declaration"
        | "object_declaration"
        | "property_declaration"
        | "class_specifier"
        | "struct_specifier"
        | "enum_specifier"
        | "struct_item"
        | "enum_item"
        | "trait_item"
        | "type_item"
        | "mod_item"
        | "const_item"
        | "function_definition"
        | "class_definition"
        | "function_declaration"
        | "class_declaration"
        | "record_declaration"
        | "interface_declaration"
        | "method_declaration"
        | "method_definition"
        | "enum_declaration"
        | "constructor_declaration"
        | "type_alias_declaration"
        | "type_spec"
        | "function_signature"
        | "getter_signature"
        | "setter_signature"
        | "mixin_declaration"
        | "abstract_class_declaration"
        | "extension_declaration"
        | "interface_definition" => {}
        "variable_declarator"
            if node
                .child_by_field_name("value")
                .is_some_and(|v| matches!(v.kind(), "function_expression" | "arrow_function")) => {}
        _ => return None,
    }
    node.child_by_field_name("name").or_else(|| {
        let mut cursor = node.walk();
        node.named_children(&mut cursor).find(|child| {
            matches!(
                child.kind(),
                "identifier"
                    | "type_identifier"
                    | "simple_identifier"
                    | "name"
                    | "word"
                    | "constant"
            )
        })
    })
}

fn tree(path: &str, text: &str, deadline: Instant) -> Result<Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&language(path)?)
        .map_err(|_| "unsupported_language")?;
    let mut stop = |_: &tree_sitter::ParseState| {
        if Instant::now() >= deadline {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    parser
        .parse_with_options(
            &mut |offset, _| text.as_bytes().get(offset..).unwrap_or_default(),
            None,
            Some(ParseOptions::new().progress_callback(&mut stop)),
        )
        .ok_or("parse_failed")
}

// Parse just the top-level SFC script blocks. Retain original line numbers
// so a symbol read returns the same range as a read of the .vue file.
fn vue(tree: &Tree, text: &str, deadline: Instant, out: &mut SourceMap) -> Result<()> {
    let mut cursor = tree.walk();
    for node in tree
        .root_node()
        .named_children(&mut cursor)
        .filter(|n| n.kind() == "script_element")
        .take(8)
    {
        let mut children = node.walk();
        let mut path = "block.js";
        for child in node.named_children(&mut children) {
            if child.kind() == "start_tag" {
                let mut attributes = child.walk();
                for attr in child
                    .named_children(&mut attributes)
                    .filter(|n| n.kind() == "attribute")
                {
                    if let (Some(key), Some(val)) = (attr.named_child(0), attr.named_child(1))
                        && text.get(key.byte_range()) == Some("lang")
                    {
                        path = match text
                            .get(val.byte_range())
                            .unwrap_or("")
                            .trim_matches(['\'', '"'])
                        {
                            "ts" | "typescript" => "block.ts",
                            "tsx" => "block.tsx",
                            "js" | "jsx" | "javascript" => "block.js",
                            _ => "unsupported",
                        };
                    }
                }
            } else if child.kind() == "raw_text"
                && path != "unsupported"
                && let Some(raw) = text.get(child.byte_range())
            {
                parse_source(path, raw, deadline, child.start_position().row, out)?;
            }
        }
    }
    Ok(())
}

pub fn parse(path: &str, text: &str) -> Result<Vec<Symbol>> {
    let mut out = SourceMap::default();
    parse_source(
        path,
        text,
        Instant::now() + Duration::from_millis(500),
        0,
        &mut out,
    )?;
    Ok(out.symbols)
}

#[derive(Default, Debug)]
pub struct SourceMap {
    pub symbols: Vec<Symbol>,
    pub refs: Vec<Reference>,
    pub parents: Vec<usize>,
    pub truncated: bool,
    collect_refs: bool,
}

#[derive(Debug)]
pub struct Reference {
    pub source: usize,
    pub target: String,
    pub kind: &'static str,
    pub line: usize,
    pub qualifier: Option<String>,
}

pub fn analyze(path: &str, text: &str) -> Result<SourceMap> {
    let mut out = SourceMap {
        collect_refs: true,
        ..SourceMap::default()
    };
    parse_source(
        path,
        text,
        Instant::now() + Duration::from_millis(500),
        0,
        &mut out,
    )?;
    Ok(out)
}

fn parse_source(
    path: &str,
    text: &str,
    deadline: Instant,
    base: usize,
    out: &mut SourceMap,
) -> Result<()> {
    let tree = tree(path, text, deadline)?;
    let lang = language_id(path)?;
    if lang == "vue" {
        return vue(&tree, text, deadline, out);
    }
    let mut cursor = tree.walk();
    let mut scopes: Vec<(usize, usize, usize)> = Vec::new();
    let mut visited = 0;
    loop {
        let node = cursor.node();
        visited += 1;
        if visited % 1024 == 0 && Instant::now() >= deadline {
            return Err("parse_failed");
        }
        while scopes.last().is_some_and(|s| node.start_byte() >= s.0) {
            scopes.pop();
        }
        let source = scopes.last().map_or(0, |s| s.1);
        if let Some(id) = name_node(node)
            && let Some(name) = text.get(id.byte_range())
            && !name.trim().is_empty()
            && name.len() <= 256
            && !name.chars().any(char::is_control)
            && !crate::files::unsafe_label(name)
        {
            let mut last = node;
            if matches!(
                node.kind(),
                "function_signature" | "getter_signature" | "setter_signature"
            ) && let Some(body) = node
                .next_named_sibling()
                .or_else(|| node.parent().and_then(|p| p.next_named_sibling()))
                && body.kind() == "function_body"
            {
                last = body;
            }
            out.symbols.push(Symbol {
                name: name.into(),
                kind: node.kind().into(),
                line: base + node.start_position().row + 1,
                end_line: base + last.end_position().row + 1,
            });
            if out.symbols.len() > 5000 {
                return Err("symbol_limit");
            }
            out.parents.push(source);
            scopes.push((last.end_byte(), out.symbols.len(), id.id()));
        } else if out.collect_refs
            && node.is_named()
            && scopes.last().is_none_or(|s| s.2 != node.id())
        {
            if out.refs.len() < 12000 {
                if let Some(link) = reference(lang, node, text, base, source) {
                    out.refs.push(link);
                }
            } else {
                out.truncated = true;
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Ok(());
            }
        }
    }
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '!' | '?' | '-'))
}

// Keep identifiers and source positions only. In particular, never index an
// argument list, a string literal, or a comment as a reference.
fn reference(
    lang: &str,
    node: Node<'_>,
    text: &str,
    base: usize,
    source: usize,
) -> Option<Reference> {
    let field = |key| node.child_by_field_name(key);
    let mut qualifier = None;
    let (kind, name) = match node.kind() {
        "method_invocation"
        | "invocation_expression"
        | "call_expression"
        | "call"
        | "object_creation_expression"
        | "new_expression"
        | "method_call"
        | "function_call"
        | "command"
        | "function_call_expression"
        | "member_call_expression"
        | "scoped_call_expression"
        | "macro_invocation" => {
            let callee = field("name")
                .or_else(|| field("function"))
                .or_else(|| field("method"))
                .or_else(|| field("constructor"))
                .or_else(|| field("type"))
                .or_else(|| field("macro"))
                .or_else(|| node.named_child(0))?;
            let raw = text.get(callee.byte_range())?.trim_end_matches('!');
            let (prefix, name) = match raw.rsplit_once(['.', ':', '>', '\\']) {
                Some((head, tail)) => {
                    (Some((head.trim(), raw.as_bytes()[head.len()])), tail.trim())
                }
                None => (None, raw.trim()),
            };
            let receiver = field("object")
                .and_then(|n| text.get(n.byte_range()))
                .map(str::trim)
                .or_else(|| {
                    let (head, sep) = prefix?;
                    if sep == b'>' && head.ends_with('-') {
                        return None;
                    }
                    let head = if sep == b'.' {
                        head.strip_suffix('?').unwrap_or(head).trim()
                    } else {
                        head
                    };
                    head.rsplit(['.', ':', '>', '\\']).next().map(str::trim)
                });
            if let Some(ty) = receiver.filter(|s| {
                !s.is_empty()
                    && s.len() <= 256
                    && s.starts_with(char::is_uppercase)
                    && s.chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
            }) {
                qualifier = Some(ty.to_owned());
            }
            ("calls", name)
        }
        "selector" if lang == "dart" && node.named_child(0)?.kind() == "argument_part" => {
            let before = node.prev_named_sibling()?;
            let raw = text.get(before.byte_range())?;
            ("calls", raw.rsplit('.').next()?)
        }
        "import_statement"
        | "import_declaration"
        | "import_from_statement"
        | "use_declaration"
        | "preproc_include"
        | "import_or_export"
        | "import_spec"
        | "import_header"
        | "using_directive"
        | "import"
            if lang != "go" || node.kind() == "import_spec" =>
        {
            let module = field("source")
                .or_else(|| field("module_name"))
                .or_else(|| field("path"))
                .or_else(|| field("argument"))
                .or_else(|| node.named_child(0))?;
            let s = text.get(module.byte_range())?;
            let raw = if lang == "dart" {
                s.split(['\'', '"']).nth(1)?
            } else {
                s
            };
            let tail = raw
                .trim_matches(['\'', '"', '<', '>', ';', ' '])
                .rsplit(['/', ':', '\\'])
                .next()?;
            let name = if language_id(tail).is_ok() {
                tail.rsplit_once('.')?.0
            } else {
                tail.rsplit('.').next()?
            };
            ("imports", name)
        }
        "type_identifier" | "simple_type_identifier" | "user_type" | "type_name" | "identifier"
            if !matches!(node.kind(), "identifier")
                || node.parent().is_some_and(|p| {
                    matches!(
                        p.kind(),
                        "extends_clause"
                            | "implements_clause"
                            | "base_list"
                            | "superclass"
                            | "super_interfaces"
                    ) || (p.kind() == "argument_list"
                        && lang == "python"
                        && p.parent().is_some_and(|x| x.kind() == "class_definition"))
                }) =>
        {
            let inherited = std::iter::successors(node.parent(), |n| n.parent())
                .take(4)
                .any(|p| {
                    matches!(
                        p.kind(),
                        "superclass"
                            | "super_interfaces"
                            | "extends_clause"
                            | "implements_clause"
                            | "base_class_clause"
                            | "base_list"
                            | "delegation_specifiers"
                            | "class_heritage"
                            | "extends_interfaces"
                            | "inheritance_specifier"
                    ) || (lang == "python"
                        && p.kind() == "argument_list"
                        && p.parent().is_some_and(|n| n.kind() == "class_definition"))
                });
            (
                if inherited { "inherits" } else { "uses" },
                text.get(node.byte_range())?,
            )
        }
        _ => return None,
    };
    if !identifier(name) {
        return None;
    }
    Some(Reference {
        source,
        target: name.to_owned(),
        kind,
        line: base + node.start_position().row + 1,
        qualifier,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captures_calls_in_supported_languages() {
        for (path, text) in [
            ("a.rs", "fn run() { pay(); }"),
            ("a.go", "package demo\nfunc run() { pay() }"),
            ("a.java", "class Account { void run(){ pay(); } }"),
            ("a.dart", "void run(){ pay(); }"),
            ("a.js", "function run(){ pay(); }"),
            ("a.ts", "function run():void { pay(); }"),
            ("a.tsx", "function run(){ return pay(); }"),
            (
                "a.vue",
                "<script setup lang='ts'>\nconst run = () => pay();\n</script>",
            ),
            ("a.py", "def run():\n  pay()\n"),
            ("a.c", "void run(void){ pay(); }"),
            ("a.cpp", "void run(){ pay(); }"),
            ("a.cs", "class Ledger { void run(){ pay(); } }"),
            ("a.kt", "fun run() { pay() }"),
            ("a.swift", "func run() { pay() }"),
            ("a.rb", "def run\n  pay()\nend\n"),
            ("a.sh", "run() { pay; }\n"),
            ("a.php", "<?php function run() { pay(); }"),
            ("a.lua", "function run() pay() end"),
            ("a.scala", "object Ledger { def run(): Unit = { pay() } }"),
        ] {
            let parsed = analyze(path, text).unwrap();
            assert!(
                parsed.refs.iter().any(|r| r.kind == "calls"
                    && r.target == "pay"
                    && r.source > 0
                    && parsed.symbols[r.source - 1].name == "run"),
                "{path}: {parsed:?} {}",
                tree(path, text, Instant::now() + Duration::from_secs(1))
                    .unwrap()
                    .root_node()
                    .to_sexp()
            );
        }
    }
    #[test]
    fn parses_languages_and_body_ranges() {
        for (file, body) in [
            (
                "Ledger.java",
                "class Ledger {\n int balance(){\n return 1;\n }\n}",
            ),
            (
                "ledger.dart",
                "class Ledger {\n int balance(){\n return 1;\n }\n}",
            ),
            (
                "ledger.go",
                "package ledger\nfunc balance() int {\n return 1\n}",
            ),
            ("ledger.py", "def balance():\n  v = 1\n  return v\n"),
            ("ledger.js", "const balance = () => {\n return 1;\n};"),
            ("ledger.ts", "function balance():number {\n return 1;\n}"),
            ("ledger.tsx", "function balance(){\n return <div />;\n}"),
            ("ledger.rs", "fn balance()->i32{\n 1\n}"),
            ("ledger.c", "int balance(void){\n return 1;\n}"),
            ("ledger.cpp", "int Ledger::balance(){\n return 1;\n}"),
            (
                "Ledger.vue",
                "<template><div /></template>\n<script setup lang='ts'>\nconst balance = (): number => {\n return 1;\n}\n</script>",
            ),
        ] {
            let result = parse(file, body).unwrap();
            assert!(
                result
                    .iter()
                    .any(|s| s.name == "balance" && s.end_line > s.line),
                "{file}: {result:?}"
            );
        }
    }

    #[test]
    fn vue_script_ranges_exclude_template_and_comments() {
        let src = "<!-- <script>const bad = () => {};</script> -->\n<template><div /></template>\n<script lang=\"ts\">\nfunction read(): number {\nreturn 4;\n}\n</script>\n<script setup>\nconst add = () => 1;\n</script>";
        let symbols = parse("Widget.vue", src).unwrap();
        assert_eq!(
            symbols
                .iter()
                .map(|s| (s.name.as_str(), s.line, s.end_line))
                .collect::<Vec<_>>(),
            [("read", 4, 6), ("add", 9, 9)]
        );
    }

    #[test]
    fn uppercase_extensions_are_parsed() {
        assert_eq!(language_id("Main.JAVA").unwrap(), "java");
        assert_eq!(language_id("App.CPP").unwrap(), "cpp");
        let parsed = analyze("Main.JAVA", "class Main { void run() {} }").unwrap();
        assert!(parsed.symbols.iter().any(|s| s.name == "Main"));
        assert!(parsed.symbols.iter().any(|s| s.name == "run"));
    }

    #[test]
    fn arrow_and_optional_chaining_calls_keep_valid_qualifiers() {
        let cpp = analyze("a.cpp", "void run(Ledger* Ledger) { Ledger->pay(); }").unwrap();
        let cpp_call = cpp
            .refs
            .iter()
            .find(|r| r.kind == "calls" && r.target == "pay")
            .unwrap();
        assert_eq!(cpp_call.qualifier, None);

        let ts = analyze("a.ts", "function run() { Tax?.fee(); }").unwrap();
        let ts_call = ts
            .refs
            .iter()
            .find(|r| r.kind == "calls" && r.target == "fee")
            .unwrap();
        assert_eq!(ts_call.qualifier.as_deref(), Some("Tax"));
    }

    #[test]
    fn filters_unsafe_or_blank_error_recovered_symbol_names() {
        let parsed = analyze("a.cpp", "void (token=1) {}").unwrap();
        assert!(parsed.symbols.is_empty(), "{parsed:?}");
    }
}
