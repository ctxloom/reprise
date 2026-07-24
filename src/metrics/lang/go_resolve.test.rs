use super::*;
use crate::metrics::facts::ImportDetail;
use std::fs;

/// Writes `go.mod` with the given module path into a fresh tempdir and
/// returns the dir so its lifetime outlives the call to `resolve`.
fn fixture_root(module: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("go.mod"),
        format!("module {module}\n\ngo 1.22\n"),
    )
    .unwrap();
    tmp
}

fn go_file(path: &str, imports: &[&str]) -> FileFacts {
    FileFacts {
        file: std::path::PathBuf::from(path),
        imports: imports
            .iter()
            .map(|p| ImportFact {
                span: (1, 1),
                detail: ImportDetail::Go {
                    path: (*p).to_string(),
                },
            })
            .collect(),
        ..FileFacts::default()
    }
}

use crate::metrics::facts::{FileFacts, ImportFact};

// ============================================================================
// Fixture 1 — import under the module path resolves to a package-dir edge.
// Oracle: module `example.com/app`; file `pkg/a/a.go` imports
// `example.com/app/pkg/b` -> the importing file's package dir `pkg/a` gets an
// edge to `pkg/b` (native granularity is the package directory, §4.2).
// ============================================================================
#[test]
fn import_under_module_path_resolves_to_package_dir_edge() {
    let root = fixture_root("example.com/app");
    let facts = vec![go_file("pkg/a/a.go", &["example.com/app/pkg/b"])];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "pkg/a".to_string(),
            to: "pkg/b".to_string(),
        }]
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// ============================================================================
// Precision-critical fixture — an import outside the module path is external,
// never guessed at, never given an edge.
// ============================================================================
#[test]
fn import_outside_module_path_is_external_with_no_edge() {
    let root = fixture_root("example.com/app");
    let facts = vec![go_file("pkg/a/a.go", &["github.com/spf13/pflag", "fmt"])];
    let out = resolve(&facts, root.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 2);
    assert_eq!(out.unresolved_unknown, 0);
}

// ============================================================================
// Importing exactly the module's root package (no suffix) resolves to the
// scan root directory itself, represented as "".
// ============================================================================
#[test]
fn import_of_the_module_root_package_resolves_to_the_root_directory() {
    let root = fixture_root("example.com/app");
    let facts = vec![go_file("cmd/main.go", &["example.com/app"])];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "cmd".to_string(),
            to: String::new(),
        }]
    );
}

// ============================================================================
// A file directly at the scan root (no parent dir) has package dir "".
// ============================================================================
#[test]
fn file_at_scan_root_has_the_empty_string_package_dir() {
    let root = fixture_root("example.com/app");
    let facts = vec![go_file("main.go", &["example.com/app/internal/x"])];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: String::new(),
            to: "internal/x".to_string(),
        }]
    );
}

// ============================================================================
// A module whose path is a PREFIX of another module's path (not a path
// segment prefix) must not falsely resolve — "example.com/app2" is not
// "under" "example.com/app" even though the string starts with it.
// ============================================================================
#[test]
fn a_module_path_string_prefix_that_is_not_a_path_segment_prefix_is_external() {
    let root = fixture_root("example.com/app");
    let facts = vec![go_file("a.go", &["example.com/app2/pkg"])];
    let out = resolve(&facts, root.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 1);
}

// ============================================================================
// Multiple files in the same package directory each contribute their own
// edges — the resolver doesn't dedupe (the graph engine's Ca/Ce dedupes by
// distinct node, per graph.rs's own doc comment).
// ============================================================================
#[test]
fn multiple_files_in_one_package_each_emit_their_own_edge() {
    let root = fixture_root("example.com/app");
    let facts = vec![
        go_file("pkg/a/a.go", &["example.com/app/pkg/b"]),
        go_file("pkg/a/a2.go", &["example.com/app/pkg/b"]),
    ];
    let out = resolve(&facts, root.path());
    assert_eq!(out.edges.len(), 2);
}

// ============================================================================
// Missing go.mod: resolution cannot proceed at all (we don't know the module
// path, so we cannot tell in-repo from external) — every import is the
// resolver's own error term, `unresolved_unknown`, never a silent zero.
// ============================================================================
#[test]
fn missing_go_mod_reports_every_import_as_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let facts = vec![go_file("a.go", &["fmt", "example.com/app/pkg/b"])];
    let out = resolve(&facts, tmp.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_unknown, 2);
    assert_eq!(out.unresolved_external, 0);
}

// ============================================================================
// Real-world fixture — gin's actual go.mod module path and a same-repo
// import, hand-derived.
// Provenance: benches/corpus/gin/go.mod:1, benches/corpus/gin/binding/binding.go
// (imports `github.com/gin-gonic/gin/internal/json`, resolving to
// `internal/json` inside the `binding` package dir).
// ============================================================================
#[test]
fn real_world_gin_internal_import_resolves_under_the_module_path() {
    let root = fixture_root("github.com/gin-gonic/gin");
    let facts = vec![go_file(
        "binding/binding.go",
        &["github.com/gin-gonic/gin/internal/json", "net/http"],
    )];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "binding".to_string(),
            to: "internal/json".to_string(),
        }]
    );
    assert_eq!(out.unresolved_external, 1, "net/http is stdlib, external");
}

// ============================================================================
// Regression — production sources hand out ABSOLUTE file paths
// (`root.join(rel)`), and `from` must still be root-relative so it interns to
// the same graph node as a `to` endpoint naming the same directory. The
// earlier `dir_of` took `file.parent()` without stripping root, so an absolute
// input produced an absolute `from` against a relative `to` — internally
// inconsistent edges that read as 0% precision against the go-list oracle.
// Oracle: this is the exact shape `FsSource`/`GitSource` feed the resolver.
// ============================================================================
#[test]
fn absolute_file_paths_still_yield_root_relative_package_dirs() {
    let root = fixture_root("example.com/app");
    let abs = root.path().join("pkg/a/a.go");
    let facts = vec![FileFacts {
        file: abs,
        imports: vec![ImportFact {
            span: (1, 1),
            detail: crate::metrics::facts::ImportDetail::Go {
                path: "example.com/app/pkg/b".to_string(),
            },
        }],
        ..FileFacts::default()
    }];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "pkg/a".to_string(),
            to: "pkg/b".to_string(),
        }],
        "absolute input must produce a root-relative `from`, matching `to`"
    );
}

// ============================================================================
// Precision (S0.1-driven): a `testdata` directory is not a Go package. A file
// inside one emits no edges, and an import landing in one is not a dependency.
// Oracle: `go list ./...` excludes testdata entirely; matching it is what took
// gin from 0.73 to 0.92 precision.
// ============================================================================
#[test]
fn testdata_directories_are_not_packages_on_either_endpoint() {
    let root = fixture_root("example.com/app");
    let facts = vec![
        // A real package importing a testdata dir: no edge (target not a package).
        go_file("pkg/a/a.go", &["example.com/app/testdata/fix"]),
        // A file INSIDE testdata importing a real package: no edge (source not a package).
        go_file("testdata/fix/f.go", &["example.com/app/pkg/a"]),
    ];
    let out = resolve(&facts, root.path());
    assert!(
        out.edges.is_empty(),
        "testdata is never a package edge: {:?}",
        out.edges
    );
}

// ============================================================================
// Precision (S0.1-driven): a package coupling to itself is not coupling (D54).
// Go's external-test-package idiom (`package doc_test` in `doc/` importing
// `doc`) produces this shape; the resolver must not emit the self-edge, which
// is what took cobra to 1.00 precision.
// ============================================================================
#[test]
fn a_package_importing_itself_emits_no_self_edge() {
    let root = fixture_root("example.com/app");
    let facts = vec![go_file("doc/doc_test.go", &["example.com/app/doc"])];
    let out = resolve(&facts, root.path());
    assert!(
        out.edges.is_empty(),
        "self-edge must not be emitted: {:?}",
        out.edges
    );
}
