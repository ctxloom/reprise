//! P4: sibling-run folding / re-roll (spec §5.3).
//!
//! Runs of ≥ `fold_min_repeats` consecutive sibling groups (period 1..=`MAX_PERIOD`, i.e. 1..=8)
//! that are identical under MaskedAll hashing (locals AND literals masked)
//! collapse into a `REPEAT` node whose children are the first period's
//! subtrees. The repeat count is deliberately NOT part of the structural
//! identity (label = LitBucket(Int)), so REPEAT×3 converges with REPEAT×4 and
//! with the rolled loop (via the AU special case in `au.rs`).

use crate::fingerprint::{HashMode, merkle_mode};
use crate::intern::{Kind, LabelInterner};
use crate::lang::LanguageProfile;
use crate::tree::{Bucket, Label, NormNode};

/// The two classifications folding needs — which node kinds hold a foldable sibling run,
/// and which are dispatch arms (fold but don't report, D30). Supplied by a
/// `LanguageProfile` for the historical path and by canonical-IR predicates for the IR
/// path, so the fold algorithm itself is written once. `Kind`-typed (interning-id-
/// conversion WP): both impls compare already-converted `NormNode`s.
pub trait FoldRules {
    fn is_list_kind(&self, kind: Kind) -> bool;
    fn is_dispatch_arm(&self, kind: Kind) -> bool;
}

impl FoldRules for &dyn LanguageProfile {
    fn is_list_kind(&self, kind: Kind) -> bool {
        LanguageProfile::is_list_kind(*self, kind)
    }
    fn is_dispatch_arm(&self, kind: Kind) -> bool {
        LanguageProfile::is_dispatch_arm(*self, kind)
    }
}

#[derive(Debug, Clone)]
pub struct RepeatFinding {
    pub byte_span: (u32, u32),
    pub count: u32,
    pub template_tokens: u32,
    /// MaskedAll structural hash of one period — the run's identity. Feeds the
    /// baseline fingerprint key (unit fingerprint, template hash) (spec §2).
    pub template_hash: u128,
    /// Sibling nodes per repetition (1..=`MAX_PERIOD`).
    pub period: u32,
    /// Literal-dominance raw material (the fold never sees source text): the leaf census of
    /// one period, whether local bindings differ across reps, and each rep's literal spans
    /// in pre-order (rep-major) — `unit::repeat_findings` resolves the spans to text.
    pub census: crate::litdom::LeafCensus,
    pub locals_vary: bool,
    pub rep_lit_spans: Vec<Vec<(u32, u32)>>,
}

const MAX_PERIOD: usize = 8;

pub fn fold_repeats(
    node: NormNode,
    profile: &dyn LanguageProfile,
    min_repeats: usize,
    findings: &mut Vec<RepeatFinding>,
    li: &LabelInterner,
) -> NormNode {
    fold_repeats_with(node, &profile, min_repeats, findings, li)
}

/// Fold sibling-run repeats using an explicit [`FoldRules`] — the historical path passes a
/// `LanguageProfile`; the IR path passes canonical-kind rules ([`crate::ir::fold_rules`]).
pub fn fold_repeats_with(
    node: NormNode,
    rules: &dyn FoldRules,
    min_repeats: usize,
    findings: &mut Vec<RepeatFinding>,
    li: &LabelInterner,
) -> NormNode {
    let mut node = node;
    node.children = node
        .children
        .into_iter()
        .map(|c| fold_repeats_with(c, rules, min_repeats, findings, li))
        .collect();
    if !rules.is_list_kind(node.kind) || node.children.len() < min_repeats {
        return node;
    }

    let hashes: Vec<u128> = node
        .children
        .iter()
        .map(|c| merkle_mode(c, HashMode::MaskedAll, li))
        .collect();
    let n = node.children.len();
    let mut out: Vec<NormNode> = Vec::with_capacity(n);
    let mut children: Vec<Option<NormNode>> = node.children.into_iter().map(Some).collect();
    let mut i = 0;
    while i < n {
        let mut folded = false;
        for period in 1..=MAX_PERIOD.min((n - i) / min_repeats) {
            let mut reps = 1;
            while i + (reps + 1) * period <= n
                && (0..period).all(|j| hashes[i + reps * period + j] == hashes[i + j])
            {
                reps += 1;
            }
            if reps >= min_repeats {
                // Dispatch tables (all template nodes are match/case arms)
                // fold but are not FINDINGS — an enum→value table is
                // idiomatic, not actionable duplication (D30).
                let finding = !(0..period)
                    .all(|j| rules.is_dispatch_arm(children[i + j].as_ref().unwrap().kind));
                let dominance = finding.then(|| {
                    let reps_nodes: Vec<Vec<&NormNode>> = (0..reps)
                        .map(|r| {
                            (0..period)
                                .map(|j| children[i + r * period + j].as_ref().unwrap())
                                .collect()
                        })
                        .collect();
                    let census = crate::litdom::census(reps_nodes[0].iter().copied());
                    let mut first_locals = Vec::new();
                    crate::litdom::local_seq(reps_nodes[0].iter().copied(), &mut first_locals);
                    let mut rep_lit_spans = Vec::with_capacity(reps);
                    let mut locals_vary = false;
                    let mut locals = Vec::new();
                    for rep in &reps_nodes {
                        let mut spans = Vec::new();
                        crate::litdom::literal_spans(rep.iter().copied(), &mut spans);
                        rep_lit_spans.push(spans);
                        locals.clear();
                        crate::litdom::local_seq(rep.iter().copied(), &mut locals);
                        locals_vary |= locals != first_locals;
                    }
                    (census, locals_vary, rep_lit_spans)
                });
                let template: Vec<NormNode> = (0..period)
                    .map(|j| children[i + j].take().unwrap())
                    .collect();
                let start = template[0].span.0;
                let end = children[i + reps * period - 1]
                    .as_ref()
                    .map(|c| c.span.1)
                    .unwrap_or(template.last().unwrap().span.1);
                let template_tokens: u32 = template.iter().map(NormNode::token_count).sum();
                let mut buf = Vec::with_capacity(16 * period);
                for h in &hashes[i..i + period] {
                    buf.extend_from_slice(&h.to_le_bytes());
                }
                if let Some((census, locals_vary, rep_lit_spans)) = dominance {
                    findings.push(RepeatFinding {
                        byte_span: (start, end),
                        count: reps as u32,
                        template_tokens,
                        template_hash: xxhash_rust::xxh3::xxh3_128(&buf),
                        period: period as u32,
                        census,
                        locals_vary,
                        rep_lit_spans,
                    });
                }
                let repeat = NormNode::new("REPEAT", None, (start, end), template)
                    .with_label(Label::LitBucket(Bucket::Int));
                out.push(repeat);
                i += reps * period;
                folded = true;
                break;
            }
        }
        if !folded {
            out.push(children[i].take().unwrap());
            i += 1;
        }
    }
    node.children = out;
    node
}
