use super::*;
use crate::metrics::facts::ImportDetail;

fn py_imports(src: &str) -> Vec<(u32, Option<String>, bool)> {
    let facts = extract(std::path::Path::new("fixture.py"), src);
    facts
        .imports
        .into_iter()
        .map(|f| match f.detail {
            ImportDetail::Python {
                level,
                module,
                is_star,
            } => (level, module, is_star),
            other => panic!("expected ImportDetail::Python, got {other:?}"),
        })
        .collect()
}

// ============================================================================
// Real-world fixture 1 — a mix of absolute, aliased, and relative imports.
// Provenance: benches/corpus/flask/src/flask/blueprints.py:1-12.
//
// Oracle: `import_statement`s (`import os`, `import typing as t`) are always
// absolute (`level = 0`); `import_from_statement`s split on whether
// `module_name` is a `dotted_name` (absolute, `level = 0`) or a
// `relative_import` (`level` = the `import_prefix`'s dot count). Six
// `from`-imports here all use a SINGLE leading dot -> `level = 1` each. Every
// statement is ONE fact regardless of how many names it imports (§7.3: Tier-2
// resolution is module-granular, not symbol-granular) — the two `from
// .sansio.blueprints import ...` lines are separate statements naming the
// SAME module, so they produce two (correctly duplicate) facts.
// ============================================================================
const FLASK_BLUEPRINTS_IMPORTS: &str = r#"
from __future__ import annotations

import os
import typing as t
from datetime import timedelta

from .cli import AppGroup
from .globals import current_app
from .helpers import send_from_directory
from .sansio.blueprints import Blueprint as SansioBlueprint
from .sansio.blueprints import BlueprintSetupState as BlueprintSetupState  # noqa
from .sansio.scaffold import _sentinel
"#;

#[test]
fn python_real_world_mixed_absolute_aliased_and_relative_imports() {
    let imports = py_imports(FLASK_BLUEPRINTS_IMPORTS);
    assert_eq!(
        imports,
        vec![
            (0, Some("__future__".to_string()), false),
            (0, Some("os".to_string()), false),
            (0, Some("typing".to_string()), false),
            (0, Some("datetime".to_string()), false),
            (1, Some("cli".to_string()), false),
            (1, Some("globals".to_string()), false),
            (1, Some("helpers".to_string()), false),
            (1, Some("sansio.blueprints".to_string()), false),
            (1, Some("sansio.blueprints".to_string()), false),
            (1, Some("sansio.scaffold".to_string()), false),
        ]
    );
}

// ============================================================================
// Real-world fixture 2 — `from . import X`: a relative import with NO module
// part after the dot(s).
// Provenance: benches/corpus/flask/src/flask/cli.py:45.
//
// Oracle: `module_name` is a `relative_import` holding only an
// `import_prefix` (one dot) — no `dotted_name` child -> `module = None`.
// ============================================================================
const FLASK_CLI_BARE_DOT_IMPORT: &str = "from . import Flask\n";

#[test]
fn python_real_world_relative_import_with_no_module_part() {
    let imports = py_imports(FLASK_CLI_BARE_DOT_IMPORT);
    assert_eq!(imports, vec![(1, None, false)]);
}

// ============================================================================
// Real-world fixture 3 — the `__import__(...)` dynamic-import spelling.
// Provenance: benches/corpus/flask/src/flask/cli.py:245.
//
// Oracle: a bare `__import__(...)` call is not a `from`/`import` statement at
// all, so it contributes ZERO `ImportFact`s — but it must bump
// `dynamic_import_sites` by one (the declared-undercount counter, §7.3).
// ============================================================================
const FLASK_CLI_DUNDER_IMPORT_CALL: &str = "__import__(module_name)\n";

#[test]
fn python_real_world_dunder_import_call_is_a_dynamic_import_site_not_an_import_fact() {
    let facts = extract(std::path::Path::new("cli.py"), FLASK_CLI_DUNDER_IMPORT_CALL);
    assert!(facts.imports.is_empty());
    assert_eq!(facts.dynamic_import_sites, 1);
}

// ============================================================================
// Structural / synthetic tests — forms not (cleanly) present in wave-1 corpus.
// ============================================================================

#[test]
fn wildcard_from_import_sets_is_star() {
    let imports = py_imports("from os.path import *\n");
    assert_eq!(imports, vec![(0, Some("os.path".to_string()), true)]);
}

#[test]
fn deeper_relative_level_counts_every_leading_dot() {
    let imports = py_imports("from ..pkg import mod\n");
    assert_eq!(imports, vec![(2, Some("pkg".to_string()), false)]);
}

#[test]
fn bare_dots_with_no_trailing_module_at_a_deeper_level() {
    let imports = py_imports("from .. import sibling\n");
    assert_eq!(imports, vec![(2, None, false)]);
}

#[test]
fn importlib_import_module_spelling_is_a_dynamic_import_site() {
    let facts = extract(
        std::path::Path::new("f.py"),
        "importlib.import_module(name)\n",
    );
    assert_eq!(facts.dynamic_import_sites, 1);
}

#[test]
fn a_plain_call_is_not_a_dynamic_import_site() {
    let facts = extract(std::path::Path::new("f.py"), "print(1)\n");
    assert_eq!(facts.dynamic_import_sites, 0);
}

#[test]
fn multiple_import_statements_produce_one_fact_each() {
    let imports = py_imports("import os, sys\n");
    assert_eq!(
        imports,
        vec![
            (0, Some("os".to_string()), false),
            (0, Some("sys".to_string()), false),
        ]
    );
}

#[test]
fn imports_carry_the_statements_own_line_span() {
    let facts = extract(std::path::Path::new("f.py"), "\nimport os\n");
    assert_eq!(facts.imports.len(), 1);
    assert_eq!(facts.imports[0].span, (2, 2));
}

// ============================================================================
// Abstractness facts (§6.3/§8.2): a class with an `ABC`/`Protocol` base, or
// carrying an `@abstractmethod`-decorated method, is abstract; every other
// class is concrete. Approximation, stated in report output — Python has no
// structural "this class cannot be instantiated" marker to read instead.
// ============================================================================

#[test]
fn a_class_inheriting_abc_is_abstract() {
    let facts = extract(
        std::path::Path::new("f.py"),
        "from abc import ABC\nclass Shape(ABC):\n    pass\n",
    );
    assert_eq!(facts.abstract_types, 1);
    assert_eq!(facts.concrete_types, 0);
}

#[test]
fn a_class_inheriting_protocol_is_abstract() {
    let facts = extract(
        std::path::Path::new("f.py"),
        "class Sized(Protocol):\n    def __len__(self) -> int: ...\n",
    );
    assert_eq!(facts.abstract_types, 1);
    assert_eq!(facts.concrete_types, 0);
}

#[test]
fn a_class_with_an_abstractmethod_is_abstract_even_without_an_abc_base() {
    let src = "class Base:\n    @abstractmethod\n    def run(self): ...\n";
    let facts = extract(std::path::Path::new("f.py"), src);
    assert_eq!(facts.abstract_types, 1);
    assert_eq!(facts.concrete_types, 0);
}

#[test]
fn a_plain_class_is_concrete() {
    let facts = extract(std::path::Path::new("f.py"), "class Point:\n    pass\n");
    assert_eq!(facts.abstract_types, 0);
    assert_eq!(facts.concrete_types, 1);
}

#[test]
fn a_dotted_abc_base_is_still_recognized_as_abstract() {
    // `abc.ABC` (an `attribute` base, not a bare `identifier`) — the module-
    // qualified spelling, as common as the bare `ABC` import.
    let facts = extract(
        std::path::Path::new("f.py"),
        "import abc\nclass Shape(abc.ABC):\n    pass\n",
    );
    assert_eq!(facts.abstract_types, 1);
    assert_eq!(facts.concrete_types, 0);
}

#[test]
fn a_decorator_other_than_abstractmethod_does_not_make_a_class_abstract() {
    // A decorated method that is NOT `@abstractmethod` (here `@staticmethod`)
    // must not trip the abstractness check — only the specific decorator
    // name counts, not "any decorated method at all".
    let src = "class Base:\n    @staticmethod\n    def run(): ...\n";
    let facts = extract(std::path::Path::new("f.py"), src);
    assert_eq!(facts.abstract_types, 0);
    assert_eq!(facts.concrete_types, 1);
}

// ============================================================================
// WP3 conformance gate (§7.2): every kind/field `python.rs` references must
// still exist in the pinned `tree-sitter-python` grammar it links against.
// ============================================================================

#[test]
fn referenced_constructs_exist_in_the_linked_grammar() {
    let dead = crate::metrics::facts::dead_references(
        crate::lang::Lang::Python,
        REFERENCED_KINDS,
        REFERENCED_FIELDS,
    );
    assert!(
        dead.is_empty(),
        "python metrics extractor references {} construct(s) absent from the linked grammar: \
         {dead:?}",
        dead.len(),
    );
}
