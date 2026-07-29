use super::*;
use crate::metrics::facts::ImportDetail;

/// Pull `(path, is_glob, is_reexport)` out of every `ImportFact` — the
/// `ImportDetail::Rust` fields under test (span assertions live separately).
fn rust_imports(src: &str) -> Vec<(String, bool, bool)> {
    let facts = extract(std::path::Path::new("fixture.rs"), src);
    facts
        .imports
        .into_iter()
        .map(|f| match f.detail {
            ImportDetail::Rust {
                path,
                is_glob,
                is_reexport,
            } => (path, is_glob, is_reexport),
            other => panic!("expected ImportDetail::Rust, got {other:?}"),
        })
        .collect()
}

// ============================================================================
// Real-world fixture 1 — a bare `use { .. }` group (no leading path prefix).
// Provenance: benches/corpus/ripgrep/crates/searcher/src/lines.rs:5-8.
//
// Oracle: the `use_declaration`'s `argument` is a `use_list` directly (no
// `scoped_use_list` wrapper — there is no path segment before the `{`), so
// each entry stands on its own: `bstr::ByteSlice` (plain), and
// `grep_matcher::{LineTerminator, Match}` (a nested `scoped_use_list`)
// flattens to two entries sharing the `grep_matcher::` prefix.
// ============================================================================
const RG_LINES_USE_GROUP: &str = r#"
use {
    bstr::ByteSlice,
    grep_matcher::{LineTerminator, Match},
};
"#;

#[test]
fn rust_real_world_bare_use_group_flattens_every_leaf() {
    let imports = rust_imports(RG_LINES_USE_GROUP);
    assert_eq!(
        imports,
        vec![
            ("bstr::ByteSlice".to_string(), false, false),
            ("grep_matcher::LineTerminator".to_string(), false, false),
            ("grep_matcher::Match".to_string(), false, false),
        ]
    );
}

// ============================================================================
// Real-world fixture 2 — `pub extern crate .. as ..` (aliased, re-exported).
// Provenance: benches/corpus/ripgrep/crates/grep/src/lib.rs:15-21.
//
// Oracle: six `extern_crate_declaration`s, each `pub` (visible outside the
// crate — the uniform `is_reexport` rule extends `pub use`'s meaning to any
// `pub`-prefixed import-bearing item, §7.3). The alias (`as cli`, ..) is not
// carried in `ImportDetail::Rust` (no `alias` field) — only the crate's own
// name is, since that is what WP4's resolver must locate.
// ============================================================================
const RG_GREP_EXTERN_CRATES: &str = r#"
pub extern crate grep_cli as cli;
pub extern crate grep_matcher as matcher;
#[cfg(feature = "pcre2")]
pub extern crate grep_pcre2 as pcre2;
pub extern crate grep_printer as printer;
pub extern crate grep_regex as regex;
pub extern crate grep_searcher as searcher;
"#;

#[test]
fn rust_real_world_extern_crate_declarations_are_reexported_imports() {
    let imports = rust_imports(RG_GREP_EXTERN_CRATES);
    assert_eq!(
        imports,
        vec![
            ("grep_cli".to_string(), false, true),
            ("grep_matcher".to_string(), false, true),
            ("grep_pcre2".to_string(), false, true),
            ("grep_printer".to_string(), false, true),
            ("grep_regex".to_string(), false, true),
            ("grep_searcher".to_string(), false, true),
        ]
    );
}

// ============================================================================
// Real-world fixture 3 — nested `pub use crate::{ .. }` re-exports plus two
// file-mod declarations.
// Provenance: benches/corpus/ripgrep/crates/pcre2/src/lib.rs:8-16.
//
// Oracle:
//   - `pub use pcre2::{is_jit_available, version};` -> a `scoped_use_list`
//     (path "pcre2") over a `use_list` of two plain identifiers: two facts,
//     `pcre2::is_jit_available` and `pcre2::version`, both re-exported.
//   - `pub use crate::{ error::{Error, ErrorKind}, matcher::{..} };` -> the
//     outer `scoped_use_list` (path "crate") wraps a `use_list` whose two
//     entries are THEMSELVES `scoped_use_list`s (`error::{..}`,
//     `matcher::{..}`) — prefixes compose (`crate` + `error` + `Error`) to
//     five leaf facts, all re-exported.
//   - `mod error;` / `mod matcher;` are file-mod DECLARATIONS (no `body`
//     field — the definition lives in `error.rs`/`matcher.rs`), captured as
//     imports per §7.3 (feeding WP4's mod-tree); neither is `pub`, so
//     `is_reexport = false`, and neither is a glob.
// ============================================================================
const RG_PCRE2_LIB: &str = r#"
pub use pcre2::{is_jit_available, version};

pub use crate::{
    error::{Error, ErrorKind},
    matcher::{RegexCaptures, RegexMatcher, RegexMatcherBuilder},
};

mod error;
mod matcher;
"#;

#[test]
fn rust_real_world_nested_reexport_and_file_mod_declarations() {
    let imports = rust_imports(RG_PCRE2_LIB);
    assert_eq!(
        imports,
        vec![
            ("pcre2::is_jit_available".to_string(), false, true),
            ("pcre2::version".to_string(), false, true),
            ("crate::error::Error".to_string(), false, true),
            ("crate::error::ErrorKind".to_string(), false, true),
            ("crate::matcher::RegexCaptures".to_string(), false, true),
            ("crate::matcher::RegexMatcher".to_string(), false, true),
            (
                "crate::matcher::RegexMatcherBuilder".to_string(),
                false,
                true
            ),
            ("error".to_string(), false, false),
            ("matcher".to_string(), false, false),
        ]
    );
}

// ============================================================================
// Real-world fixture 4 — file-scope `#include`-analog: C is elsewhere; here,
// a glob import off a scoped path, the common `use module::Item::*;` idiom
// for bringing an enum's variants into scope unqualified.
// Provenance: benches/corpus/ripgrep/crates/cli/src/human.rs:45 (the `use`
// line only — the surrounding `impl`/`match` is dropped to keep the fixture
// to the construct under test; tree-sitter still parses the top-level
// `use_declaration` correctly from the truncated body).
// ============================================================================
const RG_HUMAN_GLOB: &str = "use self::ParseSizeErrorKind::*;\n";

#[test]
fn rust_real_world_glob_import_off_a_scoped_path() {
    let imports = rust_imports(RG_HUMAN_GLOB);
    assert_eq!(
        imports,
        vec![("self::ParseSizeErrorKind".to_string(), true, false)]
    );
}

// ============================================================================
// Structural / synthetic tests — constructs not found (or not cleanly
// isolable) in the wave-1 corpus.
// ============================================================================

#[test]
fn a_plain_use_declaration_is_one_import() {
    let imports = rust_imports("use std::collections::HashMap;\n");
    assert_eq!(
        imports,
        vec![("std::collections::HashMap".to_string(), false, false)]
    );
}

#[test]
fn use_as_clause_records_the_original_path_not_the_alias() {
    let imports = rust_imports("use std::io::Result as IoResult;\n");
    assert_eq!(imports, vec![("std::io::Result".to_string(), false, false)]);
}

#[test]
fn a_bare_top_level_glob_is_a_glob_import() {
    let imports = rust_imports("use super::*;\n");
    assert_eq!(imports, vec![("super".to_string(), true, false)]);
}

#[test]
fn crate_relative_use_is_not_reexported_by_default() {
    let imports = rust_imports("use crate::foo::Bar;\n");
    assert_eq!(imports, vec![("crate::foo::Bar".to_string(), false, false)]);
}

#[test]
fn mod_item_with_a_body_is_not_captured_as_a_file_mod_dependency() {
    // An inline `mod x { .. }` defines its contents right here; there is no
    // separate file for WP4's mod-tree to resolve, so it must NOT appear as
    // an import fact (only the *declaration* form, `mod x;`, does).
    let imports = rust_imports("mod inner { pub struct Widget; }\n");
    assert!(
        imports.is_empty(),
        "inline mod must not yield an import: {imports:?}"
    );
}

#[test]
fn pub_mod_declaration_is_a_reexported_file_mod_dependency() {
    let imports = rust_imports("pub mod widgets;\n");
    assert_eq!(imports, vec![("widgets".to_string(), false, true)]);
}

#[test]
fn imports_carry_the_use_declarations_line_span() {
    let facts = extract(std::path::Path::new("fixture.rs"), "\nuse std::fmt;\n");
    assert_eq!(facts.imports.len(), 1);
    assert_eq!(facts.imports[0].span, (2, 2));
}

// ============================================================================
// Abstractness facts (Martin A-metric input, §6.3/§8.2): trait vs
// struct/enum, counted across the whole file regardless of whether the type
// has an impl block (a type with zero methods still counts as declared).
// ============================================================================

#[test]
fn traits_count_as_abstract_and_structs_enums_as_concrete() {
    let src = r#"
        trait Shape {
            fn area(&self) -> f64;
        }
        struct Circle { radius: f64 }
        enum Kind { A, B }
    "#;
    let facts = extract(std::path::Path::new("fixture.rs"), src);
    assert_eq!(facts.abstract_types, 1, "one trait");
    assert_eq!(facts.concrete_types, 2, "one struct + one enum");
}

#[test]
fn a_file_with_no_type_declarations_reports_a_structural_zero() {
    let facts = extract(std::path::Path::new("fixture.rs"), "fn free_fn() {}\n");
    assert_eq!(facts.abstract_types, 0);
    assert_eq!(facts.concrete_types, 0);
}

// ============================================================================
// WP3 conformance gate (§7.2): every kind/field `rust.rs` references must
// still exist in the pinned `tree-sitter-rust` grammar it links against.
// ============================================================================

// ============================================================================
// Qualified-path facts (D68 recall gap): a dependency spelled only through a
// fully-qualified inline path (never a `use`) — WP3 previously walked only
// `use`/`mod`/`extern crate` statements, so `grep_index::Index` written
// straight into a type position (ripgrep's `crates/core/flags/hiargs.rs`,
// the exact case the S0.1 oracle found uncovered) was invisible. These
// facts are a SEPARATE `ImportDetail` variant, not a new field on `Rust` —
// keeping the pre-existing `rust_imports()` helper (and every test above
// that calls it) untouched, and letting `rust_resolve.rs` treat the two
// kinds asymmetrically (§ rust_resolve.rs, constraint: edges only, never
// the unresolved counters).
// ============================================================================

/// Pull qualified-path candidate strings out of every
/// `ImportDetail::RustQualifiedPath` fact — its own helper so the
/// pre-existing `rust_imports()` above never has to learn about the new
/// variant.
fn rust_qualified_paths(src: &str) -> Vec<String> {
    let facts = extract(std::path::Path::new("fixture.rs"), src);
    facts
        .imports
        .into_iter()
        .filter_map(|f| match f.detail {
            ImportDetail::RustQualifiedPath { path } => Some(path),
            _ => None,
        })
        .collect()
}

// Provenance: benches/corpus/ripgrep/crates/core/flags/hiargs.rs:936 —
// `grep_index::Index` appears only as this inline return-type path, never
// through a `use`, in a real repo the S0.1 oracle measured as uncovered.
#[test]
fn qualified_type_path_with_a_snake_case_leading_segment_is_a_dependency_candidate() {
    let paths = rust_qualified_paths("fn f() -> grep_index::Index { todo!() }\n");
    assert_eq!(paths, vec!["grep_index::Index".to_string()]);
}

#[test]
fn camel_case_leading_paths_yield_no_qualified_path_fact() {
    // `Ordering::Less` (match pattern), `Vec::new` (call), `Self::helper`
    // (call), `T::method` (call on a generic param) are type/variant/generic
    // paths, never dependencies — filtered by the snake_case-leading rule
    // with no type information needed. `std::cmp::Ordering` (the parameter's
    // type) is the one snake_case-leading path here, so it alone survives.
    let src = r#"
        fn f<T: Default>(x: std::cmp::Ordering) -> T {
            let _ = match x { Ordering::Less => 1, _ => 0 };
            let _v: Vec<i32> = Vec::new();
            let _s = Self::helper();
            T::method()
        }
    "#;
    let paths = rust_qualified_paths(src);
    assert_eq!(
        paths,
        vec!["std::cmp::Ordering".to_string()],
        "only the snake_case-leading std:: path should survive; \
         Ordering::Less/Vec::new/Self::helper/T::method must not: {paths:?}"
    );
}

#[test]
fn self_super_crate_prefixed_inline_paths_add_no_qualified_path_facts() {
    // These prefixes are already handled by the existing `use`-path logic
    // (§ rust_resolve.rs) — re-extracting them as qualified-path facts adds
    // nothing, so the extractor must skip them even outside any `use`.
    let src = "fn f() { let _ = crate::foo::Bar::default(); let _ = self::bar::Baz; }\n";
    let paths = rust_qualified_paths(src);
    assert!(
        paths.is_empty(),
        "crate::/self::-leading inline paths must yield no qualified-path fact: {paths:?}"
    );
}

#[test]
fn a_qualified_path_repeated_many_times_in_one_file_yields_one_fact() {
    let src = r#"
        fn a() -> grep_index::Index { todo!() }
        fn b() -> grep_index::Index { todo!() }
        fn c() -> grep_index::Index { todo!() }
    "#;
    let paths = rust_qualified_paths(src);
    assert_eq!(
        paths,
        vec!["grep_index::Index".to_string()],
        "the same qualified path repeated in one file must dedup to one fact: {paths:?}"
    );
}

#[test]
fn referenced_constructs_exist_in_the_linked_grammar() {
    let dead = crate::metrics::facts::dead_references(
        crate::lang::Lang::Rust,
        REFERENCED_KINDS,
        REFERENCED_FIELDS,
    );
    assert!(
        dead.is_empty(),
        "rust metrics extractor references {} construct(s) absent from the linked grammar: \
         {dead:?}",
        dead.len(),
    );
}
