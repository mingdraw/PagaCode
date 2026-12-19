use crate::protocol::Result;
use serde::{Deserialize, Serialize};
use std::{
    ops::ControlFlow,
    path::Path,
    time::{Duration, Instant},
};
use tree_sitter::{Language, Node, ParseOptions, Parser, Tree};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub end_line: usize,
}

pub fn language_id(path: &str) -> Result<&'static str> {
    match Path::new(path)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
    {
        "java" => Ok("java"),
        "dart" => Ok("dart"),
        "go" => Ok("go"),
        "rs" => Ok("rust"),
        "js" | "jsx" | "cjs" | "mjs" => Ok("javascript"),
        "ts" | "mts" | "cts" => Ok("typescript"),
        "tsx" => Ok("typescriptreact"),
        "py" | "pyi" => Ok("python"),
        "c" | "h" => Ok("c"),
        "cpp" | "hpp" | "cc" | "cxx" => Ok("cpp"),
        "vue" => Ok("vue"),
        "cs" => Ok("csharp"),
        "kt" => Ok("kotlin"),
        "swift" => Ok("swift"),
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
        node.named_children(&mut cursor)
            .find(|child| matches!(child.kind(), "identifier" | "type_identifier"))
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
fn vue(tree: &Tree, text: &str, deadline: Instant) -> Result<Vec<Symbol>> {
    let mut result = Vec::new();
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
                        path = match text[val.byte_range()].trim_matches(['\'', '"']) {
                            "ts" | "typescript" => "block.ts",
                            "tsx" => "block.tsx",
                            "js" | "jsx" | "javascript" => "block.js",
                            _ => "unsupported",
                        };
                    }
                }
            } else if child.kind() == "raw_text" && path != "unsupported" {
                let rows = parse_source(path, &text[child.byte_range()], deadline)?;
                for mut row in rows {
                    row.line += child.start_position().row;
                    row.end_line += child.start_position().row;
                    result.push(row);
                    if result.len() > 5000 {
                        return Err("symbol_limit");
                    }
                }
            }
        }
    }
    Ok(result)
}

pub fn parse(path: &str, text: &str) -> Result<Vec<Symbol>> {
    parse_source(path, text, Instant::now() + Duration::from_millis(500))
}

fn parse_source(path: &str, text: &str, deadline: Instant) -> Result<Vec<Symbol>> {
    let tree = tree(path, text, deadline)?;
    if language_id(path)? == "vue" {
        return vue(&tree, text, deadline);
    }
    let mut cursor = tree.walk();
    let mut out = Vec::new();
    loop {
        let node = cursor.node();
        if let Some(id) = name_node(node)
            && let Some(name) = text.get(id.byte_range())
            && !name.is_empty()
            && name.len() <= 256
            && !name.chars().any(char::is_control)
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
            out.push(Symbol {
                name: name.into(),
                kind: node.kind().into(),
                line: node.start_position().row + 1,
                end_line: last.end_position().row + 1,
            });
            if out.len() > 5000 {
                return Err("symbol_limit");
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Ok(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
