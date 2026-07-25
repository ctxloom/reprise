use super::*;
use crate::metrics::facts::{FileFacts, ImportDetail, ImportFact};
use std::path::PathBuf;

fn file_with_imports(n: usize) -> FileFacts {
    let imports = (0..n)
        .map(|i| ImportFact {
            span: (i as u32, i as u32),
            detail: ImportDetail::Go {
                path: format!("example.com/pkg{i}"),
            },
        })
        .collect();
    FileFacts {
        file: PathBuf::from("f.go"),
        imports,
        ..FileFacts::default()
    }
}

// A not-yet-built resolver must account for every import as UNKNOWN — a
// zero-edge result that dropped the count would be indistinguishable from a
// real "no dependencies" answer, hiding the missing resolver.
#[test]
fn unresolved_stub_counts_every_import_as_unknown_not_a_silent_zero() {
    let facts = vec![file_with_imports(3), file_with_imports(2)];
    let out = ResolveOutput::unresolved_stub(&facts);
    assert!(out.edges.is_empty());
    assert_eq!(out.unresolved_unknown, 5);
    assert_eq!(out.unresolved_external, 0);
}

// The canonical node name (§4.2): root-relative, `/`-separated. Every layer —
// resolvers, graph interning, co-change projection, clone projection — must
// derive node names the SAME way or two layers silently name the same file
// differently and their comparison compares nothing.
#[test]
fn node_file_strips_the_root_and_normalizes_separators() {
    let root = Path::new("/repo");
    assert_eq!(node_file(Path::new("/repo/src/lib.rs"), root), "src/lib.rs");
    // A file directly at the root keeps its bare name.
    assert_eq!(node_file(Path::new("/repo/main.go"), root), "main.go");
}

#[test]
fn node_file_passes_through_an_already_relative_path() {
    // Fixture paths arrive relative; `strip_prefix` no-ops and the path is used
    // as-is, so unit tests and production agree on the node name.
    assert_eq!(node_file(Path::new("a/b.rs"), Path::new("/repo")), "a/b.rs");
}

#[test]
fn node_dir_is_the_parent_and_empty_at_the_root() {
    let root = Path::new("/repo");
    assert_eq!(
        node_dir(Path::new("/repo/cmd/serve/main.go"), root),
        "cmd/serve"
    );
    // A file directly at the scan root has no directory component — the empty
    // string IS the root package's node name, not a missing value.
    assert_eq!(node_dir(Path::new("/repo/main.go"), root), "");
}

#[test]
fn node_granularity_is_go_package_dir_and_file_everywhere_else() {
    // The granularity rule lives in ONE place; every layer asks here. Go's
    // dependency unit is the package (a directory), not the file.
    assert_eq!(node_kind(Lang::Go), NodeKind::PackageDir);
    for lang in [Lang::Rust, Lang::Python, Lang::C] {
        assert_eq!(node_kind(lang), NodeKind::File, "{lang:?}");
    }
    assert_eq!(NodeKind::PackageDir.as_str(), "package_dir");
    assert_eq!(NodeKind::File.as_str(), "file");
}

#[test]
fn node_name_follows_the_language_granularity() {
    let root = Path::new("/repo");
    let go_file = Path::new("/repo/cmd/serve/main.go");
    assert_eq!(node_name(Lang::Go, go_file, root), "cmd/serve");
    let rs = Path::new("/repo/src/lib.rs");
    assert_eq!(node_name(Lang::Rust, rs, root), "src/lib.rs");
}
