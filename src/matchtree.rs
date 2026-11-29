//! P7 tree tier (spec §5.6): candidate retrieval (§5.5.4 landmark pairs — the §7.4(b)
//! rivalry winner), offset-histogram verification, then anti-unification.
//!
//! Retrieval is the landmark retriever ALONE: **one candidate set, never a union.**
//! `bag_set` is NOT a retrieval layer — it is a standalone bench-only helper
//! (`matchtree::bag_set`) computed by the retrieval bake-off's comparison retrievers
//! (`examples/bakeoff.rs`), not read by [`Landmark`] itself, and no longer part of
//! `UnitDigest` (dead weight in production — 211 MB / 1.7% at drivers scale, zero
//! production readers — eliminated; see `digest-bounding.md`, task `pink-list`).
//! Every offset-sorted subtree peak is admitted into the landmark
//! constellation; there is no document-frequency gate on peaks (D51 — the historical
//! rarity gate never bound in practice and is deleted, not tuned).
//!
//! Phase 3: inline-expanded variants
//! (spec §5.4) enter retrieval alongside plain units; a verified pair
//! involving a variant becomes tier `inline-assisted`, reported against the
//! variants' base units, with the D3 tautology filter applied.

use crate::au::{self, AuOutcome};
use crate::config::Config;
use crate::fingerprint::{self, HashMode, Subtree};
use crate::lang::Lang;
use crate::report::Tier;
use crate::unit::{Unit, base_of};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::Path;

pub struct NearGroup {
    /// Base-resolved member unit indices (a variant reports as its base).
    pub member_units: Vec<usize>,
    pub tier: Tier,
    pub template: String,
    /// Merkle hash of the group template tree — the stable baseline key for
    /// near/inline groups (spec §2/§6.1 `partialFingerprints`).
    pub template_hash: u128,
    pub template_tokens: u32,
    /// Seam C: token mass of recognized boilerplate idioms in the AU template
    /// (`ir::substance`). Discounts the ranking value only — hash-neutral.
    pub template_boilerplate: u32,
    pub divergence: f64,
    /// Inline chains of the participating variants (InlineAssisted only).
    pub inline_chains: Vec<String>,
    /// Caller-own evidence of the representative pair (`au::OriginCounts::caller_tokens`)
    /// and its aligned total. For InlineAssisted these are the group's source-present
    /// size and the ranking discount (`group::caller_value_tokens`); plain tiers carry no
    /// spliced text and report `template_tokens` instead.
    pub caller_tokens: u32,
    pub aligned_tokens: u32,
    /// Max `source_divergence` over the group's pairs (the `divergence` analog).
    pub source_divergence: f64,
}

#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct RetrievalStats {
    // With a single retriever, `candidates_total == candidates_landmark` and "verified
    // only by landmark" == `verified_pairs`, both BY CONSTRUCTION — so neither is a
    // counter worth carrying.
    //
    // INVARIANT: a second candidate layer, if one is ever added here, MUST ship with a
    // unique-yield counter. A layer whose marginal contribution over the layers it runs
    // beside is not a live, per-scan number cannot be shown to earn its keep — and an
    // always-on join that yields nothing is indistinguishable from one that yields
    // everything until someone counts.
    pub candidates_landmark: usize,
    /// Landmark candidates dropped by the coverage-fraction gate (§0.3): the
    /// recall-neutral pre-AU flood cut. Reported so the gate's marginal effect is
    /// a live number, not an assumption.
    pub candidates_landmark_coverage_gated: usize,
    pub candidates_total: usize,
    /// Filter-cascade rejections, split per filter so the funnel decomposes (the
    /// short-circuiting AND attributes each reject to the FIRST filter that failed).
    pub offset_histogram_rejected: usize,
    pub htree_rejected: usize,
    /// Pairs that cleared every filter but exceeded `max_divergence` at anti_unify.
    pub divergence_rejected: usize,
    /// Inline-pair verify survivors rejected because their caller-own aligned evidence
    /// (`au::OriginCounts::caller_tokens`) fell below `Config::inline_caller_floor`.
    pub inline_caller_floor_rejected: usize,
    /// Inline-pair survivors whose source-present divergence
    /// (`au::AuOutcome::source_divergence`) exceeded `max_divergence`.
    pub inline_source_divergence_rejected: usize,
    /// Pairs that cleared the filter cascade AND the divergence gate (counted at the
    /// one point — pre-acceptance — for both the plain and the inline path, so it is
    /// the true verify-survivor count, not the post-acceptance subset).
    pub verified_pairs: usize,
    /// Total constellation hashes across every unit — the landmark index's size, and the
    /// largest memory row in a large scan. Directly governed by `retrieval.landmark_fan_out`.
    pub landmark_index_size: usize,
    /// Rare peaks admitted by the rarity gate, summed over units — the seed count the
    /// constellation index is built from (`landmark_index_size ≈ fan_out × this`, less
    /// dedup and the per-unit tail). Counted because the index is the largest single
    /// resident row at scale, and the peaks-per-token ratio is what makes its size
    /// predictable from a scan's token count — the link a memory investigation needs
    /// measured rather than assumed.
    pub landmark_admitted_peaks: usize,
}

/// Per-unit retrieval substrate, shared by every `Retriever` (candidate
/// generation) and the verify chain. Retriever-specific indexes (e.g. the
/// landmark constellation hashes) are built inside the retriever from this
/// substrate, not stored here — the substrate stays neutral.
///
/// Since the fused digest pass (`crate::digest`), the substrate itself lives in
/// each unit's [`crate::digest::UnitDigest`] (computed once, at unit creation);
/// a `RepData` BORROWS it rather than recomputing from the tree — near tier no
/// longer reads `Unit::tree` outside `anti_unify`, and building reps costs a
/// pointer copy, not a walk.
pub struct RepData<'d> {
    unit_idx: usize,
    /// Subtree hash → (pre-order offsets, tree depths), the two parallel per
    /// hash and in ascending-offset order, sorted by hash: the verify cascade
    /// intersects two of these by a single linear merge, no hashing (M3b/D22 —
    /// the per-candidate HashMap probes dominated 500k-LOC scans). Offsets feed
    /// the Shazam offset-delta diagonal; depths feed the H-tree-verify depth-delta
    /// criterion (§0.5) — both derived from the one shared-subtree evidence pass.
    offsets: std::borrow::Cow<'d, SubtreeOffsets>,
}

impl<'d> RepData<'d> {
    /// Index into the `units` slice this rep was built from.
    pub fn unit_idx(&self) -> usize {
        self.unit_idx
    }
    /// Hash → (pre-order offsets, tree depths) inventory, sorted by hash, the two
    /// parallel per hash. The verify substrate; also the source a retriever derives
    /// rare peaks / an ordered subtree stream from.
    pub fn offsets(&self) -> &SubtreeOffsets {
        &self.offsets
    }
}

/// A histogram-and-AU-verified pair, keyed on unit indices.
struct VerifiedPair {
    a: usize,
    b: usize,
    outcome: AuOutcome,
    chains: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn find_near_groups(
    units: &[Unit],
    digests: Option<&[crate::digest::UnitDigest]>,
    cfg: &Config,
    stats: &mut RetrievalStats,
    exact_pairs: &HashSet<(usize, usize)>,
    tree_pack: Option<&crate::pack::Pack<crate::tree::NormNode>>,
    li: &crate::intern::LabelInterner,
    spill_dir: Option<&Path>,
) -> Vec<NearGroup> {
    let mut groups = Vec::new();
    let langs: HashSet<Lang> = units.iter().map(|u| u.lang).collect();
    let mut langs: Vec<Lang> = langs.into_iter().collect();
    langs.sort();
    for lang in langs {
        groups.extend(near_groups_for_lang(
            units,
            digests,
            lang,
            cfg,
            stats,
            exact_pairs,
            tree_pack,
            li,
            spill_dir,
        ));
    }
    groups
}

/// Build the shared per-unit retrieval substrate for one language: one [`RepData`]
/// per eligible unit (token floor met, one representative per exact fingerprint).
/// This is the neutral input every [`Retriever`] and the verify chain read; it is
/// public so the retrieval bake-off races the REAL substrate + real retrievers,
/// not a reconstruction. Returns fewer than 2 reps when there is nothing to pair.
/// Over the memory gate the substrate is BORROWED from the units' fused digests
/// (index-aligned with `units`, carrying [`rep_substrate`] computed at digest
/// time — trees may already be spilled); under the gate there are no digests and
/// the substrate is computed here from the resident trees, exactly as before the
/// memory work (same [`rep_substrate`], zero new work for the common case — P2).
pub fn build_reps<'d>(
    units: &[Unit],
    digests: Option<&'d [crate::digest::UnitDigest]>,
    lang: Lang,
    cfg: &Config,
    li: &crate::intern::LabelInterner,
) -> Vec<RepData<'d>> {
    let floor = cfg.min_unit_floor();
    // One representative per exact fingerprint (exact tiers own equal units;
    // plain units precede variants in `units`, so a variant that exactly
    // matches a plain unit defers to the inline-exact grouping).
    let mut seen_fp = HashSet::new();
    let eligible: Vec<usize> = units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.lang == lang && u.token_count >= floor)
        .filter(|(_, u)| seen_fp.insert(u.fingerprint))
        .map(|(idx, _)| idx)
        .collect();
    match digests {
        Some(digests) => eligible
            .into_iter()
            .map(|idx| RepData {
                unit_idx: idx,
                offsets: std::borrow::Cow::Borrowed(&digests[idx].offsets),
            })
            .collect(),
        None => eligible
            .par_iter()
            .map(|&idx| {
                let offsets = rep_substrate(units[idx].tree.expect_resident(), li);
                RepData {
                    unit_idx: idx,
                    offsets: std::borrow::Cow::Owned(offsets),
                }
            })
            .collect(),
    }
}

/// Subtree hash → (pre-order offsets, tree depths) inventory, sorted by hash — the
/// verify-substrate half of a rep (see [`RepData::offsets`]). CSR (compressed sparse
/// row) layout: one entry per DISTINCT hash in `hashes`, its occurrences' offsets and
/// depths living in the concatenated `offs`/`depths` arrays at
/// `offs[row_starts[i]..row_starts[i+1]]` / `depths[row_starts[i]..row_starts[i+1]]`.
/// Chosen because 88-89% of hashes are singletons (measured, `digest-bounding.md`):
/// the old `Vec<(u128, Vec<u32>, Vec<u16>)>` paid a 64-byte tuple + two heap Vec
/// allocations for as little as 6 bytes of payload per entry; this layout pays ~20
/// bytes (16 B hash + 4 B row-start) per entry and four heap allocations per UNIT
/// (not per entry).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SubtreeOffsets {
    /// Distinct hashes, strictly ascending, deduplicated — one per row. Same content
    /// and order as the old Vec's first tuple element, walked in order.
    hashes: Vec<u128>,
    /// CSR row boundaries: `len() == hashes.len() + 1`, `row_starts[0] == 0`,
    /// strictly increasing (every hash has >= 1 occurrence by construction — a hash
    /// is only ever pushed into `hashes` when its first occurrence is seen),
    /// `row_starts[hashes.len()] == offs.len() == depths.len()`.
    row_starts: Vec<u32>,
    /// Occurrence offsets, concatenated in `hashes` order; within one hash's run,
    /// ascending (preserves the old per-entry `Vec<u32>`'s sortedness invariant,
    /// pinned by `tests/digest_oracle.rs`'s `offs.is_sorted()` assertion).
    offs: Vec<u32>,
    /// Occurrence depths, index-paired 1:1 with `offs` (`depths[k]` is the tree
    /// depth of the subtree at `offs[k]`) — same pairing the old inner
    /// `(Vec<u32>, Vec<u16>)` pair carried per entry.
    depths: Vec<u16>,
}

impl SubtreeOffsets {
    /// Number of distinct hashes (rows) — same meaning as the old `Vec::len()`.
    pub fn len(&self) -> usize {
        self.hashes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }
    /// The hash at row `i` (0-indexed, ascending order).
    pub fn hash(&self, i: usize) -> u128 {
        self.hashes[i]
    }
    /// This row's offsets and depths, index-paired — same shape as the old
    /// per-entry `(&[u32], &[u16])`.
    pub fn row(&self, i: usize) -> (&[u32], &[u16]) {
        let s = self.row_starts[i] as usize;
        let e = self.row_starts[i + 1] as usize;
        (&self.offs[s..e], &self.depths[s..e])
    }
    /// Iterates rows as `(hash, offsets, depths)` — a drop-in replacement for the old
    /// `.iter()` over `&(u128, Vec<u32>, Vec<u16>)`, except `hash` is now returned by
    /// value (`u128: Copy`) instead of by reference.
    pub fn iter(&self) -> impl Iterator<Item = (u128, &[u32], &[u16])> + '_ {
        (0..self.hashes.len()).map(move |i| {
            let (offs, depths) = self.row(i);
            (self.hashes[i], offs, depths)
        })
    }
}

/// One unit's near-tier verify substrate — the [`RepData::offsets`] this pair carries —
/// from its canonical tree. Lifted verbatim out of [`build_reps`] so the fused digest
/// pass ([`crate::digest`]) and `build_reps` share the ONE implementation (the digest
/// invariant: existing functions, never a reimplementation).
pub fn rep_substrate(
    tree: &crate::tree::NormNode,
    li: &crate::intern::LabelInterner,
) -> SubtreeOffsets {
    // Floor 3 (small units would otherwise starve the histogram vote count).
    let inv: Vec<Subtree> = fingerprint::subtree_inventory(tree, 3, HashMode::MaskedLocals, li);
    // Pre-order depth per node offset (same numbering as `walk_inventory`:
    // node before children), so each subtree's root depth is `depths[offset]`.
    let depth_by_offset = preorder_depths(tree);
    // (hash, offset, depth) sorted by hash then offset — depth rides the
    // offset it belongs to so the two stay paired through the grouping.
    let mut flat: Vec<(u128, u32, u16)> = inv
        .iter()
        .map(|s| (s.hash, s.offset, depth_by_offset[s.offset as usize]))
        .collect();
    flat.sort_unstable();
    let mut hashes: Vec<u128> = Vec::new();
    let mut row_starts: Vec<u32> = Vec::new();
    let mut offs: Vec<u32> = Vec::with_capacity(flat.len());
    let mut depths: Vec<u16> = Vec::with_capacity(flat.len());
    for (h, o, d) in flat {
        if hashes.last() != Some(&h) {
            hashes.push(h);
            row_starts.push(offs.len() as u32);
        }
        offs.push(o);
        depths.push(d);
    }
    row_starts.push(offs.len() as u32);
    hashes.shrink_to_fit();
    row_starts.shrink_to_fit();
    SubtreeOffsets {
        hashes,
        row_starts,
        offs,
        depths,
    }
}

/// Floor-`bag_min_subtree_tokens` deduplicated subtree-hash set, sorted ascending —
/// dev-only substrate for the retrieval bake-off's comparison retrievers
/// (`examples/bakeoff.rs`: `minhash-lsh`, `sourcerer-rare`). The production landmark
/// retriever never reads this (it reads [`RepData::offsets`] directly). Lifted out of
/// [`rep_substrate`] when `bag_set` was dropped from `UnitDigest` — it was computed for
/// every unit but had zero production readers (`digest-bounding.md`, task `pink-list`).
pub fn bag_set(
    tree: &crate::tree::NormNode,
    cfg: &Config,
    li: &crate::intern::LabelInterner,
) -> Vec<u128> {
    let inv: Vec<Subtree> = fingerprint::subtree_inventory(tree, 3, HashMode::MaskedLocals, li);
    let mut bag_set: Vec<u128> = inv
        .iter()
        .filter(|s| s.tokens >= cfg.thresholds.bag_min_subtree_tokens)
        .map(|s| s.hash)
        .collect();
    bag_set.sort_unstable();
    bag_set.dedup();
    bag_set
}

#[allow(clippy::too_many_arguments)]
fn near_groups_for_lang(
    units: &[Unit],
    digests: Option<&[crate::digest::UnitDigest]>,
    lang: Lang,
    cfg: &Config,
    stats: &mut RetrievalStats,
    exact_pairs: &HashSet<(usize, usize)>,
    tree_pack: Option<&crate::pack::Pack<crate::tree::NormNode>>,
    li: &crate::intern::LabelInterner,
    spill_dir: Option<&Path>,
) -> Vec<NearGroup> {
    let debug_timing = std::env::var_os("REPRISE_TIMING").is_some();
    let mut t = std::time::Instant::now();
    let mut mark = |label: &str| {
        if debug_timing {
            eprintln!("  near[{lang:?}] {label}: {}ms", t.elapsed().as_millis());
        }
        t = std::time::Instant::now();
    };

    let reps = build_reps(units, digests, lang, cfg, li);
    if reps.len() < 2 {
        return Vec::new();
    }

    mark("reps");
    // ---- candidate retrieval (the swappable `Retriever`, default `Landmark`) ----
    // Candidate generation only — the verify chain below is identical for whichever
    // retriever proposes the pairs.
    //
    // ONE candidate set. There is no second layer to union with: the retriever's output IS
    // the candidate set.
    //
    // `bag_set` is NOT a candidate layer: it is a standalone bench-only helper
    // (`matchtree::bag_set`), used only by the retrieval bake-off's comparison
    // retrievers, not by [`Landmark`], and no longer part of `UnitDigest`.
    let mut candidates: BTreeSet<(usize, usize)> = BTreeSet::new();
    if cfg.retrieval.landmark_pairs {
        let retriever = select_retriever(cfg.retrieval.retriever, spill_dir);
        candidates.extend(retriever.candidates(&reps, cfg, stats));
    }
    stats.candidates_total += candidates.len();
    mark("pair-counting");

    // ---- verify: [`verify_pair`] (the `retrieval.filters` cascade, then anti_unify). Plain
    // pairs first, then variant pairs (inline pairs are excluded when a stronger tier
    // already grouped the bases, which needs the plain outcomes known). Verification
    // is per-pair independent — parallelized with order-preserving collects, so
    // grouping stays deterministic. `coverage` already ran in the landmark retriever
    // (its landmark-candidacy-scoped phase); the remaining filters run here. ----
    let verify =
        |i: usize, j: usize| verify_pair(units, tree_pack, &reps[i], &reps[j], lang, cfg, li);

    let mut plain_cands: Vec<(usize, usize)> = Vec::new();
    let mut inline_cands: Vec<(usize, usize)> = Vec::new();
    for &(i, j) in &candidates {
        let (ua, ub) = (reps[i].unit_idx, reps[j].unit_idx);
        if !size_gate_passes(units[ua].token_count, units[ub].token_count, cfg) {
            continue;
        }
        if units[ua].variant.is_some() || units[ub].variant.is_some() {
            inline_cands.push((i, j));
        } else {
            plain_cands.push((i, j));
        }
    }

    let mut accepted: Vec<VerifiedPair> = Vec::new();
    let mut weak: Vec<VerifiedPair> = Vec::new();
    let plain_verified: Vec<PairVerdict> =
        plain_cands.par_iter().map(|&(i, j)| verify(i, j)).collect();
    for (&(i, j), v) in plain_cands.iter().zip(plain_verified) {
        let outcome = match v {
            PairVerdict::FilterRejected(name) => {
                record_filter_reject(stats, name);
                continue;
            }
            PairVerdict::DivergenceRejected => {
                stats.divergence_rejected += 1;
                continue;
            }
            PairVerdict::Verified(outcome) => outcome,
        };
        stats.verified_pairs += 1;
        let pair = VerifiedPair {
            a: reps[i].unit_idx,
            b: reps[j].unit_idx,
            outcome,
            chains: Vec::new(),
        };
        if is_accepted(&pair.outcome, cfg) {
            accepted.push(pair);
        } else {
            weak.push(pair);
        }
    }

    let plain_keys: HashSet<(usize, usize)> = accepted
        .iter()
        .map(|p| (p.a.min(p.b), p.a.max(p.b)))
        .collect();
    // Cheap exclusions first, then parallel histogram+AU, then the best
    // outcome per base pair (several variant pairings can map to one).
    inline_cands.retain(|&(i, j)| {
        let (ua, ub) = (reps[i].unit_idx, reps[j].unit_idx);
        let (ba, bb) = (base_of(units, ua), base_of(units, ub));
        if ba == bb {
            return false; // a unit never matches its own inlined variant (§5.6)
        }
        let key = (ba.min(bb), ba.max(bb));
        // A stronger tier already owns the pair, or it is a D3 tautology.
        !exact_pairs.contains(&key) && !plain_keys.contains(&key) && !tautological(units, ua, ub)
    });
    let inline_verified: Vec<PairVerdict> = inline_cands
        .par_iter()
        .map(|&(i, j)| verify(i, j))
        .collect();
    let mut inline_best: BTreeMap<(usize, usize), VerifiedPair> = BTreeMap::new();
    for (&(i, j), v) in inline_cands.iter().zip(inline_verified) {
        let outcome = match v {
            PairVerdict::FilterRejected(name) => {
                record_filter_reject(stats, name);
                continue;
            }
            PairVerdict::DivergenceRejected => {
                stats.divergence_rejected += 1;
                continue;
            }
            PairVerdict::Verified(outcome) => outcome,
        };
        // Count the verify-survivor here — pre-acceptance, the SAME point as the
        // plain path — so `verified_pairs` means the same thing on both paths.
        stats.verified_pairs += 1;
        // Near-normalized acceptance criteria; no weak demotion — a weak
        // inline match is noise, not a verbose-only finding.
        if !is_accepted(&outcome, cfg) {
            continue;
        }
        // Source-present scoring (D72): the match must stand on caller-own text, not on
        // a callee body both sides spliced (text that exists once).
        if outcome.origin.caller_tokens() < cfg.inline_caller_floor() {
            stats.inline_caller_floor_rejected += 1;
            continue;
        }
        // Similarity must stand on source-present text too: holes count only caller-own
        // nodes, and the basis drops text spliced on both sides.
        if outcome.source_divergence > cfg.thresholds.max_divergence {
            stats.inline_source_divergence_rejected += 1;
            continue;
        }
        let (ua, ub) = (reps[i].unit_idx, reps[j].unit_idx);
        let (ba, bb) = (base_of(units, ua), base_of(units, ub));
        let key = (ba.min(bb), ba.max(bb));
        let chains: Vec<String> = [ua, ub]
            .iter()
            .filter_map(|&u| units[u].chain_line())
            .collect();
        let better = inline_best
            .get(&key)
            .is_none_or(|prev| outcome.divergence < prev.outcome.divergence);
        if better {
            inline_best.insert(
                key,
                VerifiedPair {
                    a: ba,
                    b: bb,
                    outcome,
                    chains,
                },
            );
        }
    }

    mark("verify");
    // ---- union-find into clone classes ----
    let mut out = Vec::new();
    out.extend(build_groups(accepted, Tier::NearNormalized, units, li));
    out.extend(build_groups(
        inline_best.into_values().collect(),
        Tier::InlineAssisted,
        units,
        li,
    ));
    out.extend(build_groups(weak, Tier::WeakSimilarity, units, li));
    out
}

/// Candidate-generation seam (spec §5.5, §7.4b). A retriever reads the shared
/// [`RepData`] substrate and emits candidate rep-index pairs `(i, j)` with `i < j`
/// for the shared verify chain (`histogram_passes` → `anti_unify`). It is
/// candidate generation ONLY — it never verifies. Retrieval is post-fingerprint,
/// so which retriever runs is hash-neutral (it does not enter the extraction cache
/// key). The default is [`Landmark`]; the bake-off registers alternatives
/// (minhash-lsh, winnowing, sourcerer-rare) against this same trait so the bench
/// races real production code.
pub trait Retriever: Sync {
    /// Stable identifier, equal to the `retrieval.retriever` selector value.
    fn name(&self) -> &'static str;
    /// Candidate rep-index pairs `(i, j)`, `i < j`, drawn from the shared substrate.
    /// May update the retriever's own accounting in `stats` (candidate/index counts);
    /// must not touch verify counts (those belong to the shared verify chain).
    fn candidates(
        &self,
        reps: &[RepData],
        cfg: &Config,
        stats: &mut RetrievalStats,
    ) -> Vec<(usize, usize)>;
}

/// The full set of `retrieval.retriever` values the SHIPPING binary honors (for
/// load-time validation). The bake-off's entrants (minhash-lsh, winnowing,
/// sourcerer-rare) implement [`Retriever`] bench-side only — they are registered in
/// `examples/bakeoff.rs` and invoked directly there, never reachable through config —
/// so they are NOT valid config values. A key that accepts a name it then ignores is
/// a config that lies; the accepted set is exactly what [`select_retriever`] resolves.
/// Resolve the `retrieval.retriever` selector to a retriever.
fn select_retriever<'a>(
    kind: crate::config::RetrieverKind,
    spill_dir: Option<&'a Path>,
) -> Box<dyn Retriever + 'a> {
    match kind {
        crate::config::RetrieverKind::Landmark => Box::new(Landmark { spill_dir }),
    }
}

/// The §5.5.4 constellation retriever — the §7.4(b) rivalry winner and the default.
/// Offset-sorted subtree peaks are paired combinatorially with bucketed structural
/// offsets into landmark hashes; two units are candidates when they share ≥
/// `shared_landmarks_min` landmarks and clear the §0.3 coverage-fraction gate.
///
/// Every peak is admitted — there is no document-frequency gate here (D51). A prior
/// rarity gate capped a peak's corpus document frequency before admission, but
/// measurement showed it never bound in practice (it rejected 3 of 754,254 hashes on
/// a real corpus) and could not be tuned into a useful one: making it bind removed
/// real clone families (tight, low-divergence families of small units) at every
/// threshold, with no precision benefit — `df` says nothing about whether the pair an
/// anchor mints is real. Flood control belongs at the candidate level below (the
/// coverage-fraction gate), where pairwise evidence exists to weigh a match; a rarity
/// gate acts on anchors, before any pair can be weighed.
pub struct Landmark<'a> {
    /// Owner-partition spill directory for the join output (`None` ⇒ the in-memory
    /// path, byte-identical to pre-spill). Set by the scan to the resolved pack dir;
    /// small/under-gate scans and the bake-off pass `None`.
    pub spill_dir: Option<&'a Path>,
}

impl Retriever for Landmark<'_> {
    fn name(&self) -> &'static str {
        "landmark"
    }

    fn candidates(
        &self,
        reps: &[RepData],
        cfg: &Config,
        stats: &mut RetrievalStats,
    ) -> Vec<(usize, usize)> {
        // Landmark pairs (§5.5.4): offset-sorted subtree peaks paired combinatorially
        // with bucketed structural offsets. Built here from the shared substrate and
        // owned by the retriever (not stored on RepData).
        //
        // `fan_out` is CONFIG (`retrieval.landmark_fan_out`), not a constant: it sets the
        // size of the constellation index, which is the largest memory row in a large
        // scan and ~41–46% of near-phase wall.
        let fan_out = cfg.retrieval.landmark_fan_out;
        let admitted_peaks = std::sync::atomic::AtomicUsize::new(0);
        let landmarks: Vec<Vec<u128>> = reps
            .par_iter()
            .map(|rep| {
                let mut peaks: Vec<(u32, u128)> = rep
                    .offsets
                    .iter()
                    .flat_map(|(h, offs, _)| offs.iter().map(move |o| (*o, h)))
                    .collect();
                peaks.sort_unstable();
                admitted_peaks.fetch_add(peaks.len(), std::sync::atomic::Ordering::Relaxed);
                let mut lms = Vec::new();
                for i in 0..peaks.len() {
                    for j in i + 1..(i + 1 + fan_out).min(peaks.len()) {
                        let delta = (peaks[j].0 - peaks[i].0) / 8;
                        let mut buf = Vec::with_capacity(36);
                        buf.extend_from_slice(&peaks[i].1.to_le_bytes());
                        buf.extend_from_slice(&peaks[j].1.to_le_bytes());
                        buf.extend_from_slice(&delta.to_le_bytes());
                        lms.push(xxhash_rust::xxh3::xxh3_128(&buf));
                    }
                }
                // shared_count_pairs expects sorted, deduplicated hash lists.
                // The dedup is load-bearing, not hygiene: it is what makes
                // `(hash, owner)` globally unique, which is what lets the join
                // stream a range-partitioned group-by instead of materializing and
                // re-sorting every occurrence. Do not remove.
                lms.sort_unstable();
                lms.dedup();
                // dedup shrinks len, never capacity; these per-unit lists stay
                // resident through the whole join, so the slack is real peak.
                lms.shrink_to_fit();
                lms
            })
            .collect();

        let window = cfg.retrieval.owner_pair_window;
        // ≥4 shared pair hashes (was 2): the Phase-2 watch item fired at
        // 500k LOC — shared-2 admitted ~30x more candidates than survive
        // histogram verification (D22). True clones share constellations
        // (dozens of pairs; audio ID works from 1–2% of thousands), so the
        // recall cost is nil on the benchmark, measured per §7.4(b).
        let shared_landmarks_min = cfg.retrieval.shared_landmarks_min;
        // The `coverage` pipeline stage gates this landmark-scoped filter; its
        // threshold is `landmark_coverage_min`. Absent from the pipeline ⇒ off.
        let coverage_min = if coverage_active(cfg) {
            cfg.retrieval.landmark_coverage_min
        } else {
            0.0
        };
        stats.landmark_index_size += landmarks.iter().map(Vec::len).sum::<usize>();
        stats.landmark_admitted_peaks += admitted_peaks.load(std::sync::atomic::Ordering::Relaxed);
        let mut out = Vec::new();
        // The join streams `(pair, shared)` to this sink in ascending pair order
        // (whether in-memory or owner-partition-spilled — I3), so `out`'s push order,
        // the `stats` counter order, and every downstream byte are unchanged. The
        // closure borrows `landmarks` immutably (coverage gate) and `stats`/`out`
        // mutably; no other captures.
        shared_count_pairs(&landmarks, window, self.spill_dir, |(i, j), shared| {
            if shared < shared_landmarks_min {
                return;
            }
            // Coverage-fraction candidate gate (docs/substantiality-metric.md
            // §0.3): the shared constellation as a fraction of the smaller unit's
            // landmark set. A whole-unit clone covers most of each unit; a
            // coincidental boilerplate region covers little — exactly the flood
            // mechanism. Uses the FULL (df-uncapped) landmark intersection so the
            // gate is never MORE aggressive than the validated definition. Pre-AU, so it
            // saves the O(n·m) anti-unification on the coincidences it drops.
            //
            // The gate is UNCONDITIONAL: every candidate is coverage-exposed, with no
            // second layer to re-propose a pair it drops. Recall-neutral — leaving every
            // pair coverage-exposed produces byte-identical group sets on self/fs/net.
            if coverage_min > 0.0 {
                let denom = landmarks[i].len().min(landmarks[j].len()).max(1) as f64;
                let full_shared = intersect_count(&landmarks[i], &landmarks[j]);
                if (full_shared as f64) / denom < coverage_min {
                    stats.candidates_landmark_coverage_gated += 1;
                    return;
                }
            }
            stats.candidates_landmark += 1;
            out.push((i, j));
        });
        out
    }
}

/// D3 tautology filter, minimum viable rule: an inlined variant never groups
/// with the callee it inlined, nor with units exact-equal to that callee.
/// Extension (D18): a pair whose BASES are exact-equal is also suppressed —
/// the plain exact tier owns that pair, or the floor deliberately excluded
/// it, and equal bases inlining equal callees match by construction.
fn tautological(units: &[Unit], a: usize, b: usize) -> bool {
    let one_way = |x: usize, y: usize| -> bool {
        let Some(tag) = &units[x].variant else {
            return false;
        };
        let y_base = base_of(units, y);
        tag.base == y_base
            || tag.expanded_fps.contains(&units[y].fingerprint)
            || tag.expanded_fps.contains(&units[y_base].fingerprint)
    };
    let (ba, bb) = (base_of(units, a), base_of(units, b));
    units[ba].fingerprint == units[bb].fingerprint || one_way(a, b) || one_way(b, a)
}

/// Count of shared hashes between two sorted, deduplicated hash lists (a linear
/// merge). Used by the coverage-fraction gate: the FULL landmark intersection
/// (no df cap), matching the validated §0.3 coverage definition.
fn intersect_count(a: &[u128], b: &[u128]) -> usize {
    let (mut i, mut j, mut n) = (0usize, 0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                n += 1;
                i += 1;
                j += 1;
            }
        }
    }
    n
}

/// A hash owned by more than this many units is boilerplate, not signal: it is
/// skipped rather than exploded into a clique. Was a parameter; the bag layer that
/// passed the other value is deleted, so it is a constant.
const DF_CAP: usize = 50;

/// Shared-hash counts for all pairs (skipping hashes owned by more than `DF_CAP`
/// units). Sort-based (M3b/D22): at 500k-LOC scale the landmark index holds ~10⁸
/// hash occurrences, and both a HashMap-of-owner-lists index and a map per pair
/// event dominated the scan.
///
/// The join never materializes those occurrences. The obvious shape — push every
/// `(hash, owner)` into one `Vec<(u128, u32)>`, sort it, walk the runs — cost 3.375
/// GB at `drivers` (105.5M × 32 B; note `(u128, u32)` is **32 B**, not 20 —
/// `u128`'s 16-byte alignment makes 12 B of every entry pure padding), and it was
/// **a re-sort of data that is already sorted**: each `landmarks[i]` arrives sorted
/// and deduplicated. So we range-partition instead, and the big array never exists.
///
/// Why this is bit-identical to the sort-everything version, not merely close:
///
/// 1. Each unit's list is **deduplicated**, so an owner occurs at most once per
///    hash ⇒ every `(hash, owner)` key is **globally unique** ⇒ the ordering is a
///    strict total order, and the sort's output is uniquely determined (stability
///    cannot matter — there are no ties to break).
/// 2. `counts` is `sort(events)` followed by an adjacent-coalesce, so it is a
///    function of the **multiset** of events alone — the order in which hashes are
///    visited is not observable in the result.
/// 3. That multiset is fixed by each hash's ascending owner list, and the partition
///    key is a pure function of the hash, so **every occurrence of a hash lands in
///    exactly one partition**: no owner list is ever split, and each is assembled
///    complete.
///
/// Hence any partitioning of the hash space yields the identical event multiset and
/// therefore the identical `counts`. Verified byte-identical (SARIF `cmp` +
/// stats-stripped JSON) on `self`, `fs`, and `linux/drivers/net`, and pinned by
/// `partitioned_join_matches_monolithic_sort`.
///
/// The events/coalesce above are also scoped to **one partition at a time**, not
/// accumulated across the whole corpus: a pair's shared hashes are themselves
/// uniformly scattered across partitions (same reason a single hash's owner-run
/// lands in one partition — the key is a pure function of the hash), so each
/// partition's locally-coalesced counts are folded into a running total via
/// `merge_counts`, which SUMS counts on a matching pair key rather than
/// concatenating. See `shared_hash_split_across_partitions_sums_not_duplicates` for
/// the pinned counter-example.
/// Owner-partition spill of the join OUTPUT (the second D1 step). D1 partitioned
/// the join's *input* by hash and WP-B scoped the *event buffer* per hash-partition;
/// what still accumulated corpus-wide was the *output* `counts` (0.597 GB at drivers,
/// plus a ~0.8 GB `merge_counts` transient — both MEASURED, chief-rope Stage 1). This
/// routes each hash-partition's coalesced partials into owner-keyed files, then
/// coalesces one owner-partition at a time, so at most ONE owner-partition's tuples
/// are ever resident. Records are fixed-width 16 B LE `(u32 i, u32 j, u64 count)` —
/// `i`, `j` are unit indices (`u32` by construction, widened to `usize` on read-back).
///
/// The files live in a unique `TempDir` under the resolved pack dir (never tmpfs —
/// I5), auto-removed on drop, so an early return or panic cleans up too.
struct OwnerSpill {
    // Drop order: writers before `_tmp` so files close before the dir is removed.
    writers: Vec<std::io::BufWriter<std::fs::File>>,
    paths: Vec<std::path::PathBuf>,
    _tmp: tempfile::TempDir,
}

impl OwnerSpill {
    /// One file per owner-partition, created eagerly under a fresh subdir of `dir`.
    fn new(dir: &Path, owner_parts: usize) -> std::io::Result<Self> {
        let tmp = tempfile::Builder::new().prefix("join-").tempdir_in(dir)?;
        let mut writers = Vec::with_capacity(owner_parts);
        let mut paths = Vec::with_capacity(owner_parts);
        for q in 0..owner_parts {
            let p = tmp.path().join(format!("owner-{q}.bin"));
            writers.push(std::io::BufWriter::new(std::fs::File::create(&p)?));
            paths.push(p);
        }
        Ok(Self {
            writers,
            paths,
            _tmp: tmp,
        })
    }

    /// Append a partition's coalesced `partial` to the owner files. `partial` is
    /// sorted by pair key and `oq` is monotone in the smaller owner `i`, so each
    /// owner-partition's tuples are a CONTIGUOUS slice — split by scanning, not
    /// re-sorting. ENOSPC here is unrecoverable (partials are consumed streaming),
    /// so it panics with context, matching the tree pack's serialize stance.
    fn route(&mut self, partial: &[((usize, usize), usize)], oq: impl Fn(usize) -> usize) {
        let mut start = 0;
        while start < partial.len() {
            let q = oq(partial[start].0.0);
            let mut end = start;
            while end < partial.len() && oq(partial[end].0.0) == q {
                end += 1;
            }
            let w = &mut self.writers[q];
            for &((i, j), c) in &partial[start..end] {
                w.write_all(&(i as u32).to_le_bytes())
                    .and_then(|()| w.write_all(&(j as u32).to_le_bytes()))
                    .and_then(|()| w.write_all(&(c as u64).to_le_bytes()))
                    .expect("owner-spill write (ENOSPC?)");
            }
            start = end;
        }
    }

    /// Coalesce each owner-partition and stream it to `sink` in ascending owner-key
    /// order (I3), summing counts on equal pair keys within a partition (I1). Emits
    /// the identical global (i, j)-ascending sequence the in-memory `counts` did.
    fn drain(mut self, mut sink: impl FnMut((usize, usize), usize)) {
        for w in &mut self.writers {
            w.flush().expect("owner-spill flush (ENOSPC?)");
        }
        self.writers.clear(); // close files before reading
        for path in &self.paths {
            let bytes = std::fs::read(path).expect("owner-spill read-back");
            let mut recs: Vec<((usize, usize), usize)> = bytes
                .chunks_exact(16)
                .map(|r| {
                    let i = u32::from_le_bytes(r[0..4].try_into().unwrap()) as usize;
                    let j = u32::from_le_bytes(r[4..8].try_into().unwrap()) as usize;
                    let c = u64::from_le_bytes(r[8..16].try_into().unwrap()) as usize;
                    ((i, j), c)
                })
                .collect();
            recs.sort_unstable();
            // Adjacent-coalesce SUMMING (I1): a pair's tuples arrive from many hash
            // partitions, all routed here because `oq` keys on `i` alone.
            let mut cur: Option<((usize, usize), usize)> = None;
            for ((i, j), c) in recs {
                match &mut cur {
                    Some((k, acc)) if *k == (i, j) => *acc += c,
                    _ => {
                        if let Some((k, acc)) = cur.take() {
                            sink(k, acc);
                        }
                        cur = Some(((i, j), c));
                    }
                }
            }
            if let Some((k, acc)) = cur {
                sink(k, acc);
            }
        }
    }
}

/// Stream the shared-landmark pair counts to `sink` as `(pair, shared_count)` in
/// ascending pair order. `spill_dir` present + a large output ⇒ the join output is
/// owner-partition-spilled (bounded resident); otherwise the in-memory path runs
/// (byte-identical to the pre-spill code). See [`OwnerSpill`].
fn shared_count_pairs(
    landmarks: &[Vec<u128>],
    owner_pair_window: usize,
    spill_dir: Option<&Path>,
    sink: impl FnMut((usize, usize), usize),
) {
    // Partition the hash space by high bits. Landmarks are xxh3_128 digests, so they
    // are uniform and a top-bits split is even; `TARGET` then bounds the working
    // buffer regardless of corpus size (drivers: 105.5M occurrences → 32 partitions
    // → ~3.3M entries ≈ 106 MB resident, against 3.375 GB before).
    const TARGET: usize = 4 << 20;
    let total: usize = landmarks.iter().map(Vec::len).sum();
    let parts = (total / TARGET).max(1).next_power_of_two();
    // Owner-partition count: 1 (in-memory) unless a spill dir is available. Derived
    // from `total` as a pre-join proxy for the unknown output size `counts.len`
    // (MEASURED counts.len ≈ 0.23·total at drivers), targeting ~counts.len/16 ≈ 1.5M
    // output tuples per owner-partition: drivers 106M → 16, net 25M → 4, fs 10M → 2.
    // Over-partitioning only lowers per-partition residency, so the proxy is safe.
    const OWNER_TARGET: usize = 8 << 20;
    let owner_parts = match spill_dir {
        Some(_) => (total / OWNER_TARGET).max(1).next_power_of_two(),
        None => 1,
    };
    shared_count_pairs_partitioned(
        landmarks,
        owner_pair_window,
        parts,
        owner_parts,
        spill_dir,
        sink,
    )
}

/// `shared_count_pairs` with both partition counts pinned and the output streamed to
/// `sink`. `parts` (hash-partitions) and `owner_parts` (output owner-partitions) are
/// pure space/time knobs and **must not be observable in the result** — the whole
/// claim, held down by `partitioned_join_matches_monolithic_sort` sweeping BOTH axes
/// against a reference monolithic sort (I4).
///
/// The owner axis (I1/I2/I3): a pair `(i, j)`, `i < j`, is routed to owner-partition
/// `oq(i) = (i·owner_parts)/n` — a pure function of the pair's SMALLER owner, so
/// owner-partitions partition the pair-key space (I2: each pair lands in exactly one,
/// making cross-partition CONCATENATION sound — the dual of the hash axis, where a
/// pair scatters across partitions and must be SUMMED). Within one owner-partition a
/// pair's tuples still arrive from many HASH partitions and MUST be summed, never
/// concatenated (I1 — the WP-B crux, generalized). `oq` is monotone in `i`, so
/// emitting owner-partitions in ascending order, each internally sorted, reproduces
/// the identical global `(i, j)`-ascending sequence the in-memory `counts` produced
/// (I3: byte-identity by construction). `owner_parts == 1` (or no `spill_dir`) ⇒ the
/// in-memory `merge_counts` path, unchanged from the pre-spill code.
fn shared_count_pairs_partitioned(
    landmarks: &[Vec<u128>],
    owner_pair_window: usize,
    parts: usize,
    owner_parts: usize,
    spill_dir: Option<&Path>,
    mut sink: impl FnMut((usize, usize), usize),
) {
    debug_assert!(parts.is_power_of_two());
    debug_assert!(owner_parts.is_power_of_two());
    let n = landmarks.len();
    // Because the key is monotone in the hash and each list is sorted, a unit's
    // contribution to a partition is a **contiguous slice** of its list — found by
    // binary search, so partitions are both memory-bounded and independently walkable.
    let shift = 128 - parts.trailing_zeros();
    // `parts == 1` ⇒ `shift == 128`, which would overflow the shift; `checked_shr`
    // folds that case to the single partition 0.
    let key = |h: u128| -> usize { h.checked_shr(shift).unwrap_or(0) as usize };

    // Owner-partition routing key (I2/I3): monotone in the smaller owner, equal-width
    // in unit index. `n == 0` cannot reach here (callers hold ≥2 units); guard the
    // divide anyway so a degenerate call folds to partition 0.
    // `n == 0` cannot reach here (callers hold ≥2 units); `checked_div` folds that
    // degenerate case to partition 0 rather than dividing by zero.
    let oq = |i: usize| -> usize { (i * owner_parts).checked_div(n).unwrap_or(0) };
    // Spill the output only with a dir AND more than one owner-partition; else the
    // in-memory `counts`/`merge_counts` path runs (byte-identical to pre-spill). If
    // the spill dir cannot be opened, fall back to in-memory rather than fail (a
    // decision made BEFORE the hash loop, so partials are never stranded).
    let mut spill = match spill_dir {
        Some(dir) if owner_parts > 1 => OwnerSpill::new(dir, owner_parts)
            .map_err(|e| eprintln!("warning: owner-spill disabled ({e}); joining in-memory"))
            .ok(),
        _ => None,
    };

    let mut events: Vec<(u32, u32)> = Vec::new();
    let mut cursors: Vec<usize> = vec![0; n];
    let mut buf: Vec<(u128, u32)> = Vec::new();
    // Running global total, folded in one hash-partition at a time. Sorted ascending
    // by pair key throughout (an invariant `merge_counts` preserves), matching the
    // order the old single global sort produced.
    let mut counts: Vec<((usize, usize), usize)> = Vec::new();

    for p in 0..parts {
        // End of each unit's slice for this partition. The list is sorted and the key
        // is monotone in the hash, so everything below the cursor is already consumed.
        let ends: Vec<usize> = (0..n)
            .into_par_iter()
            .map(|i| {
                let s = &landmarks[i];
                debug_assert!(s.is_sorted());
                let c = cursors[i];
                c + s[c..].partition_point(|&h| key(h) <= p)
            })
            .collect();

        let want: usize = (0..n).map(|i| ends[i] - cursors[i]).sum();
        buf.clear();
        // `reserve_exact`, not `reserve`: plain `reserve` grows amortized (doubling),
        // which measured a 6.53M-entry capacity against a 3.32M-entry high-water at
        // drivers — 0.10 GiB of slack for nothing. `buf` is empty here, so this asks
        // for exactly `want` and is a no-op once the buffer has seen a partition that
        // big. Reallocation is bounded by `parts`, not by occurrences.
        buf.reserve_exact(want);
        for i in 0..n {
            for &h in &landmarks[i][cursors[i]..ends[i]] {
                buf.push((h, i as u32));
            }
        }
        cursors = ends;
        buf.par_sort_unstable();

        // Scoped to THIS partition only — was never cleared before; that is the
        // corpus-wide row this restructure removes.
        events.clear();
        let mut run_start = 0usize;
        for k in 0..=buf.len() {
            if k < buf.len() && buf[k].0 == buf[run_start].0 {
                continue;
            }
            // Owners of one hash, ascending (buf sorts by (hash, owner)).
            let owners: Vec<u32> = buf[run_start..k].iter().map(|e| e.1).collect();
            run_start = k;
            if owners.len() < 2 || owners.len() > DF_CAP {
                continue;
            }
            // Full clique for small owner sets; a sliding window for common
            // hashes: grouping is transitive via union-find, so adjacent-owner
            // chains connect a large clone family without paying O(owners²)
            // events per hash. Owner order is unit order (file-sorted), so
            // windows are deterministic.
            let window = if owner_pair_window == 0 {
                usize::MAX
            } else {
                owner_pair_window
            };
            if owner_pair_window == 0 || owners.len() <= 8 {
                for x in 0..owners.len() {
                    for y in x + 1..owners.len() {
                        events.push((owners[x], owners[y]));
                    }
                }
            } else {
                for x in 0..owners.len() {
                    for y in x + 1..(x + 1).saturating_add(window).min(owners.len()) {
                        events.push((owners[x], owners[y]));
                    }
                }
            }
        }

        // Coalesce THIS partition's events locally (sound: every event pushed above
        // was generated from a hash whose owner-run lives entirely inside this one
        // partition pass — matchtree.rs's own argument for `buf`). Then FOLD into the
        // running global total — a merge-by-key SUM, not a concatenation: the same
        // pair (i, j) can share landmark hashes that land in *different* hash
        // partitions (hashes are uniform xxh3_128 digests, so this is the common
        // case at parts > 1, not an edge case), so a pair's total count is the sum of
        // however many partitions contributed a nonzero partial.
        events.par_sort_unstable();
        let mut partial: Vec<((usize, usize), usize)> = Vec::new();
        for &pair in events.iter() {
            match partial.last_mut() {
                Some((last, c)) if *last == (pair.0 as usize, pair.1 as usize) => *c += 1,
                _ => partial.push(((pair.0 as usize, pair.1 as usize), 1)),
            }
        }
        // Route the OUTPUT: owner-partition spill (bounded resident) or the
        // in-memory running fold. `partial` is sorted by pair key, so `route`
        // finds each owner-partition's contiguous slice without re-sorting.
        if let Some(spill) = spill.as_mut() {
            spill.route(&partial, oq);
        } else {
            counts = merge_counts(counts, partial);
        }
    }
    drop(buf);
    drop(cursors);
    drop(events);

    match spill {
        // Spill path: coalesce+stream one owner-partition at a time (I1/I3). Neither
        // the full `counts` nor the `merge_counts` transient is ever resident.
        Some(spill) => spill.drain(sink),
        None => {
            // Push-grown to a doubling capacity; trim the slack, then stream the
            // globally-sorted counts to the sink in the identical order the return
            // value used to carry.
            counts.shrink_to_fit();
            for (pair, shared) in counts {
                sink(pair, shared);
            }
        }
    }
}

/// Merge two pair-count lists, both sorted ascending by pair key, summing the count
/// on a matching key. NOT a concatenation: see `shared_count_pairs_partitioned` for
/// why the same pair can appear in more than one hash-partition's local coalesce.
/// Preserves ascending order, matching the order the old single global sort produced
/// (`(usize, usize)` tuple order is the same order `(u32, u32)` lexicographic sort
/// produces after the `as usize` cast — casting is order-preserving).
fn merge_counts(
    a: Vec<((usize, usize), usize)>,
    b: Vec<((usize, usize), usize)>,
) -> Vec<((usize, usize), usize)> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut ai, mut bi) = (0usize, 0usize);
    while ai < a.len() && bi < b.len() {
        match a[ai].0.cmp(&b[bi].0) {
            std::cmp::Ordering::Less => {
                out.push(a[ai]);
                ai += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[bi]);
                bi += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push((a[ai].0, a[ai].1 + b[bi].1));
                ai += 1;
                bi += 1;
            }
        }
    }
    out.extend_from_slice(&a[ai..]);
    out.extend_from_slice(&b[bi..]);
    out
}

/// One candidate pair's verify verdict ([`verify_pair`]).
#[doc(hidden)]
pub enum PairVerdict {
    /// Rejected by a filter; carries the canonical name of the FIRST filter that
    /// failed (the cascade short-circuits), so the funnel splits per filter.
    FilterRejected(&'static str),
    /// anti_unify ran, and the divergence exceeds `thresholds.max_divergence`.
    DivergenceRejected,
    Verified(AuOutcome),
}

/// THE near-tier verify of one candidate pair: the `retrieval.filters` cascade, then
/// anti_unify. The near tier calls this for every size-gated candidate, and the retrieval
/// bake-off (`examples/bakeoff.rs`) calls it as its oracle, so the bench verifies with the
/// shipping cascade, not a copy of it. The size gate ([`size_gate_passes`]) runs before it,
/// and the accept/weak split ([`is_accepted`]) after it.
///
/// The trees are materialized from `tree_pack` only once the filters pass. Whether the pair
/// runs the IR or the historical normalizer's structural oracle is derived from `lang`.
#[doc(hidden)]
pub fn verify_pair(
    units: &[Unit],
    tree_pack: Option<&crate::pack::Pack<crate::tree::NormNode>>,
    a: &RepData,
    b: &RepData,
    lang: Lang,
    cfg: &Config,
    li: &crate::intern::LabelInterner,
) -> PairVerdict {
    // Filter cascade: pure predicates over the shared per-pair evidence, a
    // short-circuiting AND (order is result-invariant — a conjunction — so it
    // sets only cost). Evidence is memoized in Ctx, computed once for all filters.
    let ctx = Ctx::new(a, b, cfg);
    for (name, f) in active_filters(cfg) {
        if !f(&ctx) {
            return PairVerdict::FilterRejected(name);
        }
    }
    // ── FIXED TERMINAL VERIFY: anti_unify ────────────────────────────────────
    // anti_unify is deliberately kept OUT of `retrieval.filters` and pinned here
    // as the terminal, for two reasons — both of which a future edit tempted to
    // "just add it to the list" must reckon with:
    //   1. It is a PRODUCER, not a predicate: it yields the match itself (the AU
    //      template + divergence), not a pass/fail. Leaving it out keeps the
    //      filter list homogeneous — pure predicates only — with no producer/
    //      filter type-union or capability flag, and nothing can misorder it.
    //   2. It is by far the DOMINANT per-pair cost. `au::anti_unify` recursively
    //      aligns the two units' trees — a Needleman-Wunsch DP (`au::au_list`),
    //      O(n·m) in the aligned child-list lengths at each level — orders of
    //      magnitude heavier than the cheap filters (hash-set intersections for
    //      coverage, one-vote-per-bin histogram counts for offset-histogram /
    //      h-tree). The ENTIRE filter cascade exists to minimize how many pairs
    //      reach this call: on self, 24.6k raw candidates prune to 8.1k AU calls
    //      yielding 453 verified pairs. Coverage does nearly all of the cutting
    //      (≈ −44% of the flood). h-tree, STACKED behind the offset-histogram as it
    //      ships, adds only ≈2% more (recall-neutral) — most of what it can reject
    //      the histogram has already rejected. It is kept because that residue is
    //      genuinely orthogonal (Δdepth, not Δoffset) and near-free, not because it
    //      is a major cut. So AU runs ONCE, last, only on filter-survivors.
    //
    // Materialize the PAIR (the one true pair-of-trees consumer): a plain
    // borrow under the gate, an `Arc` handle out of the pack LRU over it.
    // The handles live for exactly this call — eviction can't invalidate
    // them, and dropping them returns the memory bound to the LRU.
    let ta = units[a.unit_idx].tree.materialize(tree_pack);
    let tb = units[b.unit_idx].tree.materialize(tree_pack);
    // The historical `LanguageProfile` is anti_unify's structural oracle ONLY on the historical
    // path; the IR path answers those predicates from canonical-IR kinds, so bind a profile
    // solely when `!ir` and pass `None` otherwise (keeps the IR path off `LanguageProfile`).
    let ir = crate::unit::is_ir(lang, cfg);
    let profile = (!ir).then(|| lang.profile());
    let outcome = au::anti_unify(&ta, &tb, profile, ir, li);
    if outcome.divergence > cfg.thresholds.max_divergence {
        return PairVerdict::DivergenceRejected;
    }
    PairVerdict::Verified(outcome)
}

/// The near tier's accept/weak split of a verified pair: at most `thresholds.max_holes`
/// holes, and factorable. A plain pair that fails it is a weak-similarity finding; an
/// inline pair that fails it is dropped.
#[doc(hidden)]
pub fn is_accepted(outcome: &AuOutcome, cfg: &Config) -> bool {
    outcome.holes.len() <= cfg.thresholds.max_holes as usize && outcome.factorable
}

/// O(1) pre-AU gate: divergence ≤ `max_divergence` is impossible when token
/// counts differ by more than ~(1 + 2·max_divergence)×, because the size
/// difference alone must land in counted holes. The slack term absorbs
/// zero-cost machinery holes (D14). Skipping these candidates loses nothing
/// the divergence gate wouldn't reject, at none of the AU cost.
#[doc(hidden)]
pub fn size_gate_passes(ta: u32, tb: u32, cfg: &Config) -> bool {
    let (lo, hi) = (u64::from(ta.min(tb)), u64::from(ta.max(tb)));
    let ratio = 1.0 + 2.0 * cfg.thresholds.max_divergence + 0.15;
    hi as f64 <= lo as f64 * ratio + 64.0
}

/// Pre-order depth per node offset, numbered exactly as `fingerprint::
/// walk_inventory` (node before its children), so `out[subtree.offset]` is the
/// tree depth of that subtree's root. Dense over `0..node_count`.
fn preorder_depths(root: &crate::tree::NormNode) -> Vec<u16> {
    fn walk(node: &crate::tree::NormNode, depth: u16, out: &mut Vec<u16>) {
        out.push(depth);
        for c in &node.children {
            walk(c, depth.saturating_add(1), out);
        }
    }
    let mut out = Vec::new();
    walk(root, 0, &mut out);
    out
}

/// One shared floor-3 subtree's positional evidence: the (≤4×4) offset lists and
/// depth lists from each unit. Every consistency criterion derives its own delta
/// bins from this — nothing here is retriever- or criterion-specific.
struct SharedSubtree<'a> {
    offs_a: &'a [u32],
    offs_b: &'a [u32],
    depths_a: &'a [u16],
    depths_b: &'a [u16],
}

/// THE shared-subtree evidence pass: a single linear merge of the two hash-sorted
/// inventories, yielding — per shared subtree — BOTH its offset lists and depth
/// lists (borrowed, no copy). Every verify criterion reads this one pass; there is
/// no second walk (the §0.5 "near-free" property the sweep relied on).
fn shared_subtree_evidence<'a>(a: &'a RepData, b: &'a RepData) -> Vec<SharedSubtree<'a>> {
    let mut ev = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.offsets.len() && j < b.offsets.len() {
        match a.offsets.hash(i).cmp(&b.offsets.hash(j)) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                let (offs_a, depths_a) = a.offsets.row(i);
                let (offs_b, depths_b) = b.offsets.row(j);
                ev.push(SharedSubtree {
                    offs_a,
                    offs_b,
                    depths_a,
                    depths_b,
                });
                i += 1;
                j += 1;
            }
        }
    }
    ev
}

/// Vote budget shared by every consistency criterion: `histogram_min_votes` or
/// ⅛ of the smaller inventory, whichever is larger. A clone that survives the
/// `max_divergence` gate shares a material fraction of the smaller unit's subtree
/// inventory, so the bar scales with size — a fixed 5-vote bar on a 250-token unit
/// (2% coverage) admits pairs AU is guaranteed to reject (D22).
fn votes_needed(a: &RepData, b: &RepData, cfg: &Config) -> u32 {
    let min_inventory = a.offsets.len().min(b.offsets.len()) as u32;
    cfg.histogram_min_votes().max(min_inventory / 8)
}

/// Diagonal vote over shared subtrees: each subtree casts at most ONE vote per
/// distinct delta bin (D22 — a repeated small idiom must not fake a diagonal by
/// multiplicity); pass iff some bin reaches `needed`. The delta comes from `bin`.
/// Generic over the coordinate type so offset (u32, quantized /4) and depth (u16,
/// raw) consistency are the SAME mechanism on different axes.
fn diagonal_passes<'a, T: Copy + 'a>(
    ev: &[SharedSubtree<'a>],
    needed: u32,
    lists: impl Fn(&SharedSubtree<'a>) -> (&'a [T], &'a [T]),
    bin: impl Fn(T, T) -> i64,
) -> bool {
    let mut bins: HashMap<i64, u32> = HashMap::new();
    let mut best = 0u32;
    let mut local: Vec<i64> = Vec::with_capacity(16);
    for s in ev {
        if best >= needed {
            return true;
        }
        let (la, lb) = lists(s);
        local.clear();
        for &va in la.iter().take(4) {
            for &vb in lb.iter().take(4) {
                let b = bin(va, vb);
                if !local.contains(&b) {
                    local.push(b);
                }
            }
        }
        for &b in &local {
            let v = bins.entry(b).or_insert(0);
            *v += 1;
            best = best.max(*v);
        }
    }
    best >= needed
}

/// Shazam-style offset-delta diagonal (spec §5.6): shared subtrees vote
/// `(oa−ob)/4`; a genuine clone concentrates in one bin, coincidence scatters.
/// Always on — the incumbent verify criterion.
fn offset_consistency(ev: &[SharedSubtree], needed: u32) -> bool {
    diagonal_passes(
        ev,
        needed,
        |s| (s.offs_a, s.offs_b),
        |oa, ob| (i64::from(oa) - i64::from(ob)) / 4,
    )
}

/// H-tree-verify depth-delta diagonal (§0.5): shared subtrees vote `depth_a−
/// depth_b`. A genuine clone places its shared subtrees at consistent RELATIVE
/// depths; a coincidental landmark collision sits at inconsistent depths and
/// scatters. Selected by listing `h-tree` in `retrieval.filters` — a peer of
/// `offset_consistency`, reading the same evidence, not a wrapper around it.
fn depth_consistency(ev: &[SharedSubtree], needed: u32) -> bool {
    diagonal_passes(
        ev,
        needed,
        |s| (s.depths_a, s.depths_b),
        |da, db| i64::from(da) - i64::from(db),
    )
}

/// Per-candidate-pair context the consistency filters read — a `&Ctx` shared,
/// lazily-memoized view. The shared-subtree evidence (offset_delta + depth_delta per
/// shared floor-3 subtree) and the vote budget are each computed ONCE on first demand
/// and reused by every filter (`offset-histogram` + `h-tree`), so listing both costs
/// one merge-join, not one walk per filter. Filters are PURE predicates over this —
/// interior mutability (`OnceCell`) keeps memoization behind a shared `&Ctx`.
struct Ctx<'a> {
    a: &'a RepData<'a>,
    b: &'a RepData<'a>,
    cfg: &'a Config,
    evidence: std::cell::OnceCell<Vec<SharedSubtree<'a>>>,
    needed: std::cell::OnceCell<u32>,
}

impl<'a> Ctx<'a> {
    fn new(a: &'a RepData<'a>, b: &'a RepData<'a>, cfg: &'a Config) -> Self {
        Ctx {
            a,
            b,
            cfg,
            evidence: std::cell::OnceCell::new(),
            needed: std::cell::OnceCell::new(),
        }
    }
    fn evidence(&self) -> &[SharedSubtree<'a>] {
        self.evidence
            .get_or_init(|| shared_subtree_evidence(self.a, self.b))
    }
    fn needed(&self) -> u32 {
        *self
            .needed
            .get_or_init(|| votes_needed(self.a, self.b, self.cfg))
    }
}

/// A near-tier consistency filter: a PURE predicate over the shared per-pair context
/// (`true` = pass, `false` = reject). The `retrieval.filters` list is a homogeneous
/// short-circuiting AND-cascade of these; `anti_unify` is deliberately NOT one (it is
/// the fixed terminal producer — see its call site).
type Filter = fn(&Ctx) -> bool;

fn filter_offset_histogram(ctx: &Ctx) -> bool {
    offset_consistency(ctx.evidence(), ctx.needed())
}
fn filter_h_tree(ctx: &Ctx) -> bool {
    depth_consistency(ctx.evidence(), ctx.needed())
}

/// Resolve a `retrieval.filters` name to its canonical name + verify-phase [`Filter`]
/// predicate. `coverage` is a known filter but returns `None` here: it is landmark-
/// candidacy-scoped and runs in the landmark retriever's own phase (see
/// [`coverage_active`]), not as a per-pair `&Ctx` predicate — so it is dispatched
/// separately, not in the verify cascade. Unknown names are rejected at config load.
fn filter_by_name(name: &str) -> Option<(&'static str, Filter)> {
    match name {
        "offset-histogram" => Some(("offset-histogram", filter_offset_histogram)),
        "h-tree" => Some(("h-tree", filter_h_tree)),
        _ => None,
    }
}

/// Attribute a filter-cascade rejection to its per-filter [`RetrievalStats`] counter.
/// `coverage` never reaches here (it is retriever-scoped); an unknown name is ignored
/// rather than panicking, keeping the diagnostic path infallible.
fn record_filter_reject(stats: &mut RetrievalStats, name: &str) {
    match name {
        "offset-histogram" => stats.offset_histogram_rejected += 1,
        "h-tree" => stats.htree_rejected += 1,
        _ => {}
    }
}

/// The full set of known `retrieval.filters` names (for load-time validation),
/// including `coverage` (dispatched to the retriever, not a `&Ctx` predicate).
const KNOWN_FILTERS: &[&str] = &["coverage", "offset-histogram", "h-tree"];

/// Config load-time validation of the `retrieval.filters` list: every name is known.
/// Order is not validated — the cascade is a conjunction, so order is result-invariant
/// (it sets only short-circuit cost).
pub fn validate_filters(filters: &[String]) -> Result<(), String> {
    for name in filters {
        if !KNOWN_FILTERS.contains(&name.as_str()) {
            return Err(format!(
                "unknown filter `{name}` (known: {})",
                KNOWN_FILTERS.join(", ")
            ));
        }
    }
    Ok(())
}

/// Whether the `coverage` filter is listed — gates the landmark retriever's §0.3
/// coverage-fraction filter (landmark-candidacy-scoped, so it lives in that phase).
fn coverage_active(cfg: &Config) -> bool {
    cfg.retrieval.filters.iter().any(|n| n == "coverage")
}

/// The configured verify-phase filters as `(canonical name, predicate)`, in listed
/// order, resolved once per language scan (`coverage` excluded — it runs in the
/// retriever phase). The name rides along so a rejection is attributed to its filter.
fn active_filters(cfg: &Config) -> Vec<(&'static str, Filter)> {
    cfg.retrieval
        .filters
        .iter()
        .filter_map(|name| filter_by_name(name))
        .collect()
}

fn build_groups(
    pairs: Vec<VerifiedPair>,
    tier: Tier,
    units: &[Unit],
    li: &crate::intern::LabelInterner,
) -> Vec<NearGroup> {
    if pairs.is_empty() {
        return Vec::new();
    }
    // Union-find over the (sparse) unit indices the pairs mention.
    let mut involved: Vec<usize> = pairs.iter().flat_map(|p| [p.a, p.b]).collect();
    involved.sort_unstable();
    involved.dedup();
    let dense: HashMap<usize, usize> = involved.iter().enumerate().map(|(d, &u)| (u, d)).collect();
    let mut parent: Vec<usize> = (0..involved.len()).collect();
    fn find(parent: &mut [usize], x: usize) -> usize {
        let mut root = x;
        while parent[root] != root {
            root = parent[root];
        }
        let mut cur = x;
        while parent[cur] != root {
            let next = parent[cur];
            parent[cur] = root;
            cur = next;
        }
        root
    }
    for p in &pairs {
        let (ri, rj) = (
            find(&mut parent, dense[&p.a]),
            find(&mut parent, dense[&p.b]),
        );
        if ri != rj {
            parent[ri] = rj;
        }
    }
    // Representative outcome per group: the lowest-divergence pair.
    struct Acc {
        members: Vec<usize>,
        best: Option<AuOutcome>,
        max_div: f64,
        max_src_div: f64,
        chains: Vec<String>,
    }
    let mut by_root: BTreeMap<usize, Acc> = BTreeMap::new();
    for p in pairs {
        let root = find(&mut parent, dense[&p.a]);
        let entry = by_root.entry(root).or_insert(Acc {
            members: Vec::new(),
            best: None,
            max_div: 0.0,
            max_src_div: 0.0,
            chains: Vec::new(),
        });
        for member in [p.a, p.b] {
            if !entry.members.contains(&member) {
                entry.members.push(member);
            }
        }
        for chain in p.chains {
            if !entry.chains.contains(&chain) {
                entry.chains.push(chain);
            }
        }
        entry.max_div = entry.max_div.max(p.outcome.divergence);
        entry.max_src_div = entry.max_src_div.max(p.outcome.source_divergence);
        let better = entry
            .best
            .as_ref()
            .is_none_or(|best| p.outcome.divergence < best.divergence);
        if better {
            entry.best = Some(p.outcome);
        }
    }
    by_root
        .into_values()
        .map(|acc| {
            let best = acc.best.unwrap();
            let mut member_units = acc.members;
            member_units.sort_by(|&a, &b| {
                (&units[a].file, units[a].byte_span).cmp(&(&units[b].file, units[b].byte_span))
            });
            NearGroup {
                member_units,
                tier,
                template: au::render_template(&best.template, li),
                template_hash: fingerprint::merkle(&best.template, li),
                template_tokens: best.template_tokens,
                template_boilerplate: crate::ir::substance::boilerplate_mass(&best.template, li),
                divergence: acc.max_div,
                inline_chains: acc.chains,
                caller_tokens: best.origin.caller_tokens(),
                aligned_tokens: best.origin.aligned(),
                source_divergence: acc.max_src_div,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_rejects_route_to_per_filter_counters() {
        // Item 1: the funnel decomposes — each verify-phase filter has its OWN counter
        // (`histogram_rejected` used to lump both), and `divergence_rejected` /
        // `verified_pairs` are distinct fields, so the retrieval knob analysis can read
        // decomposable numbers. `coverage` is retriever-scoped and never routed here.
        let mut stats = RetrievalStats::default();
        record_filter_reject(&mut stats, "offset-histogram");
        record_filter_reject(&mut stats, "offset-histogram");
        record_filter_reject(&mut stats, "h-tree");
        record_filter_reject(&mut stats, "coverage"); // ignored — not a verify-phase filter
        assert_eq!(stats.offset_histogram_rejected, 2);
        assert_eq!(stats.htree_rejected, 1);
        // Distinct funnel stages, untouched by filter rejections.
        assert_eq!(stats.divergence_rejected, 0);
        assert_eq!(stats.verified_pairs, 0);
    }

    #[test]
    fn active_filters_carry_canonical_names() {
        // The name rides along with each predicate so a rejection is attributable.
        let cfg = Config::default();
        let names: Vec<&str> = active_filters(&cfg).iter().map(|(n, _)| *n).collect();
        // `coverage` is dispatched to the retriever phase, not the verify cascade.
        assert_eq!(names, vec!["offset-histogram", "h-tree"]);
    }

    /// The join `shared_count_pairs` replaced: materialize every `(hash, owner)`
    /// occurrence into one array, sort it, walk the runs. This is the 3.375 GB
    /// row at `drivers` — kept here, and ONLY here, as the reference oracle that
    /// pins the streaming version's output.
    fn monolithic_reference(
        landmarks: &[Vec<u128>],
        owner_pair_window: usize,
    ) -> Vec<((usize, usize), usize)> {
        let n = landmarks.len();
        let total: usize = landmarks.iter().map(Vec::len).sum();
        let mut entries: Vec<(u128, u32)> = Vec::with_capacity(total);
        for (i, lm) in landmarks.iter().enumerate() {
            for &h in lm {
                entries.push((h, i as u32));
            }
        }
        entries.sort_unstable();

        let mut events: Vec<(u32, u32)> = Vec::new();
        let mut run_start = 0usize;
        for k in 0..=entries.len() {
            if k < entries.len() && entries[k].0 == entries[run_start].0 {
                continue;
            }
            let owners: Vec<u32> = entries[run_start..k].iter().map(|e| e.1).collect();
            run_start = k;
            if owners.len() < 2 || owners.len() > DF_CAP {
                continue;
            }
            let window = if owner_pair_window == 0 {
                usize::MAX
            } else {
                owner_pair_window
            };
            if owner_pair_window == 0 || owners.len() <= 8 {
                for x in 0..owners.len() {
                    for y in x + 1..owners.len() {
                        events.push((owners[x], owners[y]));
                    }
                }
            } else {
                for x in 0..owners.len() {
                    for y in x + 1..(x + 1).saturating_add(window).min(owners.len()) {
                        events.push((owners[x], owners[y]));
                    }
                }
            }
        }
        events.sort_unstable();
        let mut counts: Vec<((usize, usize), usize)> = Vec::new();
        for pair in events {
            match counts.last_mut() {
                Some((last, c)) if *last == (pair.0 as usize, pair.1 as usize) => *c += 1,
                _ => counts.push(((pair.0 as usize, pair.1 as usize), 1)),
            }
        }
        let _ = n;
        counts
    }

    /// A landmark index shaped like a real one (`fs`: ~226 hashes/unit, a long tail
    /// of unique hashes over a core of shared ones), scaled down for test runtime.
    /// Deliberately exercises every owner-count class the join branches on:
    /// singleton (skipped), 2–8 owners (full clique), >8 (sliding window), and
    /// >`DF_CAP` (skipped as boilerplate).
    fn fixture() -> Vec<Vec<u128>> {
        // SplitMix64 — deterministic, no dev-dependency.
        let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut rng = move || {
            s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = s;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        const UNITS: usize = 300;
        const HASHES: usize = 9_000;
        let mut lms: Vec<Vec<u128>> = vec![Vec::new(); UNITS];
        for h in 0..HASHES {
            // A real hash: full 128 bits, so the top-bits partition key is uniform.
            let hash = (u128::from(rng()) << 64) | u128::from(rng());
            let owners = match h % 17 {
                0 => 60,                   // > DF_CAP  → skipped
                3 | 10 => 12,              // > 8       → window path
                5 | 8 | 13 => 2 + (h % 7), // 2..=8     → full clique
                _ => 1,                    // singleton → skipped
            };
            for _ in 0..owners {
                lms[(rng() as usize) % UNITS].push(hash);
            }
        }
        // The production precondition: each list sorted and deduplicated.
        for lm in &mut lms {
            lm.sort_unstable();
            lm.dedup();
        }
        lms
    }

    /// Drive the sink-based join into a Vec so tests compare shapes against
    /// `monolithic_reference`. `owner_parts > 1` needs a spill dir (a `TempDir`).
    fn collect_join(
        lms: &[Vec<u128>],
        window: usize,
        parts: usize,
        owner_parts: usize,
        spill_dir: Option<&Path>,
    ) -> Vec<((usize, usize), usize)> {
        let mut v = Vec::new();
        shared_count_pairs_partitioned(lms, window, parts, owner_parts, spill_dir, |k, c| {
            v.push((k, c))
        });
        v
    }

    #[test]
    fn partitioned_join_matches_monolithic_sort() {
        // THE claim behind deleting the 3.375 GB `entries` array: the partition count
        // is a pure space/time knob, invisible in the output. It holds because each
        // per-unit list is deduplicated (so `(hash, owner)` is globally unique — a
        // strict total order, no ties for an unstable sort to reorder) and because
        // `counts` is an adjacent-coalesce over globally sorted events (so it depends
        // on the event MULTISET alone, not on visit order). If either premise ever
        // breaks, this test fails before a scan silently changes its findings.
        let lms = fixture();
        let occurrences: usize = lms.iter().map(Vec::len).sum();
        assert!(occurrences > 20_000, "fixture too thin: {occurrences}");

        for &window in &[0usize, 4, 8] {
            let want = monolithic_reference(&lms, window);
            assert!(
                !want.is_empty(),
                "fixture produced no pairs at window={window}"
            );
            // parts=1 is the monolithic shape; 64 splits the fixture ~140 ways per
            // partition. Sweep BOTH axes (I4): every (parts, owner_parts) must agree,
            // byte for byte. owner_parts=1 is the in-memory path; >1 spills.
            let tmp = tempfile::tempdir().unwrap();
            for &parts in &[1usize, 2, 4, 8, 16, 64] {
                for &owner_parts in &[1usize, 2, 4, 8] {
                    let dir = (owner_parts > 1).then(|| tmp.path());
                    let got = collect_join(&lms, window, parts, owner_parts, dir);
                    assert_eq!(
                        got, want,
                        "partition count is observable in the output \
                         (window={window}, parts={parts}, owner_parts={owner_parts}) — \
                         the total-order argument is broken"
                    );
                }
            }
        }
    }

    #[test]
    fn partitioning_splits_the_hash_space_it_is_given() {
        // Guards the test above from going vacuous: if every hash landed in partition
        // 0, the sweep would prove nothing. Assert the fixture genuinely spans them.
        let lms = fixture();
        let parts = 64usize;
        let shift = 128 - parts.trailing_zeros();
        let mut seen = vec![false; parts];
        for lm in &lms {
            for &h in lm {
                seen[(h >> shift) as usize] = true;
            }
        }
        assert!(
            seen.iter().all(|&b| b),
            "fixture does not reach every partition — the sweep would be vacuous"
        );
    }

    #[test]
    fn shared_hash_split_across_partitions_sums_not_duplicates() {
        // The WP-B crux, pinned directly: two units sharing hashes that land in
        // DIFFERENT hash-partitions must produce ONE summed count tuple, not two.
        // Construct two 128-bit hashes whose top bits differ so a small `parts`
        // already routes them to different partitions (parts=4 ⇒ top 2 bits key).
        let h1: u128 = 0x0000_0000_0000_0000_0000_0000_0000_0001; // top bits 00
        let h2: u128 = 0x8000_0000_0000_0000_0000_0000_0000_0002; // top bits 10
        // Unit 0 and unit 1 share BOTH hashes; unit 2 is unrelated noise so the
        // fixture isn't trivially degenerate.
        let lms = vec![
            vec![h1, h2], // unit 0
            vec![h1, h2], // unit 1
            vec![h1],     // unit 2 (shares only h1)
        ];
        let parts = 4usize;
        let got = collect_join(&lms, 0, parts, 1, None);
        // Expect exactly ONE tuple for (0, 1), with count 2 (both shared hashes),
        // and exactly one tuple for (0, 2) / (1, 2) with count 1 each — NOT two
        // separate (0,1) tuples with count 1 apiece.
        let pair01: Vec<_> = got.iter().filter(|(k, _)| *k == (0, 1)).collect();
        assert_eq!(
            pair01.len(),
            1,
            "pair (0,1) must coalesce to ONE tuple across partitions, got {pair01:?}"
        );
        assert_eq!(pair01[0].1, 2, "counts from different partitions must SUM");
    }

    #[test]
    fn owner_partition_sums_hashes_split_across_hash_partitions() {
        // I1 on the OWNER axis: a pair whose shared hashes land in DIFFERENT hash-
        // partitions, while the pair lands in ONE owner-partition, must coalesce to a
        // single summed tuple across the spilled owner-partition files — not one
        // tuple per hash-partition chunk (the silent-recall bug this axis re-opens).
        let h1: u128 = 0x0000_0000_0000_0000_0000_0000_0000_0001; // hash-part 00
        let h2: u128 = 0x8000_0000_0000_0000_0000_0000_0000_0002; // hash-part 10
        // n=3, owner_parts=2 ⇒ oq(0)=0, oq(1)=0, oq(2)=1: pair (0,1) → owner-part 0,
        // receiving BOTH its hash-partition chunks; the pair must sum, not duplicate.
        let lms = vec![vec![h1, h2], vec![h1, h2], vec![h1]];
        let tmp = tempfile::tempdir().unwrap();
        let got = collect_join(&lms, 0, 4, 2, Some(tmp.path()));
        let pair01: Vec<_> = got.iter().filter(|(k, _)| *k == (0, 1)).collect();
        assert_eq!(
            pair01.len(),
            1,
            "hash-split chunks must SUM within an owner-partition, got {pair01:?}"
        );
        assert_eq!(
            pair01[0].1, 2,
            "counts from different hash-partitions must SUM"
        );
        // Full result (order included, I3) equals the monolithic reference.
        assert_eq!(got, monolithic_reference(&lms, 0));
    }

    #[test]
    fn owner_parts_one_is_the_in_memory_identity() {
        // The identity control: owner_parts=1 takes the in-memory path whether or not
        // a spill dir is present, reproducing the monolithic reference exactly.
        let lms = fixture();
        for &window in &[0usize, 4, 8] {
            let want = monolithic_reference(&lms, window);
            let tmp = tempfile::tempdir().unwrap();
            assert_eq!(collect_join(&lms, window, 8, 1, Some(tmp.path())), want);
            assert_eq!(collect_join(&lms, window, 8, 1, None), want);
        }
    }

    #[test]
    fn owner_spill_leaves_no_files_behind() {
        // I5 lifecycle: the join's `TempDir` is removed on drop, so the resolved
        // spill dir is empty again after the call (success path; Drop-based cleanup
        // covers early-return/panic too).
        let lms = fixture();
        let tmp = tempfile::tempdir().unwrap();
        let _ = collect_join(&lms, 0, 8, 4, Some(tmp.path()));
        let leftover: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(
            leftover.is_empty(),
            "owner-spill left files under the spill dir: {leftover:?}"
        );
    }
}
