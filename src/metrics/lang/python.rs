//! Wave-1 metrics extraction for python. Tier-1 facts (WP3) and the cohesion
//! containers WP1 consumes are filled here against the raw CST — never against
//! normalized trees, whose `abstract_idents`/`abstract_literals` passes
//! (`src/normalize.rs:253-254`) replace the identifiers metrics needs.
//!
//! Receiver (spec §6.3): the method's FIRST parameter name, by position —
//! not the literal `self`, so `cls`-style and other unconventional first
//! names are still recognized. `@staticmethod`/`@classmethod` methods have
//! no instance receiver and are excluded from the vertex set.

use crate::metrics::facts::{ContainerFact, ContainerKind, FileFacts, MethodFact};
use std::collections::HashSet;
use std::path::Path;
use tree_sitter::Node;

#[path = "python_imports.rs"]
mod imports;

// Registered-now/consumed-later (the same pattern as `frontend::grammar_schema`):
// the only reader is the `#[cfg(test)]` conformance gate in
// `python_imports.test.rs`, so this re-export is dead in the plain library build.
#[allow(unused_imports)]
pub(crate) use imports::{REFERENCED_FIELDS, REFERENCED_KINDS};

pub fn extract(path: &Path, src: &str) -> FileFacts {
    let mut parser = tree_sitter::Parser::new();
    let facts = FileFacts {
        file: path.to_path_buf(),
        ..FileFacts::default()
    };
    if parser
        .set_language(&crate::lang::Lang::Python.ts_language())
        .is_err()
    {
        return facts;
    }
    let Some(tree) = parser.parse(src, None) else {
        return facts;
    };

    let mut containers = Vec::new();
    collect_classes(tree.root_node(), src, &mut containers);
    let facts = FileFacts {
        containers,
        ..facts
    };
    imports::fill(tree.root_node(), src, facts)
}

fn collect_classes(node: Node, src: &str, out: &mut Vec<ContainerFact>) {
    if node.kind() == "class_definition" {
        out.push(build_container(node, src));
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_classes(child, src, out);
    }
}

fn build_container(class_def: Node, src: &str) -> ContainerFact {
    let name = class_def
        .child_by_field_name("name")
        .map(|n| text(n, src).to_string())
        .unwrap_or_default();
    let span = (
        class_def.start_position().row as u32 + 1,
        class_def.end_position().row as u32 + 1,
    );

    // Pass 1: eligible (non-static/classmethod, receiver-bearing) methods.
    let mut eligible: Vec<(Node, String, String)> = Vec::new(); // (fn_node, name, receiver)
    if let Some(body) = class_def.child_by_field_name("body") {
        let mut cursor = body.walk();
        for item in body.children(&mut cursor) {
            let Some((fn_node, excluded)) = unwrap_method_candidate(item, src) else {
                continue;
            };
            if excluded {
                continue;
            }
            let Some(name_node) = fn_node.child_by_field_name("name") else {
                continue;
            };
            let Some(receiver) = first_parameter_name(fn_node, src) else {
                continue;
            };
            eligible.push((fn_node, text(name_node, src).to_string(), receiver));
        }
    }
    let method_names: HashSet<String> = eligible.iter().map(|(_, n, _)| n.clone()).collect();

    // Pass 2: field-use / sibling-call edges.
    let methods = eligible
        .into_iter()
        .map(|(fn_node, method_name, receiver)| {
            let mspan = (
                fn_node.start_position().row as u32 + 1,
                fn_node.end_position().row as u32 + 1,
            );
            let mut field_uses = Vec::new();
            let mut sibling_calls = Vec::new();
            if let Some(body) = fn_node.child_by_field_name("body") {
                walk_body(
                    body,
                    src,
                    &receiver,
                    &method_names,
                    &mut field_uses,
                    &mut sibling_calls,
                );
            }
            MethodFact {
                name: method_name,
                span: mspan,
                field_uses,
                sibling_calls,
            }
        })
        .collect();

    ContainerFact {
        name,
        kind: ContainerKind::Type,
        span,
        methods,
        declared_fields: Vec::new(),
    }
}

/// A class body's direct child, resolved to `(function_definition, excluded)`
/// when it names a method at all — `None` for anything else (nested classes,
/// docstrings, class-level assignments). `excluded` is true for
/// `@staticmethod`/`@classmethod` (spec §6.3): still a real method
/// declaration, just not a vertex (no instance receiver to touch state
/// through).
fn unwrap_method_candidate<'a>(item: Node<'a>, src: &str) -> Option<(Node<'a>, bool)> {
    match item.kind() {
        "function_definition" => Some((item, false)),
        "decorated_definition" => {
            let def = item.child_by_field_name("definition")?;
            if def.kind() != "function_definition" {
                return None;
            }
            let excluded = has_static_or_classmethod_decorator(item, src);
            Some((def, excluded))
        }
        _ => None,
    }
}

/// True iff `decorated` carries a bare `@staticmethod` or `@classmethod`
/// (spec §6.3's exact exclusion set — any OTHER decorator, including
/// `@property` or a project-specific one, leaves the method eligible).
fn has_static_or_classmethod_decorator(decorated: Node, src: &str) -> bool {
    let mut cursor = decorated.walk();
    decorated
        .children(&mut cursor)
        .filter(|c| c.kind() == "decorator")
        .filter_map(|dec| dec.named_child(0))
        .filter(|inner| inner.kind() == "identifier")
        .any(|inner| matches!(text(inner, src), "staticmethod" | "classmethod"))
}

fn first_parameter_name(fn_node: Node, src: &str) -> Option<String> {
    let params = fn_node.child_by_field_name("parameters")?;
    let mut cursor = params.walk();
    let first = params.named_children(&mut cursor).next()?;
    match first.kind() {
        "identifier" => Some(text(first, src).to_string()),
        "typed_parameter" => {
            let mut c2 = first.walk();
            first
                .children(&mut c2)
                .find(|c| c.kind() == "identifier")
                .map(|id| text(id, src).to_string())
        }
        "default_parameter" | "typed_default_parameter" => {
            let name = first.child_by_field_name("name")?;
            (name.kind() == "identifier").then(|| text(name, src).to_string())
        }
        _ => None,
    }
}

fn walk_body(
    node: Node,
    src: &str,
    receiver: &str,
    method_names: &HashSet<String>,
    field_uses: &mut Vec<String>,
    sibling_calls: &mut Vec<String>,
) {
    if node.kind() == "call" {
        if let Some(func) = node.child_by_field_name("function") {
            if func.kind() == "attribute" {
                let is_receiver = func
                    .child_by_field_name("object")
                    .is_some_and(|o| o.kind() == "identifier" && text(o, src) == receiver);
                if is_receiver {
                    if let Some(attr) = func.child_by_field_name("attribute") {
                        let name = text(attr, src).to_string();
                        if method_names.contains(&name) {
                            sibling_calls.push(name);
                        } else {
                            field_uses.push(name);
                        }
                    }
                } else {
                    walk_body(func, src, receiver, method_names, field_uses, sibling_calls);
                }
            } else {
                walk_body(func, src, receiver, method_names, field_uses, sibling_calls);
            }
        }
        if let Some(args) = node.child_by_field_name("arguments") {
            walk_body(args, src, receiver, method_names, field_uses, sibling_calls);
        }
        return;
    }
    if node.kind() == "attribute" {
        let is_receiver = node
            .child_by_field_name("object")
            .is_some_and(|o| o.kind() == "identifier" && text(o, src) == receiver);
        if is_receiver {
            if let Some(attr) = node.child_by_field_name("attribute") {
                field_uses.push(text(attr, src).to_string());
            }
            return;
        }
        // Fall through: e.g. `a.b.c` where `a.b` isn't `receiver.*` — recurse
        // to find a nested `receiver.*` (the `a.b` half); the outer `.c`
        // itself is never receiver-qualified and stays uncounted.
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_body(
            child,
            src,
            receiver,
            method_names,
            field_uses,
            sibling_calls,
        );
    }
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    node.utf8_text(src.as_bytes()).unwrap_or_default()
}

#[cfg(test)]
#[path = "python.test.rs"]
mod python_tests;

#[cfg(test)]
#[path = "python_imports.test.rs"]
mod python_imports_tests;
