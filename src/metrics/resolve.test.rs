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
