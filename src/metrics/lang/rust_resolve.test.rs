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
            // `pub use crate::inner::deep;` re-exports the `deep` MODULE, so
            // lib.rs depends on inner/deep.rs directly (bare-module resolution).
            // Sorted after inner.rs: '.' (0x2e) < '/' (0x2f).
            ("src/lib.rs", "src/inner/deep.rs"),
        ])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// The depth cap (locked algorithm: "depth cap of 8"): a chain of 8
// `pub use self::gN::Target;` hops (g0 through g7, each missing "Target"
// literally and falling back to the next) succeeds, landing at g8 —
// itself one hop short of a REAL `Target` reachable via a 9th hop (g8's
// own `pub use self::g9::Target;`, with g9 declaring `mod Target;` for
// real). The cap must refuse that 9th hop, so `consumer.rs`'s query stays
// `unresolved_unknown` — never a guessed edge to `g9/Target.rs`.
#[test]
fn pub_use_reexport_chain_deeper_than_the_depth_cap_fails_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    // Each non-root file's OWN submodule lives in a SUBDIRECTORY named
    // after its own stem (§ rust_modtree.rs's `submodule_dir`), so a
    // 9-deep `mod` chain nests 9 directories deep — build the dir prefix
    // incrementally rather than hand-writing every path.
    let mut fixture: Vec<(String, String)> = vec![(
        "src/lib.rs".to_string(),
        "mod g0;\nmod consumer;\n".to_string(),
    )];
    let mut dir = "src".to_string();
    // g0..g7: each hop is one `Target` miss followed by a fallback to the
    // next file's `Target` — 8 hops, exactly at the cap.
    for k in 0..8u32 {
        fixture.push((
            format!("{dir}/g{k}.rs"),
            format!(
                "mod g{next};\npub use self::g{next}::Target;\n",
                next = k + 1
            ),
        ));
        dir = format!("{dir}/g{k}");
    }
    // g8 also re-exports onward (a 9th hop, refused by the cap) to a REAL
    // target at g9 — real enough that an uncapped walk (the mutant this
    // guards against) would actually find it.
    fixture.push((
        format!("{dir}/g8.rs"),
        "mod g9;\npub use self::g9::Target;\n".to_string(),
    ));
    dir = format!("{dir}/g8");
    fixture.push((format!("{dir}/g9.rs"), "mod Target;\n".to_string()));
    let leaf = format!("{dir}/g9/Target.rs");
    fixture.push((leaf.clone(), "pub struct Leaf;\n".to_string()));
    fixture.push((
        "src/consumer.rs".to_string(),
        "use crate::g0::Target::Something;\n".to_string(),
    ));

    let borrowed: Vec<(&str, &str)> = fixture
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let facts = crate_facts(root, &borrowed);

    let out = resolve(&facts, root);

    assert!(
        !out.edges.iter().any(|e| e.from == "src/consumer.rs"),
        "the depth cap must refuse the 9th hop, not guess consumer.rs a path to {leaf}: {:?}",
        out.edges
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 1);
}

// A PRIVATE (non-`pub`) `use` must never become a re-export candidate —
// only a `pub use` is visible to another module's failed lookup. `Real`
// exercises this: `private.rs`'s own private `use crate::real::Marker;`
// must not leak into `private.rs`'s re-export table, so `consumer.rs`
// looking up `Marker` through `private` stays unresolved rather than
// guessing its way to `real/Marker.rs`.
#[test]
fn a_private_use_never_becomes_a_reexport_candidate_for_another_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "mod private;\nmod real;\nmod consumer;\n"),
            ("src/private.rs", "use crate::real::Marker;\n"),
            ("src/real.rs", "mod Marker;\n"),
            ("src/real/Marker.rs", "pub struct Item;\n"),
            (
                "src/consumer.rs",
                "use crate::private::Marker::Something;\n",
            ),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[
            ("src/lib.rs", "src/consumer.rs"),
            ("src/lib.rs", "src/private.rs"),
            ("src/lib.rs", "src/real.rs"),
            // `use crate::real::Marker;` where real.rs has `mod Marker;` —
            // Marker is a MODULE, so this resolves to real/Marker.rs, not real.rs
            // (bare-module resolution of the trailing segment).
            ("src/private.rs", "src/real/Marker.rs"),
            ("src/real.rs", "src/real/Marker.rs"),
        ]),
        "a private use must never leak as a re-export candidate"
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 1);
}

// A false bare-segment "mod candidate" match must never leak into
// resolving a DIFFERENT fact's middle segment. `f.rs`'s own external
// `use foo::Bar;` must never populate `f.rs`'s children table with "foo"
// just because a file happens to exist at the position a real `mod foo;`
// would occupy — `use self::foo::Marker;` in the same file must stay
// unresolved, not resolve to that coincidentally-named file.
#[test]
fn a_multi_segment_use_never_populates_the_bare_mod_candidate_table() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            ("src/lib.rs", "mod f;\n"),
            ("src/f.rs", "use foo::Bar;\nuse self::foo::Marker;\n"),
            ("src/f/foo.rs", "pub struct Real;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("src/lib.rs", "src/f.rs")]),
        "foo::Bar must never masquerade as a mod-declaration candidate"
    );
    assert_eq!(out.unresolved_external, 1);
    assert_eq!(out.unresolved_unknown, 1);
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

// ============================================================================
// Regression: production feeds ABSOLUTE file paths (`root.join(rel)`). Both
// endpoints must be root-relative so a module file interns to one node across
// this layer and WP7's co-change/clone layers (§4.2). Pre-fix, edges were
// absolute→absolute, invisible to the root-relative layers.
// ============================================================================
#[test]
fn absolute_file_paths_yield_root_relative_edges() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    // Same fixture as a basic mod-tree edge, but stored ABSOLUTE like production.
    let files = [
        ("Cargo.toml", "[package]\nname=\"x\"\n"),
        ("src/lib.rs", "mod a;\nuse crate::a::Foo;\n"),
        ("src/a.rs", "pub struct Foo;\n"),
    ];
    let mut facts = Vec::new();
    for (rel, src) in files {
        let abs = root.join(rel);
        if let Some(p) = abs.parent() {
            std::fs::create_dir_all(p).ok();
        }
        std::fs::write(&abs, src).unwrap();
        facts.push(crate::metrics::lang::rust::extract(&abs, src));
    }
    let out = resolve(&facts, root);
    for e in &out.edges {
        assert!(
            !e.from.starts_with('/') && !e.to.starts_with('/'),
            "endpoints must be root-relative, got {e:?}"
        );
    }
    assert!(
        out.edges
            .iter()
            .any(|e| e.from == "src/lib.rs" && e.to == "src/a.rs"),
        "expected root-relative lib.rs -> a.rs edge, got {:?}",
        out.edges
    );
}

// ============================================================================
// Cross-crate (Cargo workspace path dependency) resolution: a genuine
// in-repo dependency must produce an edge, never `unresolved_external` —
// that counter is documented (§ resolve.rs) as "outside the scanned root",
// and a workspace member is INSIDE it.
// ============================================================================

fn write_manifest(root: &Path, dir: &str, name: &str) {
    std::fs::create_dir_all(root.join(dir)).expect("mkdir crate dir");
    std::fs::write(
        root.join(dir).join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
    )
    .expect("write manifest");
}

#[test]
fn workspace_path_dependency_resolves_to_a_cross_crate_edge() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/alpha", "alpha");
    write_manifest(root, "crates/beta", "beta");
    let facts = crate_facts(
        root,
        &[
            ("crates/alpha/src/lib.rs", "use beta::helper;\n"),
            ("crates/beta/src/lib.rs", "pub fn helper() {}\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("crates/alpha/src/lib.rs", "crates/beta/src/lib.rs")])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn workspace_path_dependency_deeper_module_path_resolves_into_the_target_crate() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/alpha", "alpha");
    write_manifest(root, "crates/beta", "beta");
    let facts = crate_facts(
        root,
        &[
            ("crates/alpha/src/lib.rs", "use beta::sub::Thing;\n"),
            ("crates/beta/src/lib.rs", "mod sub;\n"),
            ("crates/beta/src/sub.rs", "pub struct Thing;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert!(
        out.edges
            .iter()
            .any(|e| e.from == "crates/alpha/src/lib.rs" && e.to == "crates/beta/src/sub.rs"),
        "expected an edge into beta's sub module, not its crate root: {:?}",
        out.edges
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn hyphenated_package_name_is_reachable_via_its_underscored_identifier() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/grep-matcher", "grep-matcher");
    write_manifest(root, "crates/consumer", "consumer");
    let facts = crate_facts(
        root,
        &[
            ("crates/consumer/src/lib.rs", "use grep_matcher::X;\n"),
            ("crates/grep-matcher/src/lib.rs", "pub struct X;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[(
            "crates/consumer/src/lib.rs",
            "crates/grep-matcher/src/lib.rs"
        )])
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn a_real_external_crate_still_yields_no_edge_alongside_an_in_repo_dependency() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/alpha", "alpha");
    write_manifest(root, "crates/beta", "beta");
    let facts = crate_facts(
        root,
        &[
            (
                "crates/alpha/src/lib.rs",
                "use beta::helper;\nuse serde::Serialize;\n",
            ),
            ("crates/beta/src/lib.rs", "pub fn helper() {}\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("crates/alpha/src/lib.rs", "crates/beta/src/lib.rs")])
    );
    assert_eq!(out.unresolved_external, 1);
    assert_eq!(out.unresolved_unknown, 0);
}

// A LOCAL module named "helper" must shadow an in-repo CRATE also named
// "helper" — the bare single-segment arm tries `children` (this file's own
// `mod` table) first, and only falls through to the cross-crate map on a
// miss.
#[test]
fn a_local_module_shadows_an_in_repo_crate_of_the_same_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/helper", "helper");
    write_manifest(root, "crates/consumer", "consumer");
    let facts = crate_facts(
        root,
        &[
            ("crates/helper/src/lib.rs", "pub struct FromCrate;\n"),
            ("crates/consumer/src/lib.rs", "mod helper;\n"),
            ("crates/consumer/src/helper.rs", "pub struct Local;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[(
            "crates/consumer/src/lib.rs",
            "crates/consumer/src/helper.rs"
        )]),
        "the local mod helper; must win over the in-repo helper crate"
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// D54: self-edges are not coupling. A crate whose own `use` names its own
// package (rare, but legal — `use own_crate::Thing;` inside that very
// crate) must never manufacture a from==to edge.
#[test]
fn a_crate_referencing_its_own_name_produces_no_self_edge() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/selfref", "selfref");
    let facts = crate_facts(
        root,
        &[(
            "crates/selfref/src/lib.rs",
            "use selfref::Thing;\npub struct Thing;\n",
        )],
    );

    let out = resolve(&facts, root);

    assert!(
        out.edges.is_empty(),
        "a crate naming itself must never produce a self-edge: {:?}",
        out.edges
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn cross_crate_edge_endpoints_are_root_relative_even_from_absolute_input_paths() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/alpha", "alpha");
    write_manifest(root, "crates/beta", "beta");
    let files = [
        ("crates/alpha/src/lib.rs", "use beta::helper;\n"),
        ("crates/beta/src/lib.rs", "pub fn helper() {}\n"),
    ];
    let mut facts = Vec::new();
    for (rel, src) in files {
        let abs = root.join(rel);
        if let Some(p) = abs.parent() {
            std::fs::create_dir_all(p).ok();
        }
        std::fs::write(&abs, src).unwrap();
        facts.push(crate::metrics::lang::rust::extract(&abs, src));
    }

    let out = resolve(&facts, root);

    for e in &out.edges {
        assert!(
            !e.from.starts_with('/') && !e.to.starts_with('/'),
            "endpoints must be root-relative, got {e:?}"
        );
    }
    assert_eq!(
        edge_set(&out),
        s(&[("crates/alpha/src/lib.rs", "crates/beta/src/lib.rs")])
    );
}

// A `use` path into an in-repo crate whose remaining segments can't be
// walked (no such submodule) must count as `unresolved_unknown` — the
// resolver's OWN error term — never `unresolved_external`: the target
// crate IS in-repo, so "outside the scanned root" would be a lie.
// ============================================================================
// Qualified-path facts (D68 recall gap): a dependency spelled ONLY through a
// fully-qualified inline path, never a `use` — the exact `ripgrep ->
// grep-index` gap the S0.1 oracle found (`crates/core/flags/hiargs.rs`'s
// `grep_index::Index` return type, with no corresponding `use`). Constraint:
// these facts contribute EDGES ONLY — a resolved one lands in the graph, an
// unresolved one is silently dropped, and EITHER WAY `unresolved_external`/
// `unresolved_unknown` must stay untouched (those are per-`use`-STATEMENT
// error terms; every `std::` qualified path in a real codebase would
// otherwise inflate `unresolved_external` into meaninglessness).
// ============================================================================

#[test]
fn qualified_path_to_an_in_repo_crate_with_no_use_yields_a_cross_crate_edge() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/consumer", "consumer");
    write_manifest(root, "crates/grep-index", "grep_index");
    let facts = crate_facts(
        root,
        &[
            (
                "crates/consumer/src/lib.rs",
                "fn f() -> grep_index::Index { todo!() }\n",
            ),
            ("crates/grep-index/src/lib.rs", "pub struct Index;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("crates/consumer/src/lib.rs", "crates/grep-index/src/lib.rs")]),
        "an inline qualified path with no `use` must still produce the cross-crate edge"
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

// A bare `config::Thing` written as ordinary code (never a `use`) is NOT
// symmetric with a `use config::Thing;` statement: edition-2018+ makes a
// bare multi-segment `use` path always name an extern-prelude crate, but a
// plain code path resolves the enclosing module's own items first — which
// includes any sibling module this file's own `mod config;` declared. So
// this must resolve locally, never treat "config" as an unknown crate name.
#[test]
fn qualified_path_to_a_local_sibling_module_yields_an_intra_crate_edge() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[
            (
                "src/lib.rs",
                "mod config;\nfn f() -> config::Thing { todo!() }\n",
            ),
            ("src/config.rs", "pub struct Thing;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert_eq!(
        edge_set(&out),
        s(&[("src/lib.rs", "src/config.rs")]),
        "an inline path to a sibling module (no `use`, no `self::`) must resolve locally"
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn an_unresolvable_qualified_path_touches_neither_counter_and_emits_no_edge() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[("src/lib.rs", "fn f() -> unknown_crate::Thing { todo!() }\n")],
    );

    let out = resolve(&facts, root);

    assert!(
        out.edges.is_empty(),
        "an unresolvable qualified path must never guess an edge: {:?}",
        out.edges
    );
    assert_eq!(
        out.unresolved_external, 0,
        "a qualified-path miss must never bump unresolved_external"
    );
    assert_eq!(
        out.unresolved_unknown, 0,
        "a qualified-path miss must never bump unresolved_unknown either"
    );
}

#[test]
fn a_std_qualified_path_emits_no_edge_and_does_not_bump_unresolved_external() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let facts = crate_facts(
        root,
        &[(
            "src/lib.rs",
            "fn f() -> std::io::Result<()> { std::mem::drop(1); Ok(()) }\n",
        )],
    );

    let out = resolve(&facts, root);

    assert!(out.edges.is_empty());
    assert_eq!(
        out.unresolved_external, 0,
        "every std:: qualified path in a file would otherwise inflate this counter \
         into meaninglessness — a qualified-path miss must never touch it"
    );
    assert_eq!(out.unresolved_unknown, 0);
}

#[test]
fn an_in_repo_crate_with_an_unwalkable_deeper_path_counts_as_unresolved_unknown() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_manifest(root, "crates/alpha", "alpha");
    write_manifest(root, "crates/beta", "beta");
    let facts = crate_facts(
        root,
        &[
            ("crates/alpha/src/lib.rs", "use beta::missing::Thing;\n"),
            ("crates/beta/src/lib.rs", "pub struct Thing;\n"),
        ],
    );

    let out = resolve(&facts, root);

    assert!(
        out.edges.is_empty(),
        "must not guess an edge: {:?}",
        out.edges
    );
    assert_eq!(out.unresolved_external, 0);
    assert_eq!(out.unresolved_unknown, 1);
}
