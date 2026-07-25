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

/// Writes an ADDITIONAL `go.mod` at `dir` (root-relative, `/`-separated,
/// created if missing) inside an already-built fixture root — the
/// multi-module fixture builder. `dir` may be `""` only via `fixture_root`
/// itself; every sibling module here lives in a real subdirectory.
fn write_module(root: &tempfile::TempDir, dir: &str, module: &str) {
    let dir_path = root.path().join(dir);
    fs::create_dir_all(&dir_path).unwrap();
    fs::write(
        dir_path.join("go.mod"),
        format!("module {module}\n\ngo 1.22\n"),
    )
    .unwrap();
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
    // The imported package must EXIST in the scan: an edge is only emitted to
    // a package a file was actually seen in, so a fixture that imports a
    // package it never creates is testing an impossible repo.
    let facts = vec![
        go_file("pkg/a/a.go", &["example.com/app/pkg/b"]),
        go_file("pkg/b/b.go", &[]),
    ];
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
    let facts = vec![
        go_file("cmd/main.go", &["example.com/app"]),
        // The module's own root package, which the import names.
        go_file("root.go", &[]),
    ];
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
    let facts = vec![
        go_file("main.go", &["example.com/app/internal/x"]),
        go_file("internal/x/x.go", &[]),
    ];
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
        go_file("pkg/b/b.go", &[]),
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
    let facts = vec![
        go_file(
            "binding/binding.go",
            &["github.com/gin-gonic/gin/internal/json", "net/http"],
        ),
        go_file("internal/json/json.go", &[]),
    ];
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
    let facts = vec![
        FileFacts {
            file: abs,
            imports: vec![ImportFact {
                span: (1, 1),
                detail: crate::metrics::facts::ImportDetail::Go {
                    path: "example.com/app/pkg/b".to_string(),
                },
            }],
            ..FileFacts::default()
        },
        go_file("pkg/b/b.go", &[]),
    ];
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

// ============================================================================
// MULTI-MODULE FIXTURES — the recall fix under test. A repo with more than one
// `go.mod` (e.g. etcd's 13) must resolve an import naming a SIBLING module,
// not just the root one.
// ============================================================================

// ----------------------------------------------------------------------------
// 1. Two in-repo modules: an import in one resolves into the other's tree.
// ----------------------------------------------------------------------------
#[test]
fn import_of_a_sibling_in_repo_module_resolves_to_an_edge() {
    let root = fixture_root("example.com/svc");
    write_module(&root, "lib", "example.com/lib");
    let facts = vec![
        go_file("api/a.go", &["example.com/lib/util"]),
        // Populates the package-dir index so the resolver can confirm
        // `lib/util` is a real, scanned package and not a guess.
        go_file("lib/util/u.go", &[]),
    ];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "api".to_string(),
            to: "lib/util".to_string(),
        }]
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// ----------------------------------------------------------------------------
// 2. Longest-prefix wins. The root module's path is a textual, segment-boundary
// prefix of the sibling `client` module's path — `example.com/m/client/pkg`
// matches BOTH `example.com/m` (root) and `example.com/m/client` (in
// `svcclient/`, a directory name that does NOT mirror the path segment "client"
// on purpose). Only the correct, longest-match resolution lands on a directory
// the facts actually contain (`svcclient/pkg`); the wrong, root-first match
// would compute `client/pkg`, a directory nothing in this fixture ever creates.
// A resolver that doesn't prefer the longer module would misclassify this as
// `unresolved_unknown` instead of producing the edge asserted here.
// ----------------------------------------------------------------------------
#[test]
fn longest_matching_module_prefix_wins_over_a_shorter_ancestor_path() {
    let root = fixture_root("example.com/m");
    write_module(&root, "svcclient", "example.com/m/client");
    let facts = vec![
        go_file("cmd/main.go", &["example.com/m/client/pkg"]),
        go_file("svcclient/pkg/p.go", &[]),
    ];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "cmd".to_string(),
            to: "svcclient/pkg".to_string(),
        }]
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// ----------------------------------------------------------------------------
// 3. A version-suffixed module (`api/go.mod` declares `.../api/v3`, living in
// `api/`) is reachable through its own suffix, not by doing arithmetic on it.
// Same discriminating shape as fixture 2: the root module's path is ALSO a
// segment-boundary prefix of this import, and would (wrongly) compute
// `api/v3/etcdserverpb` if it won — a directory this fixture never creates.
// ----------------------------------------------------------------------------
#[test]
fn version_suffixed_module_resolves_by_its_declared_path_not_arithmetic() {
    let root = fixture_root("example.com/m");
    write_module(&root, "api", "example.com/m/api/v3");
    let facts = vec![
        go_file("cmd/main.go", &["example.com/m/api/v3/etcdserverpb"]),
        go_file("api/etcdserverpb/x.go", &[]),
    ];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "cmd".to_string(),
            to: "api/etcdserverpb".to_string(),
        }]
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// ----------------------------------------------------------------------------
// 4. A genuinely external import (no in-repo module names it) stays external
// even once the repo has multiple in-repo modules to check against.
// ----------------------------------------------------------------------------
#[test]
fn external_import_stays_external_in_a_multi_module_repo() {
    let root = fixture_root("example.com/svc");
    write_module(&root, "lib", "example.com/lib");
    let facts = vec![go_file("api/a.go", &["github.com/spf13/cobra"])];
    let out = resolve(&facts, root.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 1);
    assert_eq!(out.unresolved_unknown, 0);
}

// ----------------------------------------------------------------------------
// 5. An import naming an in-repo module, whose target directory the facts
// never contain, is the resolver's OWN error term (`unresolved_unknown`) — not
// `external`. `external` is reserved for imports matching NO in-repo module at
// all (§ ResolveOutput's own doc: scope decision vs. resolver error term).
// ----------------------------------------------------------------------------
#[test]
fn in_repo_module_import_with_no_matching_directory_is_unknown_not_external() {
    let root = fixture_root("example.com/svc");
    write_module(&root, "lib", "example.com/lib");
    let facts = vec![go_file("api/a.go", &["example.com/lib/missing"])];
    let out = resolve(&facts, root.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(
        out.unresolved_unknown, 1,
        "in-repo module match with no real target dir is the resolver's own error term"
    );
}

// ----------------------------------------------------------------------------
// 6. No self-edge in a multi-module repo either — the D54 rule doesn't become
// module-scoped just because there's more than one module now.
// ----------------------------------------------------------------------------
#[test]
fn no_self_edge_in_a_multi_module_repo() {
    let root = fixture_root("example.com/svc");
    write_module(&root, "lib", "example.com/lib");
    let facts = vec![go_file("lib/util/u_test.go", &["example.com/lib/util"])];
    let out = resolve(&facts, root.path());
    assert!(
        out.edges.is_empty(),
        "self-edge must not be emitted: {:?}",
        out.edges
    );
}

// ----------------------------------------------------------------------------
// 7. A `vendor/` copy of a module's `go.mod` must never be discovered as an
// in-repo module: it must not shadow the real module of the same name, and it
// must not make an otherwise-external import resolve.
// ----------------------------------------------------------------------------
#[test]
fn vendored_go_mod_is_not_treated_as_an_in_repo_module() {
    let root = fixture_root("example.com/svc");
    write_module(&root, "lib", "example.com/lib");
    // A vendored copy of `lib`, physically present under vendor/, declaring
    // the identical module path. Discovery must skip it entirely.
    write_module(&root, "vendor/example.com/lib", "example.com/lib");
    let facts = vec![
        go_file("api/a.go", &["example.com/lib/util"]),
        go_file("lib/util/u.go", &[]),
        // The vendor copy's own file, for realism — must not itself become a
        // usable target either.
        go_file("vendor/example.com/lib/util/u.go", &[]),
    ];
    let out = resolve(&facts, root.path());
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "api".to_string(),
            to: "lib/util".to_string(),
        }],
        "must resolve to the REAL lib/util, never the vendor copy"
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// ----------------------------------------------------------------------------
// 8. Regression guard: a single-module repo must behave EXACTLY as before —
// including the pre-fix quirk that a matched import gets an edge with no
// check that the target directory holds any scanned file (D58's gin/cobra
// numbers are calibrated against that exact behavior; the multi-module
// existence check must not retroactively apply here).
// ----------------------------------------------------------------------------
#[test]
fn an_unscanned_target_package_is_unknown_in_a_single_module_repo_too() {
    let root = fixture_root("example.com/app");
    // ONE rule for every Go repo, whatever its module count: an in-repo module
    // prefix that lands on a package the scan never saw is the resolver's own
    // error term. Emitting the edge anyway would invent a graph node with
    // afferent coupling and no files behind it. A repo must not change
    // resolution semantics the moment it gains a second go.mod.
    let facts = vec![go_file("cmd/main.go", &["example.com/app"])];
    let out = resolve(&facts, root.path());
    assert!(out.edges.is_empty(), "edges: {:?}", out.edges);
    assert_eq!(out.unresolved_unknown, 1);
    assert_eq!(out.unresolved_external, 0);
}
