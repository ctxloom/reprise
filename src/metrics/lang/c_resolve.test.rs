use super::*;
use crate::metrics::facts::{CInclude, ImportDetail, ImportFact};

fn c_file(path: &str, includes: &[CInclude]) -> FileFacts {
    FileFacts {
        file: std::path::PathBuf::from(path),
        imports: includes
            .iter()
            .cloned()
            .map(|form| ImportFact {
                span: (1, 1),
                detail: ImportDetail::C { form },
            })
            .collect(),
        ..FileFacts::default()
    }
}

fn quoted(s: &str) -> CInclude {
    CInclude::Quoted(s.to_string())
}
fn system(s: &str) -> CInclude {
    CInclude::System(s.to_string())
}

// ============================================================================
// Precision-critical fixture — a quoted include resolves relative to the
// including file's own directory first (the `#include "..."` rule), before
// any suffix search.
// ============================================================================
#[test]
fn quoted_include_resolves_relative_to_the_including_files_directory() {
    let facts = vec![
        c_file("src/server.c", &[quoted("util.h")]),
        c_file("src/util.h", &[]),
    ];
    let out = resolve(&facts, Path::new("."));
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "src/server.c".to_string(),
            to: "src/util.h".to_string(),
        }]
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// ============================================================================
// A quoted include with a `../` segment resolves relative to the including
// file's directory, walking up as the include string says.
// ============================================================================
#[test]
fn quoted_include_with_parent_segment_resolves_relative_to_including_dir() {
    let facts = vec![
        c_file("src/net/conn.c", &[quoted("../util.h")]),
        c_file("src/util.h", &[]),
    ];
    let out = resolve(&facts, Path::new("."));
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "src/net/conn.c".to_string(),
            to: "src/util.h".to_string(),
        }]
    );
}

// ============================================================================
// Precision-critical fixture — a quoted include that does NOT sit next to
// the including file, but has a UNIQUE path-suffix match elsewhere in the
// repo, resolves via the suffix fallback.
// ============================================================================
#[test]
fn quoted_include_falls_back_to_a_unique_suffix_match() {
    let facts = vec![
        c_file("src/server.c", &[quoted("deps/hiredis/hiredis.h")]),
        c_file("deps/hiredis/hiredis.h", &[]),
    ];
    let out = resolve(&facts, Path::new("."));
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "src/server.c".to_string(),
            to: "deps/hiredis/hiredis.h".to_string(),
        }]
    );
}

// ============================================================================
// Precision-critical fixture — an AMBIGUOUS suffix match (two in-repo
// headers both end in `foo/bar.h`) must NEVER be guessed. It is
// `unresolved_unknown`, not a coin-flip edge.
// ============================================================================
#[test]
fn quoted_include_with_ambiguous_suffix_match_is_unresolved_unknown_never_guessed() {
    let facts = vec![
        c_file("a.c", &[quoted("foo/bar.h")]),
        c_file("one/foo/bar.h", &[]),
        c_file("two/foo/bar.h", &[]),
    ];
    let out = resolve(&facts, Path::new("."));
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_unknown, 1);
    assert_eq!(out.unresolved_external, 0);
}

// ============================================================================
// A quoted include with zero matches anywhere (relative or suffix) is
// external, not unknown — a system/third-party header the repo doesn't ship.
// ============================================================================
#[test]
fn quoted_include_with_zero_matches_is_external() {
    let facts = vec![c_file("src/server.c", &[quoted("openssl/ssl.h")])];
    let out = resolve(&facts, Path::new("."));
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 1);
    assert_eq!(out.unresolved_unknown, 0);
}

// ============================================================================
// System (`<...>`) includes are external by default — a real stdlib header
// with no in-repo copy.
// ============================================================================
#[test]
fn system_include_with_no_in_repo_copy_is_external() {
    let facts = vec![c_file("src/server.c", &[system("stdio.h")])];
    let out = resolve(&facts, Path::new("."));
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_external, 1);
}

// ============================================================================
// A system include resolves ONLY when it has a unique in-repo suffix match —
// the "`-I`-as-angle-bracket" idiom some projects use for their own headers.
// ============================================================================
#[test]
fn system_include_with_a_unique_in_repo_suffix_match_resolves() {
    let facts = vec![
        c_file("src/main.c", &[system("hiredis/hiredis.h")]),
        c_file("deps/hiredis/hiredis.h", &[]),
    ];
    let out = resolve(&facts, Path::new("."));
    assert_eq!(
        out.edges,
        vec![ResolvedEdge {
            from: "src/main.c".to_string(),
            to: "deps/hiredis/hiredis.h".to_string(),
        }]
    );
}

// ============================================================================
// Precision-critical fixture — a computed include (macro-built path) is the
// declared error term: always `unresolved_unknown`, never resolved, never
// treated as external (buildless means no `-I` list to evaluate it against).
// ============================================================================
#[test]
fn computed_include_is_always_unresolved_unknown() {
    let facts = vec![c_file("src/server.c", &[CInclude::Computed])];
    let out = resolve(&facts, Path::new("."));
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_unknown, 1);
    assert_eq!(out.unresolved_external, 0);
}

// ============================================================================
// A file with multiple includes of different kinds contributes one entry per
// include, independently classified.
// ============================================================================
#[test]
fn one_file_can_contribute_edges_and_external_and_unknown_at_once() {
    let facts = vec![
        c_file(
            "src/server.c",
            &[quoted("util.h"), system("stdio.h"), CInclude::Computed],
        ),
        c_file("src/util.h", &[]),
    ];
    let out = resolve(&facts, Path::new("."));
    assert_eq!(out.edges.len(), 1);
    assert_eq!(out.unresolved_external, 1);
    assert_eq!(out.unresolved_unknown, 1);
}

// ============================================================================
// Real-world fixture — redis's server.c include block, hand-derived against
// a minimal in-repo index modelled on the real tree.
// Provenance: benches/corpus/redis/src/server.c:15-16.
// Oracle: both `"server.h"` and `"monotonic.h"` sit in the SAME directory as
// server.c, so both resolve via the direct relative-join step (no suffix
// search needed).
// ============================================================================
#[test]
fn real_world_redis_server_c_sibling_includes_resolve_directly() {
    let facts = vec![
        c_file("src/server.c", &[quoted("server.h"), quoted("monotonic.h")]),
        c_file("src/server.h", &[]),
        c_file("src/monotonic.h", &[]),
    ];
    let out = resolve(&facts, Path::new("."));
    assert_eq!(out.edges.len(), 2);
    assert!(out.edges.contains(&ResolvedEdge {
        from: "src/server.c".to_string(),
        to: "src/server.h".to_string(),
    }));
    assert!(out.edges.contains(&ResolvedEdge {
        from: "src/server.c".to_string(),
        to: "src/monotonic.h".to_string(),
    }));
}

// ============================================================================
// Regression: production sources feed ABSOLUTE file paths. Both endpoints must
// come out root-relative so the same header interns to one graph node across
// this layer and WP7's co-change/clone layers (§4.2). Pre-fix, edges were
// absolute→absolute, invisible to the root-relative layers.
// ============================================================================
#[test]
fn absolute_file_paths_yield_root_relative_edges() {
    use crate::metrics::facts::{CInclude, ImportDetail, ImportFact};
    let root = std::path::Path::new("/proj/repo");
    let hdr = FileFacts {
        file: root.join("inc/util.h"),
        ..FileFacts::default()
    };
    let src = FileFacts {
        file: root.join("src/main.c"),
        imports: vec![ImportFact {
            span: (1, 1),
            detail: ImportDetail::C {
                form: CInclude::Quoted("../inc/util.h".to_string()),
            },
        }],
        ..FileFacts::default()
    };
    let out = resolve(&[hdr, src], root);
    assert_eq!(out.edges.len(), 1);
    assert_eq!(out.edges[0].from, "src/main.c");
    assert_eq!(out.edges[0].to, "inc/util.h");
}
