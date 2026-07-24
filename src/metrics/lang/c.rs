//! Wave-1 metrics extraction for c. Tier-1 facts (WP3) and the cohesion
//! containers WP1 consumes are filled here against the raw CST — never against
//! normalized trees, whose `abstract_idents`/`abstract_literals` passes
//! (`src/normalize.rs:253-254`) replace the identifiers metrics needs.
//!
//! C has no receiver: the container is the translation unit itself
//! (`ContainerKind::FileModule`, spec §6.3), and its "fields" are file-scope
//! `static` declarations. Every function in the file is a vertex — C has no
//! static-method/receiver-less distinction to exclude, so a function that
//! touches no file-static is a genuine isolated component (the file bundles
//! unrelated procedures, exactly the signal this metric exists to surface).
//! Use-detection is shadow-aware but function-wide, not scope-precise: a
//! parameter or local declaration with the same name as a static suppresses
//! EVERY occurrence of that name in the function, not just the ones after the
//! shadowing declaration — a known, documented unsoundness class (like
//! Kotlin's bare-identifier table), traded for staying buildless and
//! resolution-free.

use crate::metrics::facts::{
    CInclude, ContainerFact, ContainerKind, FileFacts, ImportDetail, ImportFact, MethodFact,
};
use std::collections::HashSet;
use std::path::Path;
use tree_sitter::Node;

/// Every CST node kind `c.rs` matches on, by string. Licenses this table
/// against the linked grammar's reflection surface — see
/// `c_imports.test.rs`'s `referenced_constructs_exist_in_the_linked_grammar`.
/// Registered-now/consumed-later (the `frontend::grammar_schema` pattern): the
/// only reader is that `#[cfg(test)]` gate, so this is dead in the plain
/// library build.
#[allow(dead_code)]
pub(crate) const REFERENCED_KINDS: &[&str] = &[
    "function_definition",
    "declaration",
    "storage_class_specifier",
    "identifier",
    "init_declarator",
    "pointer_declarator",
    "array_declarator",
    "function_declarator",
    "parenthesized_declarator",
    "parameter_declaration",
    "call_expression",
    "preproc_include",
    "string_literal",
    "system_lib_string",
];

/// Every field name `c.rs` reads via `child_by_field_name`. Same gate.
#[allow(dead_code)]
pub(crate) const REFERENCED_FIELDS: &[&str] = &[
    "declarator",
    "body",
    "parameters",
    "function",
    "arguments",
    "path",
];

pub fn extract(path: &Path, src: &str) -> FileFacts {
    let mut parser = tree_sitter::Parser::new();
    let facts = FileFacts {
        file: path.to_path_buf(),
        ..FileFacts::default()
    };
    if parser
        .set_language(&crate::lang::Lang::C.ts_language())
        .is_err()
    {
        return facts;
    }
    let Some(tree) = parser.parse(src, None) else {
        return facts;
    };

    let mut static_names: Vec<String> = Vec::new();
    let mut func_nodes: Vec<Node> = Vec::new();
    collect_top_level(tree.root_node(), src, &mut static_names, &mut func_nodes);

    let statics: HashSet<String> = static_names.iter().cloned().collect();
    let func_names: HashSet<String> = func_nodes
        .iter()
        .filter_map(|&n| function_name(n, src))
        .collect();

    let span = if func_nodes.is_empty() {
        (1, src.lines().count().max(1) as u32)
    } else {
        func_nodes
            .iter()
            .map(|n| {
                (
                    n.start_position().row as u32 + 1,
                    n.end_position().row as u32 + 1,
                )
            })
            .fold((u32::MAX, 0u32), |(lo, hi), (s, e)| (lo.min(s), hi.max(e)))
    };

    let methods = func_nodes
        .into_iter()
        .filter_map(|node| {
            let name = function_name(node, src)?;
            let mspan = (
                node.start_position().row as u32 + 1,
                node.end_position().row as u32 + 1,
            );
            let shadow = shadow_set(node, src);
            let mut field_uses = Vec::new();
            let mut sibling_calls = Vec::new();
            if let Some(body) = node.child_by_field_name("body") {
                walk_body(
                    body,
                    src,
                    &statics,
                    &func_names,
                    &shadow,
                    &mut field_uses,
                    &mut sibling_calls,
                );
            }
            Some(MethodFact {
                name,
                span: mspan,
                field_uses,
                sibling_calls,
            })
        })
        .collect();

    let container = ContainerFact {
        name: path.to_string_lossy().into_owned(),
        kind: ContainerKind::FileModule,
        span,
        methods,
        declared_fields: static_names,
    };

    let mut imports = Vec::new();
    collect_includes(tree.root_node(), src, &mut imports);

    FileFacts {
        containers: vec![container],
        imports,
        ..facts
    }
}

/// Walk the whole tree collecting `#include` sites (spec §7.3). Includes
/// nested under a preprocessor conditional are captured AS-IS, on every
/// branch — buildless means `#if`/`#ifdef` is never evaluated (D44), so a
/// generic, unconditional recursion is correct here (no special-casing like
/// `collect_top_level`'s function-body skip is needed: an `#include` never
/// hides usefully inside a function body the way a `static` local does).
fn collect_includes(node: Node, src: &str, out: &mut Vec<ImportFact>) {
    if node.kind() == "preproc_include"
        && let Some(path_node) = node.child_by_field_name("path")
    {
        let raw = text(path_node, src);
        let form = match path_node.kind() {
            "string_literal" => CInclude::Quoted(strip_delimiters(raw)),
            "system_lib_string" => CInclude::System(strip_delimiters(raw)),
            // `identifier` (a bare macro name) or `call_expression` (a
            // function-like-macro-built path) — never expanded (D44).
            _ => CInclude::Computed,
        };
        out.push(ImportFact {
            span: preproc_line_span(node),
            detail: ImportDetail::C { form },
        });
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_includes(child, src, out);
    }
}

/// A `preproc_include`'s span, trimmed of the trailing-newline row the
/// grammar folds into the directive node itself: unlike ordinary statement
/// nodes (`;`-terminated), a preprocessor directive's terminator IS the
/// newline, so `end_position()` normally lands at column 0 of the FOLLOWING
/// line — without this trim, a single-line `#include` would misreport as
/// spanning two lines. The one case with no newline to consume is a file
/// that ends immediately after the include with no trailing `\n`: there
/// `end_position()` lands mid-line (nonzero column) on the SAME row as
/// `start`, and no trim is needed or applied.
fn preproc_line_span(node: Node) -> (u32, u32) {
    let start = node.start_position().row as u32 + 1;
    let end_pos = node.end_position();
    let end = if end_pos.column == 0 {
        end_pos.row as u32
    } else {
        end_pos.row as u32 + 1
    };
    (start, end)
}

/// Strip the one-char delimiter on each side: `"x.h"` -> `x.h`,
/// `<x.h>` -> `x.h`.
fn strip_delimiters(s: &str) -> String {
    let s = s.strip_prefix(['"', '<']).unwrap_or(s);
    let s = s.strip_suffix(['"', '>']).unwrap_or(s);
    s.to_string()
}

/// Collect file-scope `static` declarations and function definitions.
/// Deliberately does NOT descend into a `function_definition`'s body: a
/// `static` local inside a function is a different C feature (function-local
/// static storage), not a file-scope field, and must never be picked up here.
/// Still descends into everything else (including `preproc_if` branches, in
/// keeping with the project's "capture all branches, never evaluate `#if`"
/// buildless rule — D44).
fn collect_top_level<'a>(
    node: Node<'a>,
    src: &str,
    statics: &mut Vec<String>,
    funcs: &mut Vec<Node<'a>>,
) {
    match node.kind() {
        "function_definition" => {
            funcs.push(node);
            return;
        }
        "declaration" if has_static_storage_class(node) => {
            let mut cursor = node.walk();
            for d in node.children_by_field_name("declarator", &mut cursor) {
                if let Some(name) = declarator_name(d, src) {
                    statics.push(name);
                }
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_top_level(child, src, statics, funcs);
    }
}

fn has_static_storage_class(declaration: Node) -> bool {
    let mut cursor = declaration.walk();
    declaration
        .children(&mut cursor)
        .filter(|c| c.kind() == "storage_class_specifier")
        .any(|c| c.child(0).is_some_and(|k| k.kind() == "static"))
}

/// Unwrap a declarator chain (`init_declarator` / `pointer_declarator` /
/// `array_declarator` / `function_declarator`, any nesting) down to the bare
/// identifier — the shared C-specific "declarator" concept spec §6.3 names.
fn declarator_name(node: Node, src: &str) -> Option<String> {
    match node.kind() {
        "identifier" => Some(text(node, src).to_string()),
        "init_declarator"
        | "pointer_declarator"
        | "array_declarator"
        | "function_declarator"
        | "parenthesized_declarator" => {
            declarator_name(node.child_by_field_name("declarator")?, src)
        }
        _ => None,
    }
}

fn function_name(function_definition: Node, src: &str) -> Option<String> {
    declarator_name(function_definition.child_by_field_name("declarator")?, src)
}

/// The union of parameter names and every local declaration's names,
/// gathered anywhere inside the function (not position-sensitive — see the
/// module doc comment on the accepted unsoundness).
fn shadow_set(function_definition: Node, src: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Some(declarator) = function_definition.child_by_field_name("declarator") {
        collect_parameter_names(declarator, src, &mut out);
    }
    if let Some(body) = function_definition.child_by_field_name("body") {
        collect_local_declaration_names(body, src, &mut out);
    }
    out
}

fn collect_parameter_names(declarator: Node, src: &str, out: &mut HashSet<String>) {
    if declarator.kind() == "function_declarator" {
        if let Some(params) = declarator.child_by_field_name("parameters") {
            let mut cursor = params.walk();
            for p in params.children(&mut cursor) {
                if p.kind() != "parameter_declaration" {
                    continue;
                }
                if let Some(d) = p.child_by_field_name("declarator")
                    && let Some(name) = declarator_name(d, src)
                {
                    out.insert(name);
                }
            }
        }
        return;
    }
    if let Some(inner) = declarator.child_by_field_name("declarator") {
        collect_parameter_names(inner, src, out);
    }
}

fn collect_local_declaration_names(node: Node, src: &str, out: &mut HashSet<String>) {
    if node.kind() == "declaration" {
        let mut cursor = node.walk();
        for d in node.children_by_field_name("declarator", &mut cursor) {
            if let Some(name) = declarator_name(d, src) {
                out.insert(name);
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_local_declaration_names(child, src, out);
    }
}

/// A bare `call_expression` whose callee is a plain identifier naming another
/// in-file function is a sibling call (spec §6.3's C-specific mechanics for
/// §6.2's uniform rule); a bare identifier matching a file-static instead is
/// a field use (covers a static function-pointer variable being called
/// indirectly through something OTHER than a bare name, and any other plain
/// reference to a static). Shadowed names are never counted either way.
fn walk_body(
    node: Node,
    src: &str,
    statics: &HashSet<String>,
    func_names: &HashSet<String>,
    shadow: &HashSet<String>,
    field_uses: &mut Vec<String>,
    sibling_calls: &mut Vec<String>,
) {
    if node.kind() == "call_expression" {
        if let Some(func) = node.child_by_field_name("function") {
            if func.kind() == "identifier" {
                let name = text(func, src).to_string();
                if !shadow.contains(&name) {
                    if func_names.contains(&name) {
                        sibling_calls.push(name);
                    } else if statics.contains(&name) {
                        field_uses.push(name);
                    }
                }
            } else {
                walk_body(
                    func,
                    src,
                    statics,
                    func_names,
                    shadow,
                    field_uses,
                    sibling_calls,
                );
            }
        }
        if let Some(args) = node.child_by_field_name("arguments") {
            walk_body(
                args,
                src,
                statics,
                func_names,
                shadow,
                field_uses,
                sibling_calls,
            );
        }
        return;
    }
    if node.kind() == "identifier" {
        let name = text(node, src).to_string();
        if !shadow.contains(&name) && statics.contains(&name) {
            field_uses.push(name);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_body(
            child,
            src,
            statics,
            func_names,
            shadow,
            field_uses,
            sibling_calls,
        );
    }
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    node.utf8_text(src.as_bytes()).unwrap_or_default()
}

#[cfg(test)]
#[path = "c.test.rs"]
mod c_tests;

#[cfg(test)]
#[path = "c_imports.test.rs"]
mod c_imports_tests;
