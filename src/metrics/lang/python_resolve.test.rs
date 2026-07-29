use super::*;
use crate::metrics::facts::{FileFacts, ImportDetail, ImportFact};
use std::fs;
use std::path::{Path, PathBuf};

/// Creates an empty file at `dir.join(rel)`, making parent directories as
/// needed. The resolver itself never touches the filesystem for Python (its
/// whole roots/packages picture is derivable from the `FileFacts` path list
/// alone — no `go.mod`/`Cargo.toml`-style manifest exists for Python
/// resolution, per spec §8.2), but building a real tempdir tree keeps the
/// fixtures honest: what a reviewer sees on disk is exactly what the oracle
/// hand-derivation is reading.
fn touch(dir: &Path, rel: &str) {
    let full = dir.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(full, "").unwrap();
}

fn import(level: u32, module: Option<&str>, is_star: bool) -> ImportFact {
    ImportFact {
        span: (1, 1),
        detail: ImportDetail::Python {
            level,
            module: module.map(str::to_string),
            is_star,
        },
    }
}

fn file_with(path: &str, imports: Vec<ImportFact>) -> FileFacts {
    FileFacts {
        file: PathBuf::from(path),
        imports,
        ..FileFacts::default()
    }
}

fn edges(out: &ResolveOutput) -> Vec<(String, String)> {
    out.edges
        .iter()
        .map(|e| (e.from.clone(), e.to.clone()))
        .collect()
}

// --- Absolute imports: longest-prefix match against discovered roots -------

#[test]
fn absolute_import_resolves_through_src_layout_to_nested_submodule() {
    let dir = tempfile::TempDir::new().unwrap();
    let tree = [
        "src/pkg/__init__.py",
        "src/pkg/sub/__init__.py",
        "src/pkg/sub/mod.py",
        "src/pkg/sub/other.py",
    ];
    for f in tree {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("src/pkg/__init__.py", vec![]),
        file_with("src/pkg/sub/__init__.py", vec![]),
        file_with(
            "src/pkg/sub/mod.py",
            vec![import(0, Some("pkg.sub.other"), false)],
        ),
        file_with("src/pkg/sub/other.py", vec![]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![(
            "src/pkg/sub/mod.py".to_string(),
            "src/pkg/sub/other.py".to_string()
        )]
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn absolute_import_of_package_resolves_to_its_init_file() {
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["src/pkg/__init__.py", "src/pkg/mod.py", "src/consumer.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("src/pkg/__init__.py", vec![]),
        file_with("src/pkg/mod.py", vec![]),
        file_with("src/consumer.py", vec![import(0, Some("pkg"), false)]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![(
            "src/consumer.py".to_string(),
            "src/pkg/__init__.py".to_string()
        )]
    );
}

#[test]
fn namespace_package_with_no_init_resolves_by_directory_fallback() {
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["nspkg/mod_a.py", "consumer.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("nspkg/mod_a.py", vec![]),
        file_with("consumer.py", vec![import(0, Some("nspkg"), false)]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![("consumer.py".to_string(), "nspkg".to_string())]
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn absolute_import_outside_the_repo_is_external_not_unknown() {
    let dir = tempfile::TempDir::new().unwrap();
    touch(dir.path(), "consumer.py");
    let facts = vec![file_with(
        "consumer.py",
        vec![
            import(0, Some("os"), false),
            import(0, Some("numpy.random"), false),
        ],
    )];
    let out = resolve(&facts, dir.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 2);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn absolute_import_of_a_missing_submodule_of_a_real_package_is_unknown_not_external() {
    // "pkg" genuinely exists in-repo (claims the first component), but the
    // deeper submodule does not — this is the resolver's own error term, not
    // a scope decision, so it must NOT be counted the same as `os`/`numpy`.
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["pkg/__init__.py", "pkg/real.py", "consumer.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("pkg/__init__.py", vec![]),
        file_with("pkg/real.py", vec![]),
        file_with("consumer.py", vec![import(0, Some("pkg.missing"), false)]),
    ];
    let out = resolve(&facts, dir.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 1);
}

// --- Relative imports: mechanical from package position + level ------------

#[test]
fn relative_import_level_two_climbs_one_package_from_a_known_position() {
    // `from ..pkg import x` inside top/mid/leaf.py: level=2 (two leading
    // dots — the raw dot count, matching `ImportDetail::Python::level`
    // exactly). dir(leaf.py) = ["top","mid"]; climb = level-1 = 1 component,
    // landing on ["top"]; target = top/pkg -> its __init__.py.
    let dir = tempfile::TempDir::new().unwrap();
    for f in [
        "top/__init__.py",
        "top/mid/__init__.py",
        "top/mid/leaf.py",
        "top/pkg/__init__.py",
    ] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("top/__init__.py", vec![]),
        file_with("top/mid/__init__.py", vec![]),
        file_with("top/mid/leaf.py", vec![import(2, Some("pkg"), false)]),
        file_with("top/pkg/__init__.py", vec![]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![(
            "top/mid/leaf.py".to_string(),
            "top/pkg/__init__.py".to_string()
        )]
    );
}

#[test]
fn relative_import_level_one_stays_in_the_current_package_no_climb() {
    // `from . import sibling` from top/mid/leaf.py (level=1, module=None):
    // no climb, target dir is leaf.py's own containing package (top/mid),
    // which — with no explicit module name to distinguish a submodule from
    // an __init__-level re-export (§8.2 underspecification, see report) —
    // resolves to that package's own __init__.py.
    let dir = tempfile::TempDir::new().unwrap();
    for f in [
        "top/mid/__init__.py",
        "top/mid/leaf.py",
        "top/mid/sibling.py",
    ] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("top/mid/__init__.py", vec![]),
        file_with("top/mid/leaf.py", vec![import(1, None, false)]),
        file_with("top/mid/sibling.py", vec![]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![(
            "top/mid/leaf.py".to_string(),
            "top/mid/__init__.py".to_string()
        )]
    );
}

#[test]
fn relative_import_from_a_package_init_to_its_own_names_yields_no_self_edge() {
    // `from . import sibling` inside pkg/__init__.py itself: level=1,
    // module=None, so the target directory is dir(pkg/__init__.py) = "pkg",
    // whose __init__.py IS the importing file. File-granularity resolution
    // cannot distinguish "sibling is a submodule" from "sibling is a name
    // bound inside __init__.py" without the imported-name list (not carried by
    // `ImportDetail::Python`) — a real §8.2 gap. Rather than emit the resulting
    // self-edge, the resolver drops it (D54: a file coupling to itself is not
    // coupling, and the graph engine drops self-edges regardless). This is the
    // precision fix that took flask from 0.979 to 1.000 against the oracle.
    let dir = tempfile::TempDir::new().unwrap();
    touch(dir.path(), "pkg/__init__.py");
    let facts = vec![file_with("pkg/__init__.py", vec![import(1, None, false)])];
    let out = resolve(&facts, dir.path());
    assert!(
        edges(&out).is_empty(),
        "self-edge must be dropped: {:?}",
        edges(&out)
    );
}

#[test]
fn relative_import_climbing_beyond_the_top_level_package_is_unknown() {
    // top/mid/leaf.py has only two package levels above it; a level-4 import
    // (climb = 3) asks to climb past the top of the tree.
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["top/__init__.py", "top/mid/__init__.py", "top/mid/leaf.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("top/__init__.py", vec![]),
        file_with("top/mid/__init__.py", vec![]),
        file_with(
            "top/mid/leaf.py",
            vec![import(4, Some("unreachable"), false)],
        ),
    ];
    let out = resolve(&facts, dir.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_unknown, 1);
    assert_eq!(out.unresolved_external, 0);
}

#[test]
fn relative_import_to_a_nonexistent_sibling_module_is_unknown_never_external() {
    // Relative imports are intra-repo by construction — a relative import
    // that fails to resolve is always the resolver's own error term, never
    // treated as "outside the scanned root".
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["top/__init__.py", "top/leaf.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("top/__init__.py", vec![]),
        file_with(
            "top/leaf.py",
            vec![import(1, Some("does_not_exist"), false)],
        ),
    ];
    let out = resolve(&facts, dir.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_unknown, 1);
    assert_eq!(out.unresolved_external, 0);
}

#[test]
fn star_import_resolves_the_same_target_as_a_named_import() {
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["pkg/__init__.py", "pkg/sub.py", "consumer.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("pkg/__init__.py", vec![]),
        file_with("pkg/sub.py", vec![]),
        file_with("consumer.py", vec![import(0, Some("pkg.sub"), true)]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![("consumer.py".to_string(), "pkg/sub.py".to_string())]
    );
}

#[test]
fn absolute_import_resolves_through_a_root_discovered_by_climbing_an_init_only_package() {
    // "lib" is neither the scan root nor "src/" — the ONLY way it becomes a
    // search root is the climbing walk up "lib/emptypkg"'s OWN `__init__.py`
    // chain (`emptypkg` has no sibling module, just the init file, so a
    // filter bug that mis-scopes "is this dir a package" can't hide behind a
    // sibling module file coincidentally landing in the same directory).
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["lib/emptypkg/__init__.py", "consumer.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("lib/emptypkg/__init__.py", vec![]),
        file_with("consumer.py", vec![import(0, Some("emptypkg"), false)]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![(
            "consumer.py".to_string(),
            "lib/emptypkg/__init__.py".to_string()
        )]
    );
    assert_eq!(out.unresolved_external, 0);
}

#[test]
fn absolute_import_under_a_pure_src_layout_with_no_package_chain_still_resolves() {
    // Every file lives under "src/", but there is no `__init__.py` anywhere,
    // so the climbing walk contributes nothing — this exercises the
    // EXPLICIT "add src/ as a root when present" rule on its own, not masked
    // by climbing discovering the same root through a package chain.
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["src/util.py", "src/main.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("src/util.py", vec![]),
        file_with("src/main.py", vec![import(0, Some("util"), false)]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![("src/main.py".to_string(), "src/util.py".to_string())]
    );
    assert_eq!(out.unresolved_external, 0);
}

#[test]
fn relative_import_climbing_exactly_to_the_scan_root_still_resolves() {
    // dir("top/mid/leaf.py") has exactly 2 components; a level-3 import
    // climbs exactly 2 (climb == dir.len()), landing precisely AT the scan
    // root rather than past it. That boundary must still resolve — only a
    // climb that OVERSHOOTS the root (climb > dir.len()) is
    // `unresolved_unknown`.
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["top/mid/leaf.py", "rootmod.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("rootmod.py", vec![]),
        file_with("top/mid/leaf.py", vec![import(3, Some("rootmod"), false)]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![("top/mid/leaf.py".to_string(), "rootmod.py".to_string())]
    );
    assert_eq!(out.unresolved_unknown, 0);
}

// --- Aggregate / non-resolution invariants ----------------------------------

#[test]
fn a_file_with_no_imports_yields_nothing() {
    let dir = tempfile::TempDir::new().unwrap();
    touch(dir.path(), "lonely.py");
    let facts = vec![file_with("lonely.py", vec![])];
    let out = resolve(&facts, dir.path());
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn multiple_imports_in_one_file_each_produce_their_own_outcome() {
    let dir = tempfile::TempDir::new().unwrap();
    for f in ["pkg/__init__.py", "pkg/real.py", "consumer.py"] {
        touch(dir.path(), f);
    }
    let facts = vec![
        file_with("pkg/__init__.py", vec![]),
        file_with("pkg/real.py", vec![]),
        file_with(
            "consumer.py",
            vec![
                import(0, Some("pkg.real"), false),
                import(0, Some("os"), false),
                import(0, Some("pkg.missing"), false),
            ],
        ),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![("consumer.py".to_string(), "pkg/real.py".to_string())]
    );
    assert_eq!(out.unresolved_external, 1);
    assert_eq!(out.unresolved_unknown, 1);
}

// ============================================================================
// Regression: production sources feed ABSOLUTE file paths, whose components
// would otherwise fold the whole `/abs/repo` prefix into the module index and
// every `to`, while `from` kept a leading slash — the same file spelled two
// ways, invisible across WP7's root-relative layers (§4.2). Both endpoints must
// come out root-relative.
// ============================================================================
#[test]
fn absolute_file_paths_yield_root_relative_edges() {
    let root = PathBuf::from("/proj/repo");
    let facts = vec![
        FileFacts {
            file: root.join("pkg/a.py"),
            imports: vec![import(1, Some("b"), false)], // from . import b (relative)
            ..FileFacts::default()
        },
        FileFacts {
            file: root.join("pkg/b.py"),
            ..FileFacts::default()
        },
        FileFacts {
            file: root.join("pkg/__init__.py"),
            ..FileFacts::default()
        },
    ];
    let out = resolve(&facts, &root);
    assert_eq!(
        edges(&out),
        vec![("pkg/a.py".to_string(), "pkg/b.py".to_string())],
        "absolute inputs must produce root-relative endpoints"
    );
}

// ============================================================================
// Precision (S0.1-driven, D54): `from . import x` inside a package's own
// __init__.py resolves the package to that same file. That self-edge is not
// coupling and the graph engine drops it — the resolver must not emit it. This
// took flask from 0.979 to 1.000 precision.
// ============================================================================
#[test]
fn a_package_init_importing_from_itself_emits_no_self_edge() {
    let root = PathBuf::from("/proj/repo");
    let facts = vec![
        FileFacts {
            file: root.join("pkg/__init__.py"),
            imports: vec![import(1, None, false)], // `from . import x`
            ..FileFacts::default()
        },
        FileFacts {
            file: root.join("pkg/x.py"),
            ..FileFacts::default()
        },
    ];
    let out = resolve(&facts, &root);
    assert!(
        out.edges.iter().all(|e| e.from != e.to),
        "no self-edge may be emitted: {:?}",
        out.edges
    );
}

/// Two discovered roots both providing a top-level package of the SAME name is
/// genuinely ambiguous: which one an `import foo.thing` reaches depends on
/// `sys.path` ordering, which no buildless resolver can know. Picking the
/// longest root silently sent the edge to a TEST FIXTURE copy
/// (`tests/fixtures/foo/`) instead of the real top-level `foo/` — a false edge
/// that redirects a real dependency into fixture code, reported with full
/// confidence. C already refuses this exact shape (two `util.h` for one
/// `#include "util.h"` counts unknown); Python must too. "What cannot be
/// resolved without a build is counted, never guessed."
#[test]
fn two_roots_claiming_one_package_is_unknown_not_a_guessed_edge() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "foo/__init__.py",
        "foo/thing.py",
        "tests/fixtures/foo/__init__.py",
        "tests/fixtures/foo/thing.py",
        "app/__init__.py",
        "app/main.py",
    ] {
        touch(dir.path(), rel);
    }
    let facts = vec![
        file_with("app/main.py", vec![import(0, Some("foo.thing"), false)]),
        file_with("foo/__init__.py", vec![]),
        file_with("foo/thing.py", vec![]),
        file_with("tests/fixtures/foo/__init__.py", vec![]),
        file_with("tests/fixtures/foo/thing.py", vec![]),
        file_with("app/__init__.py", vec![]),
    ];
    let out = resolve(&facts, dir.path());
    assert!(
        edges(&out).is_empty(),
        "ambiguous import must not become a guessed edge: {:?}",
        edges(&out)
    );
    assert_eq!(out.unresolved_unknown, 1, "counted as the error term");
    assert_eq!(out.unresolved_external, 0, "it is in-repo, not external");
}

/// The unambiguous case must keep resolving: one root claiming the package is
/// a real answer, not a coin flip, and a src-layout root deeper than the scan
/// root is still the ONLY claimant.
#[test]
fn a_single_claiming_root_still_resolves_including_src_layout() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "projects/foo/src/foo/__init__.py",
        "projects/foo/src/foo/thing.py",
        "projects/bar/src/bar/__init__.py",
        "projects/bar/src/bar/main.py",
    ] {
        touch(dir.path(), rel);
    }
    let facts = vec![
        file_with(
            "projects/bar/src/bar/main.py",
            vec![import(0, Some("foo.thing"), false)],
        ),
        file_with("projects/foo/src/foo/__init__.py", vec![]),
        file_with("projects/foo/src/foo/thing.py", vec![]),
        file_with("projects/bar/src/bar/__init__.py", vec![]),
    ];
    let out = resolve(&facts, dir.path());
    assert_eq!(
        edges(&out),
        vec![(
            "projects/bar/src/bar/main.py".to_string(),
            "projects/foo/src/foo/thing.py".to_string()
        )]
    );
    assert_eq!(out.unresolved_unknown, 0);
}
