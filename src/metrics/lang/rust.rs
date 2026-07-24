//! Wave-1 metrics extraction for rust. Tier-1 facts (WP3) and the cohesion
//! containers WP1 consumes are filled here against the raw CST — never against
//! normalized trees, whose `abstract_idents`/`abstract_literals` passes
//! (`src/normalize.rs:253-254`) replace the identifiers metrics needs.
//!
//! Container aggregation key (spec §6.3): the `impl` self-type text, generics
//! stripped. Inherent AND trait impls of the same type in one file merge into
//! ONE `ContainerFact` — a type's cohesion is about its whole method set, not
//! which block happened to declare each method.

use crate::metrics::facts::{ContainerFact, ContainerKind, FileFacts, MethodFact};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tree_sitter::Node;

#[path = "rust_imports.rs"]
mod imports;

// Registered-now/consumed-later (the same pattern as `frontend::grammar_schema`):
// the only reader is the `#[cfg(test)]` conformance gate in `rust_imports.test.rs`,
// so this re-export is dead in the plain library build.
#[allow(unused_imports)]
pub(crate) use imports::{REFERENCED_FIELDS, REFERENCED_KINDS};

pub fn extract(path: &Path, src: &str) -> FileFacts {
    let mut parser = tree_sitter::Parser::new();
    let facts = FileFacts {
        file: path.to_path_buf(),
        ..FileFacts::default()
    };
    if parser
        .set_language(&crate::lang::Lang::Rust.ts_language())
        .is_err()
    {
        return facts;
    }
    let Some(tree) = parser.parse(src, None) else {
        return facts;
    };

    let mut declared: HashMap<String, Vec<String>> = HashMap::new();
    let mut impls: HashMap<String, Vec<Node>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    collect_items(tree.root_node(), src, &mut declared, &mut impls, &mut order);

    let mut containers = Vec::new();
    for name in order {
        let Some(impl_blocks) = impls.get(&name) else {
            continue;
        };
        containers.push(build_container(
            &name,
            impl_blocks,
            declared.get(&name).cloned().unwrap_or_default(),
            src,
        ));
    }

    let facts = FileFacts {
        containers,
        ..facts
    };
    imports::fill(tree.root_node(), src, facts)
}

/// Walk the whole tree (items may nest inside `mod` blocks) collecting struct/
/// enum field declarations and impl blocks, keyed by self-type name. `order`
/// records each self-type's first-seen position so output is deterministic.
fn collect_items<'a>(
    node: Node<'a>,
    src: &str,
    declared: &mut HashMap<String, Vec<String>>,
    impls: &mut HashMap<String, Vec<Node<'a>>>,
    order: &mut Vec<String>,
) {
    match node.kind() {
        "struct_item" => {
            if let Some(name) = node.child_by_field_name("name") {
                let key = text(name, src).to_string();
                let fields = struct_fields(node, src);
                declared.entry(key).or_default().extend(fields);
            }
        }
        "enum_item" => {
            if let Some(name) = node.child_by_field_name("name") {
                let key = text(name, src).to_string();
                let fields = enum_fields(node, src);
                declared.entry(key).or_default().extend(fields);
            }
        }
        "impl_item" => {
            if let Some(name) = self_type_name(node, src) {
                if !impls.contains_key(&name) {
                    order.push(name.clone());
                }
                impls.entry(name).or_default().push(node);
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_items(child, src, declared, impls, order);
    }
}

fn struct_fields(node: Node, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(body) = node.child_by_field_name("body")
        && body.kind() == "field_declaration_list"
    {
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            if child.kind() == "field_declaration"
                && let Some(name) = child.child_by_field_name("name")
            {
                out.push(text(name, src).to_string());
            }
        }
    }
    out
}

fn enum_fields(node: Node, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(body) = node.child_by_field_name("body") else {
        return out;
    };
    let mut cursor = body.walk();
    for variant in body.children(&mut cursor) {
        if variant.kind() != "enum_variant" {
            continue;
        }
        let Some(vbody) = variant.child_by_field_name("body") else {
            continue;
        };
        if vbody.kind() != "field_declaration_list" {
            continue;
        }
        let mut vcursor = vbody.walk();
        for field in vbody.children(&mut vcursor) {
            if field.kind() == "field_declaration"
                && let Some(name) = field.child_by_field_name("name")
            {
                out.push(text(name, src).to_string());
            }
        }
    }
    out
}

/// The `impl` block's Self type, generics stripped (spec §6.3).
fn self_type_name(impl_item: Node, src: &str) -> Option<String> {
    let ty = impl_item.child_by_field_name("type")?;
    Some(match ty.kind() {
        "generic_type" => text(ty.child_by_field_name("type")?, src).to_string(),
        "scoped_type_identifier" => text(ty.child_by_field_name("name")?, src).to_string(),
        _ => text(ty, src).to_string(),
    })
}

fn build_container(
    name: &str,
    impl_blocks: &[Node],
    declared_fields: Vec<String>,
    src: &str,
) -> ContainerFact {
    let span = impl_blocks
        .iter()
        .map(|n| {
            (
                n.start_position().row as u32 + 1,
                n.end_position().row as u32 + 1,
            )
        })
        .fold((u32::MAX, 0u32), |(lo, hi), (s, e)| (lo.min(s), hi.max(e)));

    // Pass 1: collect every eligible (receiver-bearing) method's node+name
    // across ALL impl blocks of this type, so a method in one impl can be
    // recognized as a sibling-call target from another (§6.3: impls merge).
    let mut eligible: Vec<(Node, String)> = Vec::new();
    for impl_block in impl_blocks {
        let Some(body) = impl_block.child_by_field_name("body") else {
            continue;
        };
        let mut cursor = body.walk();
        for item in body.children(&mut cursor) {
            if item.kind() != "function_item" {
                continue;
            }
            if !has_self_parameter(item) {
                continue;
            }
            if let Some(name_node) = item.child_by_field_name("name") {
                eligible.push((item, text(name_node, src).to_string()));
            }
        }
    }
    let method_names: HashSet<String> = eligible.iter().map(|(_, n)| n.clone()).collect();

    // Pass 2: extract field-use/sibling-call edges now that the full sibling
    // name set is known.
    let methods = eligible
        .into_iter()
        .map(|(node, method_name)| {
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

fn has_self_parameter(function_item: Node) -> bool {
    let Some(params) = function_item.child_by_field_name("parameters") else {
        return false;
    };
    let mut cursor = params.walk();
    params
        .children(&mut cursor)
        .any(|c| c.kind() == "self_parameter")
}

/// Walk a method body collecting `self.field` uses and `self.method(..)`
/// sibling calls (spec §6.2's uniform disambiguation rule: a call through the
/// receiver is a method edge only when the name is a declared sibling method;
/// otherwise it is a field use, covering fields that hold callables).
fn walk_body(
    node: Node,
    src: &str,
    method_names: &HashSet<String>,
    field_uses: &mut Vec<String>,
    sibling_calls: &mut Vec<String>,
) {
    if node.kind() == "call_expression" {
        if let Some(func) = node.child_by_field_name("function") {
            if func.kind() == "field_expression" {
                let is_self_receiver = func
                    .child_by_field_name("value")
                    .is_some_and(|v| v.kind() == "self");
                if is_self_receiver {
                    if let Some(field) = func.child_by_field_name("field") {
                        let name = text(field, src).to_string();
                        if method_names.contains(name.as_str()) {
                            sibling_calls.push(name);
                        } else {
                            field_uses.push(name);
                        }
                    }
                } else {
                    walk_body(func, src, method_names, field_uses, sibling_calls);
                }
            } else {
                walk_body(func, src, method_names, field_uses, sibling_calls);
            }
        }
        if let Some(args) = node.child_by_field_name("arguments") {
            walk_body(args, src, method_names, field_uses, sibling_calls);
        }
        return;
    }
    if node.kind() == "field_expression" {
        let is_self_receiver = node
            .child_by_field_name("value")
            .is_some_and(|v| v.kind() == "self");
        if is_self_receiver {
            if let Some(field) = node.child_by_field_name("field") {
                field_uses.push(text(field, src).to_string());
            }
            return;
        }
        // Fall through: `a.b.c` where `a.b` isn't `self.*` — recurse to find
        // a nested `self.*` (e.g. the `a.b` half), but the outer `.c` access
        // itself is never self-qualified and stays uncounted.
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_body(child, src, method_names, field_uses, sibling_calls);
    }
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    node.utf8_text(src.as_bytes()).unwrap_or_default()
}

#[cfg(test)]
#[path = "rust.test.rs"]
mod rust_tests;

#[cfg(test)]
#[path = "rust_imports.test.rs"]
mod rust_imports_tests;
