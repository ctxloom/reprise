//! Wave-1 metrics extraction for go. Tier-1 facts (WP3) and the cohesion
//! containers WP1 consumes are filled here against the raw CST — never against
//! normalized trees, whose `abstract_idents`/`abstract_literals` passes
//! (`src/normalize.rs:253-254`) replace the identifiers metrics needs.
//!
//! Container aggregation key (spec §6.3): the receiver type name, pointer
//! `*T` normalized to `T`. Every Go method has a receiver by construction (a
//! plain `func` with no receiver is never a `method_declaration`), so there
//! is no vertex-set filter to apply here — unlike Rust/Python.

use crate::metrics::facts::{
    ContainerFact, ContainerKind, FileFacts, ImportDetail, ImportFact, MethodFact,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tree_sitter::Node;

/// Every CST node kind `go.rs` matches on, by string. Licenses this table
/// against the linked grammar's reflection surface — see
/// `go_imports.test.rs`'s `referenced_constructs_exist_in_the_linked_grammar`.
/// Registered-now/consumed-later (the `frontend::grammar_schema` pattern): the
/// only reader is that `#[cfg(test)]` gate, so this is dead in the plain
/// library build.
#[allow(dead_code)]
pub(crate) const REFERENCED_KINDS: &[&str] = &[
    "type_spec",
    "struct_type",
    "interface_type",
    "method_declaration",
    "field_declaration_list",
    "field_declaration",
    "parameter_declaration",
    "pointer_type",
    "selector_expression",
    "call_expression",
    "import_spec",
];

/// Every field name `go.rs` reads via `child_by_field_name`. Same gate.
#[allow(dead_code)]
pub(crate) const REFERENCED_FIELDS: &[&str] = &[
    "name",
    "type",
    "receiver",
    "parameters",
    "body",
    "operand",
    "field",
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
        .set_language(&crate::lang::Lang::Go.ts_language())
        .is_err()
    {
        return facts;
    }
    let Some(tree) = parser.parse(src, None) else {
        return facts;
    };

    let mut declared: HashMap<String, Vec<String>> = HashMap::new();
    let mut methods_by_type: HashMap<String, Vec<Node>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    collect_items(
        tree.root_node(),
        src,
        &mut declared,
        &mut methods_by_type,
        &mut order,
    );

    let mut containers = Vec::new();
    for name in order {
        let Some(method_nodes) = methods_by_type.get(&name) else {
            continue;
        };
        containers.push(build_container(
            &name,
            method_nodes,
            declared.get(&name).cloned().unwrap_or_default(),
            src,
        ));
    }

    let mut imports = Vec::new();
    collect_imports(tree.root_node(), src, &mut imports);
    let (abstract_types, concrete_types) = count_types(tree.root_node());

    FileFacts {
        containers,
        imports,
        abstract_types,
        concrete_types,
        ..facts
    }
}

/// Martin A-metric input (spec §8.2): a `type_spec` whose `type` field is
/// `interface_type` is abstract, `struct_type` is concrete — counted across
/// the whole file regardless of whether the type ever gets a method.
fn count_types(node: Node) -> (u32, u32) {
    let (mut abstract_types, mut concrete_types) = (0u32, 0u32);
    if node.kind() == "type_spec"
        && let Some(ty) = node.child_by_field_name("type")
    {
        match ty.kind() {
            "interface_type" => abstract_types += 1,
            "struct_type" => concrete_types += 1,
            _ => {}
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let (a, c) = count_types(child);
        abstract_types += a;
        concrete_types += c;
    }
    (abstract_types, concrete_types)
}

/// Walk the whole tree collecting `import_spec`s (spec §7.3). No need to
/// distinguish the bare-single-import form from the parenthesized
/// `import_spec_list` form, or an aliased/blank/dot `name` from a plain one
/// — every `import_spec`, however it is reached, contributes exactly one
/// `path` fact, and `ImportDetail::Go` carries no alias.
fn collect_imports(node: Node, src: &str, out: &mut Vec<ImportFact>) {
    if node.kind() == "import_spec"
        && let Some(path_node) = node.child_by_field_name("path")
    {
        let raw = text(path_node, src);
        // Strip the one-char quote/backtick delimiter on each side, common to
        // `interpreted_string_literal` and `raw_string_literal` alike.
        let path = raw
            .strip_prefix(['"', '`'])
            .and_then(|s| s.strip_suffix(['"', '`']))
            .unwrap_or(raw)
            .to_string();
        out.push(ImportFact {
            span: (
                node.start_position().row as u32 + 1,
                node.end_position().row as u32 + 1,
            ),
            detail: ImportDetail::Go { path },
        });
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_imports(child, src, out);
    }
}

fn collect_items<'a>(
    node: Node<'a>,
    src: &str,
    declared: &mut HashMap<String, Vec<String>>,
    methods_by_type: &mut HashMap<String, Vec<Node<'a>>>,
    order: &mut Vec<String>,
) {
    match node.kind() {
        "type_spec" => {
            if let Some(name) = node.child_by_field_name("name")
                && let Some(ty) = node.child_by_field_name("type")
                && ty.kind() == "struct_type"
            {
                let key = text(name, src).to_string();
                declared
                    .entry(key)
                    .or_default()
                    .extend(struct_fields(ty, src));
            }
        }
        "method_declaration" => {
            if let Some(recv_type) = receiver_type_name(node, src) {
                if !methods_by_type.contains_key(&recv_type) {
                    order.push(recv_type.clone());
                }
                methods_by_type.entry(recv_type).or_default().push(node);
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_items(child, src, declared, methods_by_type, order);
    }
}

fn struct_fields(struct_type: Node, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = struct_type.walk();
    let Some(list) = struct_type
        .children(&mut cursor)
        .find(|c| c.kind() == "field_declaration_list")
    else {
        return out;
    };
    let mut lcursor = list.walk();
    for field_decl in list.children(&mut lcursor) {
        if field_decl.kind() != "field_declaration" {
            continue;
        }
        let mut fcursor = field_decl.walk();
        for name_node in field_decl.children_by_field_name("name", &mut fcursor) {
            out.push(text(name_node, src).to_string());
        }
    }
    out
}

/// The receiver's declared type name, pointer normalized to the bare name
/// (spec §6.3).
fn receiver_type_name(method_decl: Node, src: &str) -> Option<String> {
    let receiver = method_decl.child_by_field_name("receiver")?;
    let mut cursor = receiver.walk();
    let param = receiver
        .named_children(&mut cursor)
        .find(|c| c.kind() == "parameter_declaration")?;
    let ty = param.child_by_field_name("type")?;
    let ty = if ty.kind() == "pointer_type" {
        ty.named_child(0)?
    } else {
        ty
    };
    Some(text(ty, src).to_string())
}

/// The receiver identifier's name, whatever the author called it — Go
/// receiver names are arbitrary (spec §6.3), so this reads the declared
/// `name` field rather than assuming a convention like `r`/`self`.
fn receiver_name(method_decl: Node, src: &str) -> Option<String> {
    let receiver = method_decl.child_by_field_name("receiver")?;
    let mut cursor = receiver.walk();
    let param = receiver
        .named_children(&mut cursor)
        .find(|c| c.kind() == "parameter_declaration")?;
    let mut ncursor = param.walk();
    let name = param.children_by_field_name("name", &mut ncursor).next()?;
    Some(text(name, src).to_string())
}

fn build_container(
    name: &str,
    method_nodes: &[Node],
    declared_fields: Vec<String>,
    src: &str,
) -> ContainerFact {
    let span = method_nodes
        .iter()
        .map(|n| {
            (
                n.start_position().row as u32 + 1,
                n.end_position().row as u32 + 1,
            )
        })
        .fold((u32::MAX, 0u32), |(lo, hi), (s, e)| (lo.min(s), hi.max(e)));

    let entries: Vec<(Node, String, String)> = method_nodes
        .iter()
        .filter_map(|&n| {
            let name_node = n.child_by_field_name("name")?;
            let recv = receiver_name(n, src)?;
            Some((n, text(name_node, src).to_string(), recv))
        })
        .collect();
    let method_names: HashSet<String> = entries.iter().map(|(_, n, _)| n.clone()).collect();

    let methods = entries
        .into_iter()
        .map(|(node, method_name, recv)| {
            let mspan = (
                node.start_position().row as u32 + 1,
                node.end_position().row as u32 + 1,
            );
            let mut field_uses = Vec::new();
            let mut sibling_calls = Vec::new();
            if let Some(body) = node.child_by_field_name("body") {
                walk_body(
                    body,
                    src,
                    &recv,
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
        name: name.to_string(),
        kind: ContainerKind::Type,
        span,
        methods,
        declared_fields,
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
    if node.kind() == "call_expression" {
        if let Some(func) = node.child_by_field_name("function") {
            if func.kind() == "selector_expression" {
                let is_receiver = func
                    .child_by_field_name("operand")
                    .is_some_and(|o| o.kind() == "identifier" && text(o, src) == receiver);
                if is_receiver {
                    if let Some(field) = func.child_by_field_name("field") {
                        let name = text(field, src).to_string();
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
    if node.kind() == "selector_expression" {
        let is_receiver = node
            .child_by_field_name("operand")
            .is_some_and(|o| o.kind() == "identifier" && text(o, src) == receiver);
        if is_receiver {
            if let Some(field) = node.child_by_field_name("field") {
                field_uses.push(text(field, src).to_string());
            }
            return;
        }
        // Fall through: e.g. `a.b.c` where `a.b` isn't `receiver.*` — recurse
        // to find a nested `receiver.*`; the outer `.c` stays uncounted.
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
#[path = "go.test.rs"]
mod go_tests;

#[cfg(test)]
#[path = "go_imports.test.rs"]
mod go_imports_tests;
