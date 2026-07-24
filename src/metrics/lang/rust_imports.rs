//! WP3 Tier-1 facts for rust: import/use sites, file-mod declarations, and
//! the abstract/concrete type count (Martin A-metric input). Split out of
//! `rust.rs` (the WP1 cohesion extractor) once the combined file crossed the
//! 500-line cap — same file, same grammar, same `extract()` caller, just a
//! second CST pass kept in its own module for size.

use crate::metrics::facts::{FileFacts, ImportDetail, ImportFact};
use tree_sitter::Node;

/// Every CST node kind `rust.rs`'s two passes (cohesion + this module) match
/// on. Licenses this table against the linked grammar's reflection surface —
/// see `rust_imports.test.rs`'s `referenced_constructs_exist_in_the_linked_grammar`.
/// Registered-now/consumed-later (the `frontend::grammar_schema` pattern): the
/// only reader is that `#[cfg(test)]` gate, so this is dead in the plain
/// library build.
#[allow(dead_code)]
pub(crate) const REFERENCED_KINDS: &[&str] = &[
    "struct_item",
    "enum_item",
    "trait_item",
    "impl_item",
    "field_declaration_list",
    "field_declaration",
    "enum_variant",
    "generic_type",
    "scoped_type_identifier",
    "function_item",
    "self_parameter",
    "call_expression",
    "field_expression",
    "self",
    "use_declaration",
    "use_as_clause",
    "use_wildcard",
    "use_list",
    "scoped_use_list",
    "extern_crate_declaration",
    "mod_item",
    "visibility_modifier",
];

/// Every field name either pass reads via `child_by_field_name`. Same gate.
#[allow(dead_code)]
pub(crate) const REFERENCED_FIELDS: &[&str] = &[
    "name",
    "body",
    "type",
    "parameters",
    "function",
    "arguments",
    "value",
    "field",
    "argument",
    "path",
    "list",
];

/// Fills in `imports`/`abstract_types`/`concrete_types` on an already
/// container-populated `FileFacts` — the second CST pass `rust.rs::extract`
/// runs over the same parsed tree.
pub(crate) fn fill(root: Node, src: &str, facts: FileFacts) -> FileFacts {
    let mut imports = Vec::new();
    collect_imports(root, src, &mut imports);
    let (abstract_types, concrete_types) = count_types(root);
    FileFacts {
        imports,
        abstract_types,
        concrete_types,
        ..facts
    }
}

/// Martin A-metric input (spec §6.3/§8.2): a `trait_item` is abstract, a
/// `struct_item`/`enum_item` is concrete — counted across the whole file,
/// independent of whether the type ever gets an `impl` (a type with zero
/// methods still counts as declared).
fn count_types(node: Node) -> (u32, u32) {
    let (mut abstract_types, mut concrete_types) = (0u32, 0u32);
    match node.kind() {
        "trait_item" => abstract_types += 1,
        "struct_item" | "enum_item" => concrete_types += 1,
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let (a, c) = count_types(child);
        abstract_types += a;
        concrete_types += c;
    }
    (abstract_types, concrete_types)
}

/// Walk the whole tree collecting `use_declaration`/`extern_crate_declaration`
/// import sites and file-mod (`mod x;`, no body) declarations (spec §7.3).
fn collect_imports(node: Node, src: &str, out: &mut Vec<ImportFact>) {
    match node.kind() {
        "use_declaration" => {
            let is_pub = has_visibility_modifier(node);
            if let Some(arg) = node.child_by_field_name("argument") {
                collect_use_arg(arg, src, None, is_pub, node, out);
            }
        }
        "extern_crate_declaration" => {
            if let Some(name) = node.child_by_field_name("name") {
                out.push(rust_import(
                    node,
                    text(name, src).to_string(),
                    false,
                    has_visibility_modifier(node),
                ));
            }
        }
        "mod_item" => {
            // Only the file-mod DECLARATION form (`mod x;`, no `body`) is an
            // import-bearing site — an inline `mod x { .. }` defines its
            // contents right here, with nothing for WP4's mod-tree to
            // resolve to a separate file.
            if node.child_by_field_name("body").is_none()
                && let Some(name) = node.child_by_field_name("name")
            {
                out.push(rust_import(
                    node,
                    text(name, src).to_string(),
                    false,
                    has_visibility_modifier(node),
                ));
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_imports(child, src, out);
    }
}

fn has_visibility_modifier(node: Node) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|c| c.kind() == "visibility_modifier")
}

fn rust_import(node: Node, path: String, is_glob: bool, is_reexport: bool) -> ImportFact {
    ImportFact {
        span: (
            node.start_position().row as u32 + 1,
            node.end_position().row as u32 + 1,
        ),
        detail: ImportDetail::Rust {
            path,
            is_glob,
            is_reexport,
        },
    }
}

/// Flatten a `use_declaration`'s `argument` (or a nested `use_list` entry)
/// into leaf import paths, threading a dotted-prefix accumulated from any
/// enclosing `scoped_use_list`. `site` is always the OUTER `use_declaration`
/// — every leaf fact spans the whole statement, not its own sub-span, since
/// an "import site" here is the statement, not the individual path.
///
/// The grammar's `node-types.json` proves this match is total over every
/// kind an `argument`/`use_list` entry can hold: `use_wildcard`, `use_list`,
/// `scoped_use_list`, and `use_as_clause` are the only wrapper kinds; every
/// other admitted kind (`crate`, `self`, `super`, `identifier`,
/// `metavariable`, `scoped_use_list`'s sibling `scoped_identifier`) is a
/// leaf path expression whose own source text IS the path as written — no
/// field-walking needed, since rustfmt'd source never puts whitespace inside
/// a `::`-joined path.
fn collect_use_arg(
    node: Node,
    src: &str,
    prefix: Option<&str>,
    is_pub: bool,
    site: Node,
    out: &mut Vec<ImportFact>,
) {
    match node.kind() {
        "use_wildcard" => {
            let base = node.named_child(0).map(|n| text(n, src).to_string());
            out.push(rust_import(
                site,
                join(prefix, base.as_deref()),
                true,
                is_pub,
            ));
        }
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_use_arg(child, src, prefix, is_pub, site, out);
            }
        }
        "scoped_use_list" => {
            let path_prefix = node
                .child_by_field_name("path")
                .map(|p| text(p, src).to_string());
            let combined = join(prefix, path_prefix.as_deref());
            if let Some(list) = node.child_by_field_name("list") {
                collect_use_arg(list, src, Some(&combined), is_pub, site, out);
            }
        }
        "use_as_clause" => {
            if let Some(path_node) = node.child_by_field_name("path") {
                let seg = text(path_node, src).to_string();
                out.push(rust_import(site, join(prefix, Some(&seg)), false, is_pub));
            }
        }
        _ => {
            // A leaf path expression (`crate`, `self`, `super`, `identifier`,
            // `metavariable`, `scoped_identifier`) — its own text is the path.
            let seg = text(node, src).to_string();
            out.push(rust_import(site, join(prefix, Some(&seg)), false, is_pub));
        }
    }
}

fn join(prefix: Option<&str>, seg: Option<&str>) -> String {
    match (prefix, seg) {
        (Some(p), Some(s)) => format!("{p}::{s}"),
        (Some(p), None) => p.to_string(),
        (None, Some(s)) => s.to_string(),
        (None, None) => String::new(),
    }
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    node.utf8_text(src.as_bytes()).unwrap_or_default()
}
