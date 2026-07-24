//! WP3 Tier-1 facts for python: import/from-import sites, the
//! `importlib`/`__import__` dynamic-import counter, and the abstract/concrete
//! type count (Martin A-metric input, approximated per spec §7.3/§8.2). Split
//! out of `python.rs` (the WP1 cohesion extractor) once the combined file
//! crossed the 500-line cap — same file, same grammar, same `extract()`
//! caller, just a second CST pass kept in its own module for size.

use crate::metrics::facts::{FileFacts, ImportDetail, ImportFact};
use tree_sitter::Node;

/// Every CST node kind `python.rs`'s two passes (cohesion + this module)
/// match on. Licenses this table against the linked grammar's reflection
/// surface — see `python_imports.test.rs`'s
/// `referenced_constructs_exist_in_the_linked_grammar`.
/// Registered-now/consumed-later (the `frontend::grammar_schema` pattern): the
/// only reader is that `#[cfg(test)]` gate, so this is dead in the plain
/// library build.
#[allow(dead_code)]
pub(crate) const REFERENCED_KINDS: &[&str] = &[
    "class_definition",
    "function_definition",
    "decorated_definition",
    "decorator",
    "identifier",
    "typed_parameter",
    "default_parameter",
    "typed_default_parameter",
    "call",
    "attribute",
    "import_statement",
    "import_from_statement",
    "aliased_import",
    "dotted_name",
    "relative_import",
    "import_prefix",
    "wildcard_import",
    "future_import_statement",
];

/// Every field name either pass reads via `child_by_field_name`. Same gate.
#[allow(dead_code)]
pub(crate) const REFERENCED_FIELDS: &[&str] = &[
    "name",
    "body",
    "parameters",
    "definition",
    "function",
    "arguments",
    "object",
    "attribute",
    "module_name",
    "superclasses",
];

/// Fills in `imports`/`dynamic_import_sites`/`abstract_types`/
/// `concrete_types` on an already container-populated `FileFacts` — the
/// second CST pass `python.rs::extract` runs over the same parsed tree.
pub(crate) fn fill(root: Node, src: &str, facts: FileFacts) -> FileFacts {
    let mut imports = Vec::new();
    let mut dynamic_import_sites = 0u32;
    collect_imports(root, src, &mut imports, &mut dynamic_import_sites);
    let (abstract_types, concrete_types) = count_types(root, src);
    FileFacts {
        imports,
        dynamic_import_sites,
        abstract_types,
        concrete_types,
        ..facts
    }
}

/// Walk the whole tree collecting `import_statement`/`import_from_statement`
/// sites and `importlib`/`__import__` call spellings (spec §7.3). One fact
/// per `import_statement` NAME entry (`import os, sys` names two distinct
/// modules) but exactly ONE fact per `import_from_statement` regardless of
/// how many names it imports — Tier-2 resolution is module-granular, and
/// `from x import a, b, c` is one dependency on `x`, not three.
fn collect_imports(node: Node, src: &str, out: &mut Vec<ImportFact>, dynamic_sites: &mut u32) {
    match node.kind() {
        "import_statement" => {
            let mut cursor = node.walk();
            for entry in node.children_by_field_name("name", &mut cursor) {
                if let Some(module) = dotted_or_aliased_text(entry, src) {
                    out.push(python_import(node, 0, Some(module), false));
                }
            }
        }
        "import_from_statement" => {
            if let Some(module_name) = node.child_by_field_name("module_name") {
                let (level, module) = relative_or_absolute(module_name, src);
                out.push(python_import(
                    node,
                    level,
                    module,
                    has_wildcard_import(node),
                ));
            }
        }
        // `from __future__ import x` is its OWN grammar production, not an
        // `import_from_statement` — `__future__` is an anonymous literal
        // token, not a `module_name` field, so the module name is supplied
        // here rather than read off the tree.
        "future_import_statement" => {
            out.push(python_import(
                node,
                0,
                Some("__future__".to_string()),
                false,
            ));
        }
        "call" => {
            if let Some(func) = node.child_by_field_name("function")
                && is_dynamic_import_call(func, src)
            {
                *dynamic_sites += 1;
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_imports(child, src, out, dynamic_sites);
    }
}

fn dotted_or_aliased_text(entry: Node, src: &str) -> Option<String> {
    match entry.kind() {
        "dotted_name" => Some(text(entry, src).to_string()),
        "aliased_import" => entry
            .child_by_field_name("name")
            .map(|n| text(n, src).to_string()),
        _ => None,
    }
}

/// `module_name` is either a `dotted_name` (absolute, `level = 0`) or a
/// `relative_import` (`level` = the leading-dot count of its `import_prefix`
/// child; `module` = its optional trailing `dotted_name` child, absent for
/// `from . import x` / `from .. import x`).
fn relative_or_absolute(module_name: Node, src: &str) -> (u32, Option<String>) {
    match module_name.kind() {
        "dotted_name" => (0, Some(text(module_name, src).to_string())),
        "relative_import" => {
            let mut level = 0u32;
            let mut module = None;
            let mut cursor = module_name.walk();
            for child in module_name.named_children(&mut cursor) {
                match child.kind() {
                    "import_prefix" => {
                        level = text(child, src).chars().filter(|&c| c == '.').count() as u32;
                    }
                    "dotted_name" => module = Some(text(child, src).to_string()),
                    _ => {}
                }
            }
            (level, module)
        }
        _ => (0, None),
    }
}

fn has_wildcard_import(import_from: Node) -> bool {
    let mut cursor = import_from.walk();
    import_from
        .children(&mut cursor)
        .any(|c| c.kind() == "wildcard_import")
}

fn python_import(node: Node, level: u32, module: Option<String>, is_star: bool) -> ImportFact {
    ImportFact {
        span: (
            node.start_position().row as u32 + 1,
            node.end_position().row as u32 + 1,
        ),
        detail: ImportDetail::Python {
            level,
            module,
            is_star,
        },
    }
}

/// The `importlib`/`__import__` CALL spellings (spec §7.3), never the merely
/// textual presence of "importlib" in an ordinary `import importlib.metadata`
/// statement — only an actual call site feeds the declared undercount.
fn is_dynamic_import_call(func: Node, src: &str) -> bool {
    if func.kind() == "identifier" && text(func, src) == "__import__" {
        return true;
    }
    base_identifier(func, src).as_deref() == Some("importlib")
}

/// The leftmost identifier of a (possibly chained) attribute expression:
/// `importlib.util.find_spec` -> `"importlib"`.
fn base_identifier(node: Node, src: &str) -> Option<String> {
    match node.kind() {
        "identifier" => Some(text(node, src).to_string()),
        "attribute" => base_identifier(node.child_by_field_name("object")?, src),
        _ => None,
    }
}

/// Martin A-metric input (spec §6.3/§8.2, an APPROXIMATION stated in report
/// output): a class with an `ABC`/`Protocol` base, or carrying an
/// `@abstractmethod`-decorated method, is abstract; every other class is
/// concrete. Python has no structural "cannot be instantiated" marker to
/// read instead.
fn count_types(node: Node, src: &str) -> (u32, u32) {
    let mut abstract_types = 0u32;
    let mut concrete_types = 0u32;
    walk_types(node, src, &mut abstract_types, &mut concrete_types);
    (abstract_types, concrete_types)
}

fn walk_types(node: Node, src: &str, abstract_types: &mut u32, concrete_types: &mut u32) {
    if node.kind() == "class_definition" {
        if is_abstract_class(node, src) {
            *abstract_types += 1;
        } else {
            *concrete_types += 1;
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_types(child, src, abstract_types, concrete_types);
    }
}

fn is_abstract_class(class_def: Node, src: &str) -> bool {
    if let Some(supers) = class_def.child_by_field_name("superclasses") {
        let mut cursor = supers.walk();
        for base in supers.named_children(&mut cursor) {
            let name = match base.kind() {
                "identifier" => Some(text(base, src)),
                "attribute" => base.child_by_field_name("attribute").map(|a| text(a, src)),
                _ => None,
            };
            if matches!(name, Some("ABC") | Some("Protocol")) {
                return true;
            }
        }
    }
    let Some(body) = class_def.child_by_field_name("body") else {
        return false;
    };
    let mut cursor = body.walk();
    body.children(&mut cursor).any(|item| {
        item.kind() == "decorated_definition" && has_abstractmethod_decorator(item, src)
    })
}

fn has_abstractmethod_decorator(decorated: Node, src: &str) -> bool {
    let mut cursor = decorated.walk();
    decorated
        .children(&mut cursor)
        .filter(|c| c.kind() == "decorator")
        .filter_map(|dec| dec.named_child(0))
        .filter(|inner| inner.kind() == "identifier")
        .any(|inner| text(inner, src) == "abstractmethod")
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    node.utf8_text(src.as_bytes()).unwrap_or_default()
}
