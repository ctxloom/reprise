use super::*;
use crate::metrics::cochange::CoChangePair;
use crate::metrics::resolve::ResolvedEdge;
use crate::report::{Member, Stats, Tier};
use std::path::PathBuf;

fn resolved_edge(from: &str, to: &str) -> ResolvedEdge {
    ResolvedEdge {
        from: from.to_string(),
        to: to.to_string(),
    }
}

fn cochange_pair(a: &str, b: &str, support: u32) -> CoChangePair {
    CoChangePair {
        a: a.to_string(),
        b: b.to_string(),
        support,
        confidence_a_to_b: 1.0,
        confidence_b_to_a: 1.0,
    }
}

fn cochange(pairs: Vec<CoChangePair>, commits_walked: u32) -> CoChange {
    CoChange {
        pairs,
        commits_walked,
        commits_dropped_bulk: 0,
        files_seen: 0,
    }
}

fn member(file: &str, lang: &str) -> Member {
    Member {
        file: PathBuf::from(file),
        lang: lang.to_string(),
        name: "f".to_string(),
        line_span: (1, 2),
        parse_degraded: false,
        role: crate::testrole::UnitRole::Production,
    }
}

fn group(members: Vec<Member>, token_count: u32) -> Group {
    Group {
        id: "g".to_string(),
        tier: Tier::ExactNormalized,
        prominence: crate::report::Prominence::Substantial,
        fingerprint: "deadbeef".to_string(),
        token_count,
        value: 0.0,
        note: None,
        divergence: 0.0,
        template: None,
        inline_chain: None,
        members,
    }
}

fn scan_report(groups: Vec<Group>) -> ScanReport {
    ScanReport {
        groups,
        test_groups: Vec::new(),
        api_groups: Vec::new(),
        weak_groups: Vec::new(),
        stats: Stats::default(),
        unit_index: Vec::new(),
    }
}

// The measured hazard (see the module doc): `Member.file` carries a `./`
// prefix a real `ContentSource` produces, while the static layer's edges are
// already stripped. This test fails if `project_clone`/`build` ever regress
// to using a raw `Member.file` instead of `resolve::node_name`.
#[test]
fn clone_layer_pairs_are_normalized_through_node_name_matching_the_static_layer() {
    let root = Path::new(".");
    let mut resolved = BTreeMap::new();
    resolved.insert(
        Lang::Rust,
        resolve::ResolveOutput {
            edges: vec![resolved_edge("src/a.rs", "src/b.rs")],
            unresolved_external: 0,
            unresolved_unknown: 0,
        },
    );
    let cc = cochange(vec![], 0);
    let scan = scan_report(vec![group(
        vec![member("./src/a.rs", "rust"), member("./src/b.rs", "rust")],
        50,
    )]);

    let sections = build(root, &resolved, &cc, &scan, 2).unwrap();
    let rust = sections.iter().find(|s| s.lang == "rust").unwrap();
    // If the clone layer had kept the raw `./`-prefixed `Member.file` instead
    // of normalizing through `resolve::node_name`, this would be 0: the
    // static layer's "src/a.rs" would never match a clone pair spelled
    // "./src/a.rs", and the two layers would silently agree on nothing.
    assert_eq!(
        rust.comparison.agreement[0][2], 1,
        "clone and static layers must agree on the (src/a.rs, src/b.rs) pair \
         once both are normalized to the same root-relative spelling"
    );
}

#[test]
fn only_languages_with_a_shipped_resolver_get_a_partition() {
    let root = Path::new(".");
    let resolved: BTreeMap<Lang, resolve::ResolveOutput> = BTreeMap::new();
    let cc = cochange(vec![], 0);
    let scan = scan_report(vec![]);
    let sections = build(root, &resolved, &cc, &scan, 2).unwrap();
    assert!(
        sections.is_empty(),
        "no language resolved any edges, so no partition should be built"
    );
}

#[test]
fn cross_language_cochange_pairs_are_dropped_and_counted_once_globally() {
    let root = Path::new(".");
    let mut resolved = BTreeMap::new();
    resolved.insert(Lang::Rust, resolve::ResolveOutput::default());
    resolved.insert(Lang::Go, resolve::ResolveOutput::default());

    let cc = cochange(
        vec![
            cochange_pair("src/a.rs", "src/b.rs", 3), // same language: kept
            cochange_pair("src/a.rs", "pkg/main.go", 5), // cross-language: dropped
        ],
        10,
    );
    let scan = scan_report(vec![]);

    let sections = build(root, &resolved, &cc, &scan, 2).unwrap();
    assert_eq!(sections.len(), 2);
    for s in &sections {
        assert_eq!(
            s.comparison.dropped_cross_language, 1,
            "the cross-language pair is dropped from every partition, not just one"
        );
        assert_eq!(s.comparison.commits_covered, 10);
    }
    let rust = sections.iter().find(|s| s.lang == "rust").unwrap();
    assert_eq!(
        rust.comparison.agreement[1][1], 1,
        "the rust-only pair survives projection into the rust partition"
    );
}

#[test]
fn go_cochange_pairs_project_by_parent_package_directory() {
    let root = Path::new(".");
    let cc = cochange(
        vec![
            cochange_pair("pkg/x.go", "pkg/y.go", 4),
            cochange_pair("pkga/x.go", "pkgb/y.go", 2),
        ],
        5,
    );
    let projected = project_cochange(&cc, Lang::Go, root);
    assert_eq!(projected.len(), 2);
    assert_eq!(
        projected[0].a, projected[0].b,
        "pkg/x.go and pkg/y.go share a package directory"
    );
    assert_ne!(
        projected[1].a, projected[1].b,
        "pkga and pkgb are different package directories"
    );
}

#[test]
fn go_same_package_cochange_self_pair_does_not_count_as_coupling_in_the_comparison() {
    let root = Path::new(".");
    let mut resolved = BTreeMap::new();
    resolved.insert(Lang::Go, resolve::ResolveOutput::default());
    let cc = cochange(vec![cochange_pair("pkg/x.go", "pkg/y.go", 4)], 5);
    let scan = scan_report(vec![]);
    let sections = build(root, &resolved, &cc, &scan, 2).unwrap();
    let go = sections.iter().find(|s| s.lang == "go").unwrap();
    assert_eq!(
        go.comparison.agreement[1][1], 0,
        "a same-package co-change pair is a self-edge (D54), not coupling"
    );
}

#[test]
fn clone_pairs_dedupe_same_node_members_before_pairing() {
    let root = Path::new(".");
    // Two members in the SAME file: one node, no cross-file pair (D54).
    let g = group(
        vec![member("./src/a.rs", "rust"), member("./src/a.rs", "rust")],
        10,
    );
    let pairs = project_clone(std::slice::from_ref(&g), Lang::Rust, root);
    assert!(
        pairs.is_empty(),
        "two members in the same file are not a cross-file pair"
    );
}

#[test]
fn clone_pairs_only_include_members_matching_the_target_language() {
    let root = Path::new(".");
    let g = group(
        vec![member("./src/a.rs", "rust"), member("./other.py", "python")],
        10,
    );
    let rust_pairs = project_clone(std::slice::from_ref(&g), Lang::Rust, root);
    assert!(
        rust_pairs.is_empty(),
        "only one rust member is in the group -> no cross-file rust pair"
    );
}

#[test]
fn clone_pairs_sum_weight_across_groups_sharing_the_same_pair() {
    let root = Path::new(".");
    let g1 = group(
        vec![member("./src/a.rs", "rust"), member("./src/b.rs", "rust")],
        10,
    );
    let g2 = group(
        vec![member("./src/a.rs", "rust"), member("./src/b.rs", "rust")],
        7,
    );
    let mut resolved = BTreeMap::new();
    resolved.insert(Lang::Rust, resolve::ResolveOutput::default());
    let cc = cochange(vec![], 0);
    let scan = scan_report(vec![g1, g2]);
    let sections = build(root, &resolved, &cc, &scan, 2).unwrap();
    let rust = &sections
        .iter()
        .find(|s| s.lang == "rust")
        .unwrap()
        .comparison;
    // Both groups produce the same (src/a.rs, src/b.rs) pair; `compare`'s
    // merge sums their weight into one distinct clone pair.
    assert_eq!(rust.agreement[2][2], 1);
}
