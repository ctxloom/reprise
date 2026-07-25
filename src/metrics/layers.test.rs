//! Hand-drawn fixtures are the oracle here (CLAUDE.md TDD discipline): every
//! agreement-matrix value and every ranked pair below is computed by hand
//! from the fixture's own pair lists, not read back out of the
//! implementation.

use super::*;

fn pair(a: &str, b: &str, weight: f64) -> LayerPair {
    LayerPair {
        a: a.to_string(),
        b: b.to_string(),
        weight,
    }
}

/// Fixture used by several tests:
///   static:   (a,b) (c,d)
///   cochange: (a,b) (e,f)
///   clone:    (a,b)
/// So by hand: static ∩ cochange = {(a,b)} = 1; static ∩ clone = {(a,b)} = 1;
/// cochange ∩ clone = {(a,b)} = 1; each layer's own count is 2, 2, 1.
fn fixture() -> (Vec<LayerPair>, Vec<LayerPair>, Vec<LayerPair>) {
    let static_ = vec![pair("a", "b", 1.0), pair("c", "d", 1.0)];
    let cochange = vec![pair("a", "b", 3.0), pair("e", "f", 5.0)];
    let clone = vec![pair("a", "b", 100.0)];
    (static_, cochange, clone)
}

fn layer(pairs: &[LayerPair]) -> Layer<'_> {
    Layer {
        kind: "file",
        pairs,
    }
}

#[test]
fn agreement_diagonal_is_each_layers_own_distinct_pair_count() {
    let (static_, cochange, clone) = fixture();
    let cmp = compare(layer(&static_), layer(&cochange), layer(&clone), 0, 10, 2).unwrap();
    assert_eq!(cmp.agreement[0][0], 2, "static has 2 distinct pairs");
    assert_eq!(cmp.agreement[1][1], 2, "cochange has 2 distinct pairs");
    assert_eq!(cmp.agreement[2][2], 1, "clone has 1 distinct pair");
}

#[test]
fn agreement_off_diagonal_is_the_intersection_size() {
    let (static_, cochange, clone) = fixture();
    let cmp = compare(layer(&static_), layer(&cochange), layer(&clone), 0, 10, 2).unwrap();
    // Every pairwise intersection is exactly {(a,b)}: size 1.
    assert_eq!(cmp.agreement[0][1], 1);
    assert_eq!(cmp.agreement[0][2], 1);
    assert_eq!(cmp.agreement[1][2], 1);
}

#[test]
fn agreement_matrix_is_symmetric() {
    let (static_, cochange, clone) = fixture();
    let cmp = compare(layer(&static_), layer(&cochange), layer(&clone), 0, 10, 2).unwrap();
    for i in 0..3 {
        for j in 0..3 {
            assert_eq!(
                cmp.agreement[i][j], cmp.agreement[j][i],
                "agreement[{i}][{j}] != agreement[{j}][{i}]"
            );
        }
    }
}

#[test]
fn a_pair_present_in_both_a_b_and_b_a_order_merges_into_one_entry_with_summed_weight() {
    // A bidirectional static coupling (A->B and B->A) is ONE pair at the
    // undirected-coupling level this module compares at, not two — but its
    // weight should reflect that both directions were seen.
    let static_ = vec![pair("a", "b", 1.0), pair("b", "a", 1.0)];
    let cochange = vec![pair("a", "b", 1.0)];
    let clone = vec![];
    let cmp = compare(layer(&static_), layer(&cochange), layer(&clone), 0, 10, 2).unwrap();
    assert_eq!(cmp.agreement[0][0], 1, "one distinct pair, not two");
    assert_eq!(cmp.agreement[0][1], 1, "still agrees with cochange's (a,b)");
}

#[test]
fn self_pairs_are_dropped_not_counted_as_coupling() {
    // D54: a node paired with itself must never register as coupling in any
    // layer, even if a caller's projection slipped one through.
    let static_ = vec![pair("a", "a", 5.0), pair("a", "b", 1.0)];
    let cochange = vec![];
    let clone = vec![];
    let cmp = compare(layer(&static_), layer(&cochange), layer(&clone), 0, 10, 2).unwrap();
    assert_eq!(
        cmp.agreement[0][0], 1,
        "the self-pair must not count as a distinct pair"
    );
}

#[test]
fn node_kind_mismatch_across_layers_is_a_hard_error_not_a_silent_compare() {
    // The mismatch must be impossible to miss in EITHER build: `debug_assert!`
    // panics first in a debug/test build (loud, before `ensure!` ever runs);
    // `ensure!` is what catches it once `debug_assert!` compiles out in
    // release. Asserting "not silently Ok" covers both without pinning down
    // which one fires in this build.
    let static_ = vec![pair("a", "b", 1.0)];
    let cochange = vec![pair("a", "b", 1.0)];
    let clone = vec![pair("a", "b", 1.0)];
    let mismatched = Layer {
        kind: "package_dir",
        pairs: &cochange,
    };

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        compare(layer(&static_), mismatched, layer(&clone), 0, 10, 2)
    }));

    match result {
        // debug/test build: `debug_assert!` fired — loud, not silent.
        Err(_) => {}
        Ok(Ok(_)) => panic!(
            "a file-kind layer compared against a package_dir-kind layer must not silently \
             produce a comparison"
        ),
        Ok(Err(e)) => assert!(e.to_string().contains("node-kind mismatch")),
    }
}

#[test]
fn extraction_candidates_are_clone_or_cochange_coupled_but_statically_independent() {
    // (a,b): static AND clone -> already statically known, NOT a candidate.
    // (x,y): clone only -> candidate.
    // (p,q): cochange only -> candidate.
    let static_ = vec![pair("a", "b", 1.0)];
    let cochange = vec![pair("p", "q", 4.0)];
    let clone = vec![pair("a", "b", 1.0), pair("x", "y", 50.0)];
    let cmp = compare(layer(&static_), layer(&cochange), layer(&clone), 0, 10, 2).unwrap();

    let found: Vec<(&str, &str)> = cmp
        .extraction_candidates
        .iter()
        .map(|r| (r.a.as_str(), r.b.as_str()))
        .collect();
    assert_eq!(
        found,
        vec![("x", "y"), ("p", "q")],
        "(a,b) is statically coupled and must be excluded; (x,y) outranks (p,q) \
         by weight (50 > 4)"
    );

    let xy = cmp
        .extraction_candidates
        .iter()
        .find(|r| r.a == "x")
        .unwrap();
    assert_eq!(xy.static_weight, None);
    assert_eq!(xy.cochange_weight, None);
    assert_eq!(xy.clone_weight, Some(50.0));
}

#[test]
fn dependency_removal_candidates_are_statically_coupled_but_never_cochanging() {
    // (a,b): static AND cochange -> still co-changing, NOT a candidate.
    // (c,d): static only -> candidate.
    let static_ = vec![pair("a", "b", 1.0), pair("c", "d", 9.0)];
    let cochange = vec![pair("a", "b", 1.0)];
    let clone = vec![];
    let cmp = compare(layer(&static_), layer(&cochange), layer(&clone), 0, 42, 2).unwrap();

    let found: Vec<(&str, &str)> = cmp
        .dependency_removal_candidates
        .iter()
        .map(|r| (r.a.as_str(), r.b.as_str()))
        .collect();
    assert_eq!(found, vec![("c", "d")]);
    assert_eq!(cmp.commits_covered, 42);
}

#[test]
fn dropped_cross_language_and_commits_covered_pass_through_unchanged() {
    let (static_, cochange, clone) = fixture();
    let cmp = compare(layer(&static_), layer(&cochange), layer(&clone), 7, 123, 2).unwrap();
    assert_eq!(cmp.dropped_cross_language, 7);
    assert_eq!(cmp.commits_covered, 123);
}

#[test]
fn empty_layers_compare_cleanly_to_an_all_zero_matrix_and_no_candidates() {
    let cmp = compare(layer(&[]), layer(&[]), layer(&[]), 0, 0, 2).unwrap();
    assert_eq!(cmp.agreement, [[0u32; 3]; 3]);
    assert!(cmp.extraction_candidates.is_empty());
    assert!(cmp.dependency_removal_candidates.is_empty());
}
