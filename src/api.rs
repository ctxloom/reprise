//! P7b: api-profile tier (spec §5.7) — suspicion-only static birthmark.
//!
//! Signature per unit: the multiset of `(callee external name, control
//! context)` pairs, context = (loop_depth, in_branch, tail_position),
//! extracted from normalized trees. IDF weighting over the repo's callee
//! distribution makes ubiquitous calls contribute ~nothing; units with fewer
//! than `api_min_distinct_rare` rare callees emit no signature (pure
//! computation is invisible to this tier by design). Findings are pairs —
//! there is no AU template to merge groups around, and pairwise findings are
//! what §7.4(d) hand-labels — reported in their own section, never failing CI.

use crate::config::Config;
use crate::intern::{Kind, LabelInterner};
use crate::ir::kind;
use crate::lang::{Lang, LanguageProfile, child_field};
use crate::report::{Group, Tier};
use crate::tree::{Label, NormNode};
use crate::unit::{self, Unit};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

/// Signature element: callee name + control context. Public because the fused
/// digest pass ([`crate::digest`]) carries each plain unit's call multiset.
pub type Elem = (Box<str>, u8, bool, bool);

/// One unit's raw call multiset — the per-unit walk this tier's signatures are
/// built from, before the corpus-wide IDF/rarity filtering (which stays in
/// `api_groups_for_lang`, where document frequency exists). Public so the fused
/// digest pass computes it with the SAME extractor at unit-creation time.
pub fn call_elems(
    tree: &NormNode,
    lang: Lang,
    cfg: &Config,
    li: &LabelInterner,
) -> BTreeMap<Elem, u32> {
    let shapes = Shapes::for_lang(lang, cfg);
    let mut elems = BTreeMap::new();
    // The unit body's final statement/expression is a tail position, like
    // returns: `return f(x)` and block-tail `f(x)` must agree.
    let tail_node = shapes.tail_node(tree);
    extract_calls(tree, shapes, Flags::default(), tail_node, &mut elems, li);
    elems
}

struct Signature<'d> {
    unit_idx: usize,
    /// Over the memory gate: borrowed from the unit's fused digest
    /// (`UnitDigest::api_elems`). Under it: computed here from the resident
    /// tree (same `call_elems` walk as before the memory work).
    elems: std::borrow::Cow<'d, BTreeMap<Elem, u32>>,
    rare_names: Vec<Box<str>>,
}

/// Owners cap when enumerating candidate pairs from one shared rare name.
const PAIR_OWNER_CAP: usize = 40;
/// Loop depth is capped for context stability.
const MAX_LOOP_DEPTH: u8 = 3;

pub fn find_api_groups(
    units: &[Unit],
    digests: Option<&[crate::digest::UnitDigest]>,
    cfg: &Config,
    excluded_pairs: &HashSet<(usize, usize)>,
    signatures_emitted: &mut usize,
    li: &LabelInterner,
) -> Vec<Group> {
    if !cfg.api_profile.enabled {
        return Vec::new();
    }
    let mut groups = Vec::new();
    let mut langs: Vec<Lang> = units.iter().map(|u| u.lang).collect();
    langs.sort();
    langs.dedup();
    for lang in langs {
        groups.extend(api_groups_for_lang(
            units,
            digests,
            lang,
            cfg,
            excluded_pairs,
            signatures_emitted,
            li,
        ));
    }
    groups
}

fn api_groups_for_lang(
    units: &[Unit],
    digests: Option<&[crate::digest::UnitDigest]>,
    lang: Lang,
    cfg: &Config,
    excluded_pairs: &HashSet<(usize, usize)>,
    signatures_emitted: &mut usize,
    li: &LabelInterner,
) -> Vec<Group> {
    // Eligible population: plain units at or above the size floor.
    let eligible: Vec<usize> = (0..units.len())
        .filter(|&i| {
            units[i].lang == lang
                && units[i].variant.is_none()
                && units[i].token_count >= cfg.min_unit_floor()
        })
        .collect();
    let n = eligible.len();
    if n < 2 {
        return Vec::new();
    }

    // Callee multisets: over the gate, read off the fused digests (computed at
    // digest time — trees may already be spilled; every eligible unit is plain,
    // so the field is always present). Under the gate, walk the resident trees
    // in parallel with the SAME `call_elems` extractor, exactly as this tier
    // did before the memory work. Then document frequency over the population.
    use rayon::prelude::*;
    let raw: Vec<(usize, std::borrow::Cow<'_, BTreeMap<Elem, u32>>)> = match digests {
        Some(digests) => eligible
            .iter()
            .map(|&i| {
                let elems = digests[i]
                    .api_elems
                    .as_ref()
                    .expect("plain unit's digest carries api_elems");
                (i, std::borrow::Cow::Borrowed(elems))
            })
            .collect(),
        None => eligible
            .par_iter()
            .map(|&i| {
                let elems = call_elems(units[i].tree.expect_resident(), lang, cfg, li);
                (i, std::borrow::Cow::Owned(elems))
            })
            .collect(),
    };
    let mut df: HashMap<Box<str>, usize> = HashMap::new();
    for (_, elems) in &raw {
        let names: HashSet<&Box<str>> = elems.keys().map(|(name, ..)| name).collect();
        for name in names {
            *df.entry(name.clone()).or_insert(0) += 1;
        }
    }

    // Rare = document frequency at or below ~5% of units (floor 3): the same
    // rarity shape the landmark layer uses (§5.5.4 shares the IDF machinery).
    let rare_cap = 3.max(n / 20);
    let idf = |name: &str| -> f64 {
        let d = df.get(name).copied().unwrap_or(1).max(1);
        (1.0 + n as f64 / d as f64).ln()
    };

    let sigs: Vec<Signature<'_>> = raw
        .into_iter()
        .filter_map(|(unit_idx, elems)| {
            let mut rare_names: Vec<Box<str>> = elems
                .keys()
                .map(|(name, ..)| name.clone())
                .filter(|name| df[name] <= rare_cap)
                .collect();
            rare_names.sort();
            rare_names.dedup();
            if rare_names.len() < cfg.api_profile.api_min_distinct_rare {
                return None; // no signature (spec §5.7)
            }
            Some(Signature {
                unit_idx,
                elems,
                rare_names,
            })
        })
        .collect();
    *signatures_emitted += sigs.len();

    // Candidate pairs: signatures sharing at least one rare callee name.
    let mut by_rare: HashMap<&str, Vec<usize>> = HashMap::new();
    for (s, sig) in sigs.iter().enumerate() {
        for name in &sig.rare_names {
            by_rare.entry(name).or_default().push(s);
        }
    }
    let mut cand: Vec<(usize, usize)> = Vec::new();
    for owners in by_rare.values() {
        if owners.len() < 2 || owners.len() > PAIR_OWNER_CAP {
            continue;
        }
        for x in 0..owners.len() {
            for y in x + 1..owners.len() {
                cand.push((owners[x].min(owners[y]), owners[x].max(owners[y])));
            }
        }
    }
    cand.sort_unstable();
    cand.dedup();

    let mut groups = Vec::new();
    for (x, y) in cand {
        let (a, b) = (&sigs[x], &sigs[y]);
        let key = (a.unit_idx.min(b.unit_idx), a.unit_idx.max(b.unit_idx));
        if excluded_pairs.contains(&key) {
            continue; // already co-grouped by a stronger tier (spec §5.7)
        }
        let (ua, ub) = (&units[a.unit_idx], &units[b.unit_idx]);
        if crate::testrole::is_test_finding([ua.role, ub.role]) {
            continue; // arrange-act-assert noise; api section stays production
        }
        // Nested units (an inner fn and its parent) share callees by
        // construction — an artifact, not a finding (same rule as D10's
        // sequence-tier exclusion).
        if ua.file == ub.file && ua.byte_span.0 < ub.byte_span.1 && ub.byte_span.0 < ua.byte_span.1
        {
            continue;
        }
        let mut min_mass = 0.0f64;
        let mut max_mass = 0.0f64;
        let mut shared: Vec<(&Elem, u32)> = Vec::new();
        for elem in union_keys(&a.elems, &b.elems) {
            let ca = a.elems.get(elem).copied().unwrap_or(0);
            let cb = b.elems.get(elem).copied().unwrap_or(0);
            let w = idf(&elem.0);
            min_mass += f64::from(ca.min(cb)) * w;
            max_mass += f64::from(ca.max(cb)) * w;
            if ca.min(cb) > 0 {
                shared.push((elem, ca.min(cb)));
            }
        }
        if max_mass <= 0.0 {
            continue;
        }
        let sim = min_mass / max_mass;
        if sim < cfg.api_profile.api_profile_sim {
            continue;
        }
        // Evidence: shared rare-callee list with contexts, IDF-heaviest first.
        shared.sort_by(|(ea, _), (eb, _)| {
            idf(&eb.0)
                .partial_cmp(&idf(&ea.0))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| ea.cmp(eb))
        });
        let mut evidence = String::from("shared calls:\n");
        for (elem, count) in &shared {
            evidence.push_str(&render_elem(elem, *count));
            evidence.push('\n');
        }
        let shared_rare = a
            .rare_names
            .iter()
            .filter(|name| b.rare_names.contains(name))
            .count() as u32;
        let mut fp_buf = Vec::with_capacity(32);
        let mut member_fps = [ua.fingerprint, ub.fingerprint];
        member_fps.sort_unstable();
        for fp in member_fps {
            fp_buf.extend_from_slice(&fp.to_le_bytes());
        }
        groups.push(Group {
            id: String::new(),
            tier: Tier::ApiProfile,
            prominence: crate::report::Prominence::Substantial,
            // No structural template exists (spec §5.7); key on the member
            // pair's unit fingerprints. Never fails CI, so key churn under
            // edits is acceptable.
            fingerprint: crate::fingerprint::hex(xxhash_rust::xxh3::xxh3_128(&fp_buf)),
            token_count: shared_rare,
            value: min_mass, // IDF-weighted overlap mass (spec §5.7 ranking)
            note: None,
            divergence: 1.0 - sim,
            template: Some(evidence),
            inline_chain: None,
            members: vec![crate::group::member_of(ua), crate::group::member_of(ub)],
        });
    }
    groups
}

/// The union of two signatures' element keys, in a single **deterministic**
/// (sorted, `BTreeMap`) order.
///
/// The pair-scoring loop accumulates f64 masses, and f64 addition is
/// non-associative, so the iteration order is load-bearing: a `std` `HashSet`
/// here (per-process `RandomState` seed) makes two scans of an *unchanged* repo
/// emit byte-different `value`/`divergence` in their final ULPs — and, at a
/// threshold-borderline `sim`, can flip a pair in or out of the report. Both
/// `elems` maps are already sorted, so collecting their key chain into a
/// `BTreeSet` deduplicates *and* fixes the order in one step (masses unchanged;
/// only the order becomes deterministic).
fn union_keys<'a>(a: &'a BTreeMap<Elem, u32>, b: &'a BTreeMap<Elem, u32>) -> BTreeSet<&'a Elem> {
    a.keys().chain(b.keys()).collect()
}

fn render_elem(elem: &Elem, count: u32) -> String {
    let (name, depth, branch, tail) = elem;
    let mut ctx_parts: Vec<String> = Vec::new();
    if *depth > 0 {
        ctx_parts.push(format!("loop×{depth}"));
    }
    if *branch {
        ctx_parts.push("branch".into());
    }
    if *tail {
        ctx_parts.push("tail".into());
    }
    if ctx_parts.is_empty() {
        ctx_parts.push("top".into());
    }
    let times = if count > 1 {
        format!(" ×{count}")
    } else {
        String::new()
    };
    format!("  {name}{times} ({})", ctx_parts.join(", "))
}

#[derive(Default, Clone, Copy)]
struct Flags {
    loop_depth: u8,
    in_branch: bool,
    tail: bool,
}

/// Branch-context kinds across the supported languages; post-normalization
/// both languages express branching through these.
fn is_branchy(kind: Kind) -> bool {
    static BRANCHY: LazyLock<HashSet<Kind>> = LazyLock::new(|| {
        [
            "if_expression",
            "if_statement",
            "elif_clause",
            "else_clause",
            "match_expression",
            "match_arm",
            "match_statement",
            "case_clause",
            "try_statement",
            "try_expression",
            "except_clause",
            "conditional_expression",
        ]
        .into_iter()
        .map(Kind::intern)
        .collect()
    });
    BRANCHY.contains(&kind)
}

fn is_return_kind(kind: Kind) -> bool {
    static RETURNY: LazyLock<HashSet<Kind>> = LazyLock::new(|| {
        ["return_expression", "return_statement"]
            .into_iter()
            .map(Kind::intern)
            .collect()
    });
    RETURNY.contains(&kind)
}

/// The tree-shape primitives `extract_calls` reads through, so one extraction serves
/// both the historical per-grammar trees and the canonical IR (`normalizer = "ir"`),
/// mirroring [`crate::inline::Shapes`]. The `Historical` arm reproduces the per-language
/// [`LanguageProfile`] hooks byte-for-byte; the `Ir` arm returns the canonical constants
/// (`docs/SIMILARITY-IR.md`) — the call/loop/branch/return kinds, and the `callee` field.
/// The discriminating signal (rare-callee names) is identical either way: a free callee
/// lowers to `Call{ callee: Var@callee External(name) }`, and the IR keeps external names
/// verbatim (only bound locals are abstracted), so [`callee_name`]'s `External` walk reads
/// the same function names off both forms.
#[derive(Clone, Copy)]
enum Shapes {
    Historical(&'static dyn LanguageProfile),
    Ir,
}

impl Shapes {
    /// Pick the shape family a unit was extracted with — IR when the active normalizer is
    /// `"ir"` and `lang` has a frontend, else the historical profile (also the TS/Kotlin
    /// fallback under `normalizer = "ir"`, §9 P2) — mirroring the inline tier's selector so
    /// mixed scans resolve per-unit.
    fn for_lang(lang: Lang, cfg: &Config) -> Shapes {
        if unit::is_ir(lang, cfg) {
            Shapes::Ir
        } else {
            Shapes::Historical(lang.profile())
        }
    }

    fn call_kind(&self) -> Kind {
        match self {
            Shapes::Historical(p) => p.call_kind(),
            Shapes::Ir => kind::id::CALL,
        }
    }

    /// The callee subtree of a call: historical `function` field, IR `callee` field.
    fn callee<'a>(&self, node: &'a NormNode) -> Option<&'a NormNode> {
        match self {
            Shapes::Historical(_) => child_field(node, "function"),
            Shapes::Ir => child_field(node, "callee"),
        }
    }

    fn is_loop(&self, node: &NormNode) -> bool {
        match self {
            Shapes::Historical(p) => p.is_loop_core(node),
            Shapes::Ir => node.kind == kind::id::LOOP,
        }
    }

    fn is_branch(&self, node: &NormNode) -> bool {
        match self {
            Shapes::Historical(_) => is_branchy(node.kind),
            Shapes::Ir => node.kind == kind::id::BRANCH,
        }
    }

    fn is_return(&self, node: &NormNode) -> bool {
        match self {
            Shapes::Historical(_) => is_return_kind(node.kind),
            Shapes::Ir => node.kind == kind::id::RETURN,
        }
    }

    /// The block-tail node whose call shares tail context with `return`s. On the historical
    /// trees this is the body's last child (a bare block-tail `f(x)`). On the IR the frontend
    /// has already pushed every tail expression into an explicit `Return` (return-position
    /// lowering), so `is_return` alone carries tail context; the pointer heuristic is then not
    /// only redundant but wrong — the last body node is often a trailing `Loop` (a `for`'s tail
    /// return fuses into its exit arm), which would leak `tail` onto the whole loop body.
    fn tail_node<'a>(&self, tree: &'a NormNode) -> Option<&'a NormNode> {
        match self {
            Shapes::Historical(_) => child_field(tree, "body").and_then(|b| b.children.last()),
            Shapes::Ir => None,
        }
    }
}

fn extract_calls(
    node: &NormNode,
    shapes: Shapes,
    flags: Flags,
    tail_node: Option<&NormNode>,
    out: &mut BTreeMap<Elem, u32>,
    li: &LabelInterner,
) {
    let mut here = flags;
    if shapes.is_loop(node) {
        here.loop_depth = (here.loop_depth + 1).min(MAX_LOOP_DEPTH);
    }
    if shapes.is_branch(node) {
        here.in_branch = true;
    }
    if shapes.is_return(node) || tail_node.is_some_and(|t| std::ptr::eq(t, node)) {
        here.tail = true;
    }
    if node.kind == shapes.call_kind()
        && let Some(f) = shapes.callee(node)
        && let Some(name) = callee_name(f, li)
    {
        *out.entry((name, here.loop_depth, here.in_branch, here.tail))
            .or_insert(0) += 1;
    }
    for child in &node.children {
        extract_calls(child, shapes, here, tail_node, out, li);
    }
}

/// Rightmost preserved External name inside a call's function expression:
/// `f` → f, `x.method` → method, `mod::helper` → helper. Locals (closures)
/// yield nothing; the loop-lowering synthetics are excluded.
fn callee_name(function: &NormNode, li: &LabelInterner) -> Option<Box<str>> {
    let mut found: Option<Box<str>> = None;
    fn walk(node: &NormNode, found: &mut Option<Box<str>>, li: &LabelInterner) {
        if let Some(Label::External(sym)) = &node.label {
            *found = Some(li.resolve(*sym).into());
        }
        for child in &node.children {
            walk(child, found, li);
        }
    }
    walk(function, &mut found, li);
    match found {
        Some(name) if name.as_ref() == "__has_next" || name.as_ref() == "__next" => None,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elem(name: &str, depth: u8, branch: bool, tail: bool) -> Elem {
        (name.into(), depth, branch, tail)
    }

    /// Regression for the api-profile nondeterminism bug: the pair-scoring loop
    /// sums f64 masses (non-associative add) while iterating the union of the two
    /// signatures' element keys. That union was built with a `std` `HashSet`
    /// (per-process `RandomState` seed), so its iteration order — and thus the
    /// final ULPs of `value`/`divergence`, and a threshold-borderline pair's
    /// in/out decision — drifted run-to-run on an UNCHANGED repo.
    ///
    /// A differential (scan-twice-and-diff) test is unreliable here: within one
    /// test process the seed can iterate the same order twice, so the drift never
    /// shows. This guards the fix STRUCTURALLY instead — [`union_keys`] must yield
    /// a single deterministic order: the sorted, deduplicated merge of both key
    /// sets. Reverting `union_keys` to collect into a `HashSet` makes this fail
    /// (its sequence is neither strictly ascending nor equal to the sorted merge).
    #[test]
    fn union_keys_is_the_sorted_deduped_merge() {
        // Keys interleaved across the two maps, with one key shared, so a
        // hash-ordered union would essentially never come out sorted.
        let mut a: BTreeMap<Elem, u32> = BTreeMap::new();
        let mut b: BTreeMap<Elem, u32> = BTreeMap::new();
        for e in [
            elem("zap", 0, false, false),
            elem("open_widget", 1, false, false),
            elem("finalize_registry", 0, false, true),
            elem("shared_call", 2, true, false),
        ] {
            *a.entry(e).or_insert(0) += 1;
        }
        for e in [
            elem("flush_widget", 1, true, false),
            elem("alpha", 0, false, false),
            elem("shared_call", 2, true, false), // present in both → deduped
            elem("mega_helper", 3, false, true),
        ] {
            *b.entry(e).or_insert(0) += 1;
        }

        let ordered: Vec<&Elem> = union_keys(&a, &b).into_iter().collect();

        // Strictly ascending — the invariant the order-sensitive f64 sum needs.
        assert!(
            ordered.windows(2).all(|w| w[0] < w[1]),
            "union must iterate in a single deterministic (sorted) order: {ordered:?}"
        );
        // Exactly the sorted, deduplicated merge of both key sets.
        let mut expected: Vec<&Elem> = a.keys().chain(b.keys()).collect();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(ordered, expected);
        // The shared key appears once (dedup), not twice.
        assert_eq!(ordered.len(), 7);
    }
}
