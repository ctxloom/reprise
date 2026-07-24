use super::*;
use std::path::{Path, PathBuf};

/// Writes each `(relative_path, source)` pair under `root` and runs the
/// REAL wave-1 extractor (`rust::extract`) over it — every fixture's
/// [`FileFacts`] is exactly what a live scan would produce, so the resolver
/// is exercised against its true input shape. The only thing hand-derived
/// here is the expected edge set, read straight off the fixture source.
fn crate_facts(root: &Path, files: &[(&str, &str)]) -> Vec<FileFacts> {
    let mut out = Vec::new();
    for (rel, src) in files {
        let path = PathBuf::from(rel);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(root.join(parent)).expect("mkdir fixture dir");
        }
        std::fs::write(root.join(&path), src).expect("write fixture");
        out.push(crate::metrics::lang::rust::extract(&path, src));
    }
    out
}

fn edge_set(out: &ResolveOutput) -> Vec<(String, String)> {
    out.edges
        .iter()
        .map(|e| (e.from.clone(), e.to.clone()))
        .collect()
}

fn s(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn mod_declarations_alone_produce_file_edges() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", "pub struct Foo;\n"),
            ("src/b/mod.rs", "pub struct Bar;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("src/lib.rs", "src/a.rs"), ("src/lib.rs", "src/b/mod.rs"),])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn use_crate_path_resolves_to_module_file_dropping_the_trailing_item_segment() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", "pub struct Foo;\n"),
            ("src/b.rs", "use crate::a::Foo;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[
            ("src/b.rs", "src/a.rs"),
            ("src/lib.rs", "src/a.rs"),
            ("src/lib.rs", "src/b.rs"),
        ])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// `self::` resolves relative to the declaring file. `super::` does NOT —
// see the dedicated test below and `ModTree::walk`'s doc comment for why:
// WP3 gives no signal for module nesting WITHIN a file, so a `super::` in
// this same fixture, if trusted, would climb from `src/a/b.rs` to
// `src/a.rs` exactly as if it were legitimate top-level code, with no way
// to tell that from a `super::` nested inside some inline `mod { .. }`.
#[test]
fn self_prefixed_paths_resolve_relative_to_the_declaring_files_position() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "mod a;\n"),
            ("src/a.rs", "mod b;\npub struct Root;\n"),
            ("src/a/b.rs", "mod c;\nuse self::c::Thing;\n"),
            ("src/a/b/c.rs", "pub struct Thing;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[
            ("src/a.rs", "src/a/b.rs"),
            ("src/a/b.rs", "src/a/b/c.rs"),
            ("src/lib.rs", "src/a.rs"),
        ])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// The concrete real-world pattern that led to this policy (found on both
// corpus targets by inspecting the S0.1 numbers, § rust_resolve.rs):
// `#[cfg(test)] mod tests { use super::*; }`. `b.rs` genuinely has a
// parent (`a.rs`) — if `super::` were resolved by file-level parent alone,
// this ubiquitous idiom would manufacture a false `b.rs -> a.rs` edge on
// every file with unit tests, even though the `use` is nested one level
// inside `tests` and never actually reasons about `a.rs`.
#[test]
fn nested_inline_mod_super_glob_never_produces_a_false_edge_to_the_files_parent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", "pub struct Root;\n"),
            (
                "src/b.rs",
                "pub fn f() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
            ),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("src/lib.rs", "src/a.rs"), ("src/lib.rs", "src/b.rs")]),
        "must never guess a b.rs -> a.rs (or any) edge from the nested super::*"
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 1);
}

#[test]
fn pub_use_reexport_chain_is_followed_to_the_true_origin_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            (
                "src/lib.rs",
                "mod inner;\nmod consumer;\npub use crate::inner::deep;\n",
            ),
            ("src/inner.rs", "mod deep;\n"),
            ("src/inner/deep.rs", "pub struct Thing;\n"),
            ("src/consumer.rs", "use crate::deep::Thing;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[
            ("src/consumer.rs", "src/inner/deep.rs"),
            ("src/inner.rs", "src/inner/deep.rs"),
            ("src/lib.rs", "src/consumer.rs"),
            ("src/lib.rs", "src/inner.rs"),
        ])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn glob_import_resolves_to_the_globbed_module_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", "pub struct Foo;\n"),
            ("src/b.rs", "use crate::a::*;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[
            ("src/b.rs", "src/a.rs"),
            ("src/lib.rs", "src/a.rs"),
            ("src/lib.rs", "src/b.rs"),
        ])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn external_crate_use_counts_as_unresolved_external_not_an_edge() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "mod a;\n"),
            ("src/a.rs", "use serde::Deserialize;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(edge_set(&out), s(&[("src/lib.rs", "src/a.rs")]));
    assert_eq!(out.unresolved_external, 1);
    assert_eq!(out.unresolved_unknown, 0);
}

// `#[path]` retargets `mod x;` to `other.rs`, but WP3's extractor reads
// only the `mod_item`'s `name` field (no `attribute_item` in its
// `REFERENCED_KINDS`), so the fact is indistinguishable from an
// unattributed `mod x;`. The resolver looks for the conventional
// `x.rs`/`x/mod.rs`, finds neither (only `other.rs` exists), and reports
// the honest gap as `unresolved_external` — never a guessed edge to
// `other.rs`. See rust_resolve.rs's module-doc honesty note.
#[test]
fn path_attribute_override_is_invisible_and_never_produces_a_guessed_edge() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "#[path = \"other.rs\"]\nmod x;\n"),
            ("src/other.rs", "pub struct Foo;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert!(
        out.edges.is_empty(),
        "must never guess an edge to other.rs: {:?}",
        out.edges
    );
    assert_eq!(out.unresolved_external, 1);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn cargo_toml_bin_path_override_is_honored_as_a_crate_root() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"rg\"\npath = \"crates/core/main.rs\"\n",
    )
    .expect("write manifest");
    let facts = crate_facts(
        root,
        &[
            ("crates/core/main.rs", "mod helper;\n"),
            ("crates/core/helper.rs", "pub fn f() {}\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("crates/core/main.rs", "crates/core/helper.rs")])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// A workspace: two crates, each with its own Cargo.toml, grouped by
// nearest-ancestor-manifest — `crate::` in one never reaches into the
// other (buildless: no `[workspace] members` parsing needed).
#[test]
fn workspace_member_crates_resolve_independently() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("crates/one")).expect("mkdir");
    std::fs::create_dir_all(root.join("crates/two")).expect("mkdir");
    std::fs::write(
        root.join("crates/one/Cargo.toml"),
        "[package]\nname = \"one\"\nversion = \"0.1.0\"\n",
    )
    .expect("write manifest");
    std::fs::write(
        root.join("crates/two/Cargo.toml"),
        "[package]\nname = \"two\"\nversion = \"0.1.0\"\n",
    )
    .expect("write manifest");
    let facts = crate_facts(
        root,
        &[
            ("crates/one/src/lib.rs", "mod shared;\n"),
            ("crates/one/src/shared.rs", "pub struct One;\n"),
            ("crates/two/src/lib.rs", "mod shared;\n"),
            ("crates/two/src/shared.rs", "pub struct Two;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[
            ("crates/one/src/lib.rs", "crates/one/src/shared.rs"),
            ("crates/two/src/lib.rs", "crates/two/src/shared.rs"),
        ])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// A file no crate root's `mod` chain reaches: `crate::` fails closed
// (`Unknown`, never a guessed position), but `self::` still works since it
// only needs the file's own children map.
#[test]
fn orphaned_file_fails_closed_on_crate_but_self_still_resolves() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "\n"),
            (
                "src/orphan.rs",
                "mod child;\nuse crate::lib_item;\nuse self::child::Thing;\n",
            ),
            ("src/orphan/child.rs", "pub struct Thing;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("src/orphan.rs", "src/orphan/child.rs")])
    );
    assert_eq!(out.unresolved_external, 0);
    // crate::lib_item fails closed from the orphan's unknown tree position.
    assert_eq!(out.unresolved_unknown, 1);
}
