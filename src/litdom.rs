//! Literal dominance — how much of a matched region's *distinguishing* content is
//! literal values that normalization erased (spec §5.2.5 buckets every literal off the
//! keep-list to `Label::LitBucket`, so two regions that differ ONLY in their literals hash
//! equal).
//!
//! Two consumers:
//!
//! - the fold (`fold::fold_repeats_with`): a run's reps are `MaskedAll`-equal, so the only
//!   things that can differ between them are literal values and local identities — this
//!   module counts which of the two actually varies. The `internal-repeat` report gate
//!   drops a single-statement run whose reps differ only in literals (a literal table,
//!   D73).
//! - cross-unit groups (any tier): [`group_divergence`], the same census over each member's
//!   region, compared across members — the literal-divergence measure a group-level gate
//!   would consume. No gate consumes it yet; D73 records its measured reach.
//!
//! Every function here reads the normalized tree plus the original source (for literal
//! TEXT — a bucketed literal carries no value, only its span). Nothing here hashes.

use crate::intern::Kind;
use crate::tree::{Label, NormNode};
use std::sync::LazyLock;

static REPEAT: LazyLock<Kind> = LazyLock::new(|| Kind::intern("REPEAT"));

/// A folded `REPEAT` node carries `LitBucket(Int)` as its (count-free) label — structure,
/// not a literal, so it is excluded from every literal count here.
fn is_literal_bucket(n: &NormNode) -> bool {
    matches!(n.label, Some(Label::LitBucket(_))) && n.kind != *REPEAT
}

/// Leaf census of a region: how many of its normalized tokens are literals, locals and
/// external names. `tokens` is [`NormNode::token_count`] (one token per node, D1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LeafCensus {
    pub tokens: u32,
    /// `LitBucket` + `LitKept` leaves.
    pub literals: u32,
    /// `LitBucket` leaves only — the ones whose value normalization erased.
    pub erased_literals: u32,
    pub locals: u32,
    pub externals: u32,
}

/// Census of every node in `nodes` (and their subtrees).
pub fn census<'a>(nodes: impl IntoIterator<Item = &'a NormNode>) -> LeafCensus {
    let mut c = LeafCensus::default();
    for n in nodes {
        walk_census(n, &mut c);
    }
    c
}

fn walk_census(n: &NormNode, c: &mut LeafCensus) {
    c.tokens += 1;
    match &n.label {
        Some(Label::LitBucket(_)) if is_literal_bucket(n) => {
            c.literals += 1;
            c.erased_literals += 1;
        }
        Some(Label::LitKept(_)) => c.literals += 1,
        Some(Label::Local(_)) => c.locals += 1,
        Some(Label::External(_)) => c.externals += 1,
        _ => {}
    }
    for ch in &n.children {
        walk_census(ch, c);
    }
}

/// Pre-order byte spans of every literal leaf (`LitBucket` AND `LitKept`) under `nodes`.
/// Both kinds hash to the same `M` under `HashMode::MaskedAll`, so a fold run's reps can
/// differ in either: an unrolled `state[0]`/`state[1]`/`state[2]` mixes kept `0`/`1` with a
/// bucketed `2`, and comparing only the bucketed ones would misalign the reps.
pub fn literal_spans<'a>(nodes: impl IntoIterator<Item = &'a NormNode>, out: &mut Vec<(u32, u32)>) {
    fn walk(n: &NormNode, out: &mut Vec<(u32, u32)>) {
        if is_literal_bucket(n) || matches!(n.label, Some(Label::LitKept(_))) {
            out.push(n.span);
        }
        for ch in &n.children {
            walk(ch, out);
        }
    }
    for n in nodes {
        walk(n, out);
    }
}

/// Pre-order `Local` indices under `nodes` — two regions with equal sequences bind the
/// same locals in the same places.
pub fn local_seq<'a>(nodes: impl IntoIterator<Item = &'a NormNode>, out: &mut Vec<u32>) {
    fn walk(n: &NormNode, out: &mut Vec<u32>) {
        if let Some(Label::Local(i)) = n.label {
            out.push(i);
        }
        for ch in &n.children {
            walk(ch, out);
        }
    }
    for n in nodes {
        walk(n, out);
    }
}

/// Number of aligned literal positions whose source text differs across `regions` (each
/// region = its erased literals' texts in pre-order). `None` when the regions are not
/// aligned (different literal counts — only a near-tier group can be unaligned).
pub fn varying_literal_positions(regions: &[Vec<&str>]) -> Option<u32> {
    let first = regions.first()?;
    if regions.iter().any(|r| r.len() != first.len()) {
        return None;
    }
    Some(
        (0..first.len())
            .filter(|&p| regions.iter().any(|r| r[p] != first[p]))
            .count() as u32,
    )
}

/// The literal-dominance measure of a set of aligned regions (a fold run's reps, or an
/// exact-tier group's members).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LiteralDominance {
    /// Census of ONE region (a fold period / one member).
    pub census: LeafCensus,
    /// Aligned literal positions whose text differs across the regions.
    pub varying_literals: u32,
    /// Do the regions differ in anything OTHER than literal values (local bindings)?
    pub varies_beyond_literals: bool,
}

impl LiteralDominance {
    /// All of the regions' variance is erased literals: equal after erasure in every
    /// local, and some literal differs. "A table of data, written as code."
    pub fn literal_only(&self) -> bool {
        self.varying_literals > 0 && !self.varies_beyond_literals
    }
    /// Non-literal tokens of one region.
    pub fn nonliteral_tokens(&self) -> u32 {
        self.census.tokens - self.census.literals
    }
}

/// Literal dominance of `regions`, each a slice of sibling nodes, all `MaskedAll`-equal
/// (caller's precondition). `src` resolves literal spans to text.
pub fn dominance(regions: &[&[&NormNode]], src: &str) -> LiteralDominance {
    let census = regions
        .first()
        .map(|r| census(r.iter().copied()))
        .unwrap_or_default();
    let texts: Vec<Vec<&str>> = regions
        .iter()
        .map(|r| {
            let mut spans = Vec::new();
            literal_spans(r.iter().copied(), &mut spans);
            spans
                .iter()
                .map(|&(a, b)| src.get(a as usize..b as usize).unwrap_or(""))
                .collect()
        })
        .collect();
    let locals: Vec<Vec<u32>> = regions
        .iter()
        .map(|r| {
            let mut v = Vec::new();
            local_seq(r.iter().copied(), &mut v);
            v
        })
        .collect();
    LiteralDominance {
        census,
        varying_literals: varying_literal_positions(&texts).unwrap_or(0),
        varies_beyond_literals: locals.iter().any(|l| *l != locals[0]),
    }
}

/// [`varying_literal_positions`] over per-region literal SPANS resolved against `src`.
pub fn varying_from_spans(regions: &[Vec<(u32, u32)>], src: &str) -> Option<u32> {
    let texts: Vec<Vec<&str>> = regions
        .iter()
        .map(|r| {
            r.iter()
                .map(|&(a, b)| src.get(a as usize..b as usize).unwrap_or(""))
                .collect()
        })
        .collect();
    varying_literal_positions(&texts)
}

/// Cross-unit literal divergence of a GROUP (any tier): how many of the members' literal
/// positions differ, relative to the smallest member's token count. This is the measure a
/// near/exact-tier gate would consume — "count erased literals toward divergence". Aligned members (exact tiers: equal literal counts) compare position by
/// position; unaligned members (near tier) fall back to the worst multiset difference of
/// any member against member 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct LiteralDivergence {
    /// Smallest member's normalized token count.
    pub tokens: u32,
    pub varying_literals: u32,
    pub aligned: bool,
}

impl LiteralDivergence {
    /// `varying_literals / tokens` — the D that D73 measured across the labelled tiers.
    pub fn share(&self) -> f64 {
        if self.tokens == 0 {
            0.0
        } else {
            f64::from(self.varying_literals) / f64::from(self.tokens)
        }
    }
}

/// [`LiteralDivergence`] of `members` (each a slice of the member region's top nodes), with
/// `srcs[i]` the source text member `i`'s spans index into.
pub fn group_divergence(members: &[&[&NormNode]], srcs: &[&str]) -> LiteralDivergence {
    let tokens = members
        .iter()
        .map(|m| census(m.iter().copied()).tokens)
        .min()
        .unwrap_or(0);
    let texts: Vec<Vec<&str>> = members
        .iter()
        .zip(srcs)
        .map(|(m, src)| {
            let mut sp = Vec::new();
            literal_spans(m.iter().copied(), &mut sp);
            sp.iter()
                .map(|&(a, b)| src.get(a as usize..b as usize).unwrap_or(""))
                .collect()
        })
        .collect();
    if let Some(v) = varying_literal_positions(&texts) {
        return LiteralDivergence {
            tokens,
            varying_literals: v,
            aligned: true,
        };
    }
    let mut worst = 0u32;
    if let Some(first) = texts.first() {
        for other in &texts[1..] {
            let mut pool: std::collections::HashMap<&str, i32> = std::collections::HashMap::new();
            for t in other {
                *pool.entry(t).or_default() += 1;
            }
            let mut d = 0;
            for t in first {
                let e = pool.entry(t).or_default();
                if *e > 0 {
                    *e -= 1;
                } else {
                    d += 1;
                }
            }
            worst = worst.max(d);
        }
    }
    LiteralDivergence {
        tokens,
        varying_literals: worst,
        aligned: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intern::LabelInterner;
    use crate::tree::Bucket;

    fn lit(span: (u32, u32), kept: Option<&str>, li: &LabelInterner) -> NormNode {
        let label = match kept {
            Some(t) => Label::LitKept(li.intern(t)),
            None => Label::LitBucket(Bucket::Int),
        };
        NormNode::new("Lit", None, span, Vec::new()).with_label(label)
    }
    fn local(i: u32) -> NormNode {
        NormNode::new("Var", None, (0, 0), Vec::new()).with_label(Label::Local(i))
    }
    fn call(children: Vec<NormNode>) -> NormNode {
        NormNode::new("Call", None, (0, 0), children)
    }

    /// `state[0]` / `state[1]` / `state[2]`: kept `0`/`1` and a bucketed `2` must align as ONE
    /// varying literal position (both hash `M` under MaskedAll), not misalign the reps.
    #[test]
    fn kept_and_bucketed_literals_align_across_reps() {
        let li = LabelInterner::new();
        let src = "0 1 2";
        let reps = [
            call(vec![local(0), lit((0, 1), Some("0"), &li)]),
            call(vec![local(0), lit((2, 3), Some("1"), &li)]),
            call(vec![local(0), lit((4, 5), None, &li)]),
        ];
        let regions: Vec<Vec<&NormNode>> = reps.iter().map(|r| vec![r]).collect();
        let slices: Vec<&[&NormNode]> = regions.iter().map(Vec::as_slice).collect();
        let d = dominance(&slices, src);
        assert_eq!(d.varying_literals, 1);
        assert!(!d.varies_beyond_literals);
        assert!(d.literal_only());
    }

    /// A rep that binds a different local is NOT literal-only, whatever its literals do.
    #[test]
    fn varying_locals_are_variance_beyond_literals() {
        let li = LabelInterner::new();
        let src = "7 8";
        let reps = [
            call(vec![local(0), lit((0, 1), None, &li)]),
            call(vec![local(1), lit((2, 3), None, &li)]),
        ];
        let regions: Vec<Vec<&NormNode>> = reps.iter().map(|r| vec![r]).collect();
        let slices: Vec<&[&NormNode]> = regions.iter().map(Vec::as_slice).collect();
        let d = dominance(&slices, src);
        assert!(d.varies_beyond_literals);
        assert!(!d.literal_only());
    }

    /// A folded REPEAT's `LitBucket(Int)` count label is structure, not a literal.
    #[test]
    fn repeat_label_is_not_counted_as_a_literal() {
        let r = NormNode::new("REPEAT", None, (0, 0), vec![local(0)])
            .with_label(Label::LitBucket(Bucket::Int));
        let c = census([&r]);
        assert_eq!((c.literals, c.erased_literals, c.tokens), (0, 0, 2));
    }

    /// Two members whose literal positions align: the differing ones are counted, the share
    /// is over the smaller member's tokens. Unequal literal counts fall back to the multiset
    /// difference and say so.
    #[test]
    fn group_divergence_counts_differing_aligned_literals() {
        let li = LabelInterner::new();
        let (src_a, src_b) = ("1 2", "1 9 4");
        let a = call(vec![lit((0, 1), None, &li), lit((2, 3), None, &li)]);
        let b = call(vec![lit((0, 1), None, &li), lit((2, 3), None, &li)]);
        let d = group_divergence(&[&[&a], &[&b]], &[src_a, src_b]);
        assert_eq!((d.tokens, d.varying_literals, d.aligned), (3, 1, true));
        assert!((d.share() - 1.0 / 3.0).abs() < 1e-9);
        let c = call(vec![
            lit((0, 1), None, &li),
            lit((2, 3), None, &li),
            lit((4, 5), None, &li),
        ]);
        let d = group_divergence(&[&[&a], &[&c]], &[src_a, src_b]);
        assert!(!d.aligned);
        assert_eq!(d.varying_literals, 1);
    }
}
