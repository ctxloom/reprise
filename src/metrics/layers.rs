//! WP7: the three-layer coupling comparison — a HYPOTHESIS, not a scored
//! metric. Nobody has shown yet that the disagreements this module surfaces
//! are useful; that is why it gates on nothing but its own mechanics (matrix
//! identities, fixture tests) and why `--layers` defaults off.
//!
//! **This module is deliberately kept deletable.** It consumes three already-
//! projected edge lists (plain `String` node names, already reduced to one
//! partition's native granularity by the caller) plus a `&'static str` node-
//! kind tag per layer — never a [`crate::lang::Lang`], a
//! [`crate::metrics::resolve::ResolvedEdge`], a `CoChangePair`, or a
//! `Group`. Deleting this file plus its call sites and the `--layers` flag
//! must orphan nothing in WP4/WP5/WP6, because nothing there reaches back
//! into it.
//!
//! **Never pooled cross-language.** Every [`compare`] call is scoped to ONE
//! partition (one language's native node space) by its caller; this module
//! has no notion of language at all, only of the three layers it is handed.

use anyhow::ensure;
use std::collections::HashMap;

/// One coupling edge between two already-projected partition nodes. `weight`
/// carries whatever magnitude the layer that produced it means by "coupled" —
/// static presence (1.0 per resolved edge; 2.0 for a pair with edges in both
/// directions, once merged), co-change support, or clone `Group.token_count`
/// summed across every group that pairs the same two nodes. `compare` never
/// interprets the number itself, only sums it per distinct pair and uses it
/// to rank; the unit is the caller's to explain in the report.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LayerPair {
    pub a: String,
    pub b: String,
    pub weight: f64,
}

/// One already-projected layer, tagged with what its node names DENOTE. A
/// bare `&'static str` (`"file"` / `"package_dir"`, the exact spelling
/// [`crate::metrics::resolve::NodeKind::as_str`] produces) rather than that
/// enum itself — the whole point is that this module never imports
/// `resolve.rs` to know what a node is.
#[derive(Debug, Clone, Copy)]
pub struct Layer<'a> {
    pub kind: &'static str,
    pub pairs: &'a [LayerPair],
}

/// One pair the layers disagree about, carrying every layer's own view of it
/// (`None` when that layer never paired these two nodes at all) so a finding
/// is evidence, not a bare `(a, b)` with nothing behind it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RankedPair {
    pub a: String,
    pub b: String,
    pub static_weight: Option<f64>,
    pub cochange_weight: Option<f64>,
    pub clone_weight: Option<f64>,
}

/// One partition's three-layer comparison. `agreement` is indexed
/// `[static, cochange, clone] x [static, cochange, clone]`:
/// `agreement[i][i]` is layer `i`'s own distinct-pair count, `agreement[i][j]`
/// (`i != j`) is the size of the intersection — symmetric by construction,
/// which is the oracle a hand-drawn fixture checks against.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LayerComparison {
    pub node_kind: &'static str,
    pub agreement: [[u32; 3]; 3],
    /// Clone- or co-change-coupled but statically independent — a candidate
    /// for extracting a shared helper. Ranked by combined co-change + clone
    /// weight, worst first.
    pub extraction_candidates: Vec<RankedPair>,
    /// Statically coupled, with no co-change pair at or above
    /// `cochange_support_floor` over `commits_covered`
    /// commits — a candidate for removing the dependency. Ranked by static
    /// weight, worst first.
    pub dependency_removal_candidates: Vec<RankedPair>,
    /// Co-change pairs whose two files span two different languages: outside
    /// every partition by construction (same-language only, `docs/PLAN.md:347`),
    /// dropped from every comparison, counted so an empty-looking result is
    /// auditable rather than a silent gap. The same total is repeated on every
    /// partition's own comparison rather than split among them, since a
    /// cross-language pair belongs to none of them.
    pub dropped_cross_language: u32,
    /// The co-change window (in commits) this comparison's co-change layer was
    /// built from — the "M" in "no co-change over >= M commits": a
    /// dependency-removal candidate is only as strong as this number is large.
    pub commits_covered: u32,
    /// The co-change support floor the layer was built with. Load-bearing for
    /// reading `dependency_removal_candidates`: the co-change layer contains
    /// only pairs at or above this floor, so a pair missing from it may have
    /// co-changed FEWER than this many times — not never. Reporting the
    /// absence as "never co-changed" would claim evidence that was never
    /// gathered, and a reader might delete a dependency on the strength of it.
    pub cochange_support_floor: u32,
}

/// Compare one partition's three projected layers. The node-space assertion
/// (a bug, not a degraded result): if the three layers were not all projected
/// at the SAME granularity, comparing them would silently find "no agreement
/// anywhere" rather than fail — so this refuses to run at all. `debug_assert!`
/// makes it loud in dev/test; the `ensure!` makes it a hard error in release
/// too, because a release build must not silently do the wrong thing either.
pub fn compare(
    static_: Layer,
    cochange: Layer,
    clone: Layer,
    dropped_cross_language: u32,
    commits_covered: u32,
    cochange_support_floor: u32,
) -> anyhow::Result<LayerComparison> {
    debug_assert_eq!(
        static_.kind, cochange.kind,
        "layers::compare: static/co-change node-kind mismatch"
    );
    debug_assert_eq!(
        static_.kind, clone.kind,
        "layers::compare: static/clone node-kind mismatch"
    );
    ensure!(
        static_.kind == cochange.kind && static_.kind == clone.kind,
        "layers::compare: node-kind mismatch across layers (static={}, cochange={}, clone={}) — \
         comparing a file-pair layer against a package-pair layer is a bug, not a degraded \
         result, and must never happen silently",
        static_.kind,
        cochange.kind,
        clone.kind
    );

    let sets = [
        merge(static_.pairs),
        merge(cochange.pairs),
        merge(clone.pairs),
    ];

    let mut agreement = [[0u32; 3]; 3];
    for (i, set_i) in sets.iter().enumerate() {
        for (j, set_j) in sets.iter().enumerate() {
            agreement[i][j] = set_i.keys().filter(|k| set_j.contains_key(*k)).count() as u32;
        }
    }

    Ok(LayerComparison {
        node_kind: static_.kind,
        agreement,
        extraction_candidates: ranked_extraction(&sets),
        dependency_removal_candidates: ranked_dependency_removal(&sets),
        dropped_cross_language,
        commits_covered,
        cochange_support_floor,
    })
}

/// Reduce a layer's raw pair list to one weight per distinct unordered pair,
/// canonically ordered (`a <= b`) so an (a,b)/(b,a) duplicate from the caller
/// merges into one entry rather than two. A pair with `a == b` is dropped
/// silently (D54: a node coupled to itself is not coupling — every resolver
/// already guards against emitting one; this is the same rule applied to
/// whatever slipped through).
fn merge(pairs: &[LayerPair]) -> HashMap<(String, String), f64> {
    let mut m = HashMap::new();
    for p in pairs {
        if p.a == p.b {
            continue;
        }
        let key = if p.a <= p.b {
            (p.a.clone(), p.b.clone())
        } else {
            (p.b.clone(), p.a.clone())
        };
        *m.entry(key).or_insert(0.0) += p.weight;
    }
    m
}

/// Pairs the clone or co-change layer coupled that the static layer never
/// resolved an edge for — sorted by combined co-change + clone weight, worst
/// (most surprising) first, then lexicographically for a stable tie order.
fn ranked_extraction(sets: &[HashMap<(String, String), f64>; 3]) -> Vec<RankedPair> {
    let (static_set, cochange_set, clone_set) = (&sets[0], &sets[1], &sets[2]);
    let mut keys: Vec<(String, String)> = cochange_set
        .keys()
        .chain(clone_set.keys())
        .filter(|k| !static_set.contains_key(*k))
        .cloned()
        .collect();
    keys.sort();
    keys.dedup();

    let mut out: Vec<RankedPair> = keys
        .into_iter()
        .map(|k| RankedPair {
            cochange_weight: cochange_set.get(&k).copied(),
            clone_weight: clone_set.get(&k).copied(),
            static_weight: None,
            a: k.0,
            b: k.1,
        })
        .collect();
    out.sort_by(|x, y| {
        let score =
            |r: &RankedPair| r.cochange_weight.unwrap_or(0.0) + r.clone_weight.unwrap_or(0.0);
        score(y)
            .partial_cmp(&score(x))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| (x.a.as_str(), x.b.as_str()).cmp(&(y.a.as_str(), y.b.as_str())))
    });
    out
}

/// Pairs the static layer resolved an edge for that the co-change layer does
/// NOT contain — which means "co-changed fewer times than the support floor",
/// not "never co-changed". Sorted by static weight, most heavily relied on
/// first.
fn ranked_dependency_removal(sets: &[HashMap<(String, String), f64>; 3]) -> Vec<RankedPair> {
    let (static_set, cochange_set, clone_set) = (&sets[0], &sets[1], &sets[2]);
    let mut out: Vec<RankedPair> = static_set
        .keys()
        .filter(|k| !cochange_set.contains_key(*k))
        .map(|k| RankedPair {
            a: k.0.clone(),
            b: k.1.clone(),
            static_weight: static_set.get(k).copied(),
            cochange_weight: None,
            clone_weight: clone_set.get(k).copied(),
        })
        .collect();
    out.sort_by(|x, y| {
        y.static_weight
            .partial_cmp(&x.static_weight)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| (x.a.as_str(), x.b.as_str()).cmp(&(y.a.as_str(), y.b.as_str())))
    });
    out
}

#[cfg(test)]
#[path = "layers.test.rs"]
mod layers_tests;
