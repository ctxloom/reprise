//! `reprise.toml` configuration (spec §9). Every key has a default; the tool
//! must run with zero config, and a missing file is the default config.
//!
//! The file is versioned, and `version` is required (D93):
//!
//! ```toml
//! version = 1
//! [scan]
//! exclude = ["benches/**"]
//! ```
//!
//! It is read through rust-support's migration registry (`tidemark`), as cherenkov reads
//! `cherenkov.toml`: the version is detected at the root key `version`, the text loaded as
//! that version's type and migrated in memory to the current one. A file with no `version`
//! is refused (never assumed to be version 1), a version newer than this build reads is
//! refused, and a key no version knows is refused (`deny_unknown_fields`, D89).
//!
//! # Adding version 2
//!
//! Version 1 is current, so no step is registered. Version 2 is one step:
//!
//! 1. Copy [`ConfigV1`] (and any table whose shape changes) to a `ConfigV2`, change what
//!    changes, and point [`Config`] at `ConfigV2`. `ConfigV1` stays as it is: it is how
//!    version-1 files read, forever.
//! 2. Write `impl TryFrom<ConfigV1> for ConfigV2` (the step; it must set `version: 2`).
//! 3. In [`registry`], `Registry::<Config>::builder(1, 2).forward::<ConfigV1, ConfigV2>(1)`;
//!    in [`layout`], add `.at::<ConfigV2>(2)`; and bump [`CURRENT_VERSION`] to 2.
//!
//! A version-1 file then loads as `ConfigV1` and is carried to `ConfigV2` in memory; nothing is
//! written back to the user's file.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::Path;
use tidemark::{MigrateError, Registry, RegistryError, Version};
use tidemark_files::{FilesError, Layout, load as load_file};
use tidemark_toml::Toml;

/// The file's name, at the scan root.
pub const FILE: &str = "reprise.toml";

/// The `version` this build writes and reads without migrating.
pub const CURRENT_VERSION: Version = 1;

/// The current version's type: the one name that moves when version 2 arrives.
pub type Config = ConfigV1;

/// `reprise.toml` at version 1.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConfigV1 {
    /// The version the file is at: where the registry finds it. Required in a file (a file
    /// without it is refused before this type is read); [`CURRENT_VERSION`] by default.
    pub version: Version,
    pub scan: ScanCfg,
    pub thresholds: Thresholds,
    pub normalize: NormalizeCfg,
    pub report: ReportCfg,
    pub tests: TestsCfg,
    pub retrieval: RetrievalCfg,
    pub inline: InlineCfg,
    pub api_profile: ApiProfileCfg,
    pub baseline: BaselineCfg,
    pub cache: CacheCfg,
    pub memory: MemoryCfg,
    pub metrics: MetricsCfg,
}

/// Structural-metrics knobs (`reprise metrics`). None of these enters
/// [`crate::cache::key`]: they select which COMMITS a metrics run walks and
/// which co-change pairs it reports, and change no extracted fingerprint — the
/// key's contract is extraction-relevant config only (`src/cache.rs`). Feeding
/// a metrics knob into it would silently invalidate every cached file the first
/// time somebody tuned a report threshold.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetricsCfg {
    /// Commits touching more than this many files are dropped from the
    /// co-change matrix and counted as bulk-refactor noise. A 200-file rename
    /// or license-header sweep couples every pair inside it equally, which
    /// swamps the real signal — the pairs that co-change because they encode
    /// one decision. Dropped commits are reported, never silently discarded.
    pub cochange_max_commit_files: u32,
    /// Minimum number of commits two files must change together before the pair
    /// is emitted. Two is the floor at which "changed together" is a pattern
    /// rather than one shared edit.
    pub cochange_min_support: u32,
    /// Ceiling on `--history N`'s first-parent commit walk. The walk is bounded
    /// so a metrics run on a decade-old repo cannot silently become an
    /// afternoon's work.
    pub history_max_commits: u32,
}

impl Default for MetricsCfg {
    fn default() -> Self {
        MetricsCfg {
            cochange_max_commit_files: 50,
            cochange_min_support: 2,
            history_max_commits: 500,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryCfg {
    /// Fraction of detected system RAM to budget for the scan (Gate 2,
    /// `src/memory.rs`). The default path on machines without a pinned budget.
    pub budget_fraction: f64,
    /// Explicit budget in bytes — outranks `budget_fraction`; pin it for
    /// reproducible gate decisions (CI, cross-machine comparisons).
    pub budget_bytes: Option<u64>,
    /// Whether the memory gate decides on measured residency or is forced. The
    /// `REPRISE_MEMORY_FORCE_GATE` env var (same values) outranks this key (the harness knob
    /// for forcing the spill path on small corpora without a config file).
    pub force_gate: ForceGate,
    /// Explicit directory for the scan-scoped content-addressed pack's
    /// backing file(s) (`src/pack.rs`) — outranks the default `<scan root>/
    /// .reprise/tmp/`. Pin this to a real-disk path when the scan root's
    /// volume is small or RAM-backed (e.g. a tmpfs `/tmp`): spilling "to disk"
    /// onto tmpfs still occupies RAM (defeating the point of spilling) and
    /// can exhaust a small tmpfs outright (ENOSPC) on large scans.
    pub pack_dir: Option<std::path::PathBuf>,
    /// Extraction wave size, in files (streaming-extraction plan, session
    /// `woozy-uncut-comic`, Step 1): `corpus_units_from` processes `files` in
    /// contiguous, in-order chunks of this size rather than one whole-corpus
    /// `par_iter().collect()`, bounding how many files' parse trees are
    /// simultaneously resident in the extraction transient. Output-neutral —
    /// a memory/perf knob only; waves are drained in file order, so no
    /// downstream ordering or content changes. `0` means "one wave" (today's
    /// behavior before this knob existed), also useful as the byte-identity
    /// control.
    pub extract_wave_files: usize,
}

impl Default for MemoryCfg {
    fn default() -> Self {
        MemoryCfg {
            budget_fraction: 0.5,
            budget_bytes: None,
            force_gate: ForceGate::Auto,
            pack_dir: None,
            extract_wave_files: 2048,
        }
    }
}

/// `[memory] force_gate`: who decides whether extracted trees spill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ForceGate {
    /// Gate on this process's measured resident memory against the budget.
    #[default]
    Auto,
    /// Always spill (the harness knob for exercising the spill path on small corpora).
    Always,
    /// Never spill.
    Never,
}

impl ForceGate {
    /// The forced decision: `Some(true)` spill, `Some(false)` stay resident, `None` decide on
    /// the measured reading.
    pub fn forced(self) -> Option<bool> {
        match self {
            ForceGate::Auto => None,
            ForceGate::Always => Some(true),
            ForceGate::Never => Some(false),
        }
    }

    /// Parse the `REPRISE_MEMORY_FORCE_GATE` env value; the same set serde accepts.
    pub fn parse(s: &str) -> Option<ForceGate> {
        match s {
            "auto" => Some(ForceGate::Auto),
            "always" => Some(ForceGate::Always),
            "never" => Some(ForceGate::Never),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BaselineCfg {
    /// Pinned git ref (hash/tag/branch) used as `check`'s default base when
    /// `--base` is omitted — the persistent baseline IS a git ref; base state
    /// is (re)scanned from it and cached transiently (D40; supersedes the
    /// spec §2/§9 baseline file, which no longer exists).
    #[serde(rename = "ref", alias = "pinned")]
    pub pinned: Option<String>,
    /// inconsistent-update findings + divergence trend on base-state groups
    /// (spec §6).
    pub track_drift: bool,
}

impl Default for BaselineCfg {
    fn default() -> Self {
        BaselineCfg {
            pinned: None,
            track_drift: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CacheCfg {
    /// Which cache the scan uses (spec §4, D8/D19). `per-file`: the version-keyed per-file
    /// extraction cache under `.reprise/cache/`, plus `check`'s base-state snapshots. `off`:
    /// neither is read or written.
    pub mode: CacheMode,
    /// Internal: read/write the cache under this root instead of the scan
    /// root — lets a base-ref worktree scan reuse the main repo's warm cache
    /// (keys are relative-path + content, identical for unchanged files).
    #[serde(skip)]
    pub shared_root: Option<std::path::PathBuf>,
    /// `check`'s base-state snapshots kept under `.reprise/base-state/`, least recently used
    /// evicted (D77). `0` keeps none: every `check` rescans its base ref.
    pub base_state_entries: usize,
}

impl Default for CacheCfg {
    fn default() -> Self {
        CacheCfg {
            mode: CacheMode::PerFile,
            shared_root: None,
            base_state_entries: 8,
        }
    }
}

/// `[cache] mode`: how scan results are cached between runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CacheMode {
    /// One entry per source file under `.reprise/cache/g<generation>/` (D77), keyed on
    /// path, content, the version legs and extraction-relevant config.
    #[default]
    PerFile,
    /// No cache is read or written.
    Off,
}

impl CacheCfg {
    /// Whether the per-file extraction cache is read and written.
    pub fn per_file(&self) -> bool {
        self.mode == CacheMode::PerFile
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct InlineCfg {
    /// Best-effort inliner (spec §5.4, §9 `[inline]`).
    pub enabled: bool,
    /// Inline only callees at or below this many tokens, approximated on the
    /// raw body tree (DECISIONS.md D18: post-fold counts under-report the
    /// spliced mass when the callee folds).
    pub max_callee_tokens: u32,
    pub max_depth: u32,
    /// Maximum nested SCC-partner splices. The SCC round exists to inline a mutual-recursion
    /// partner ONCE, turning mutual recursion into direct self-recursion (§5.4; Rev 5 then
    /// lowers it). Partners bypass `max_depth`/`max_callee_tokens` to let that round complete —
    /// so without this cap a large SCC nests as deep as it has distinct members (measured: 31
    /// on redis, against max_depth = 2) with no size limit, which is what produced a 25.1 M-node
    /// single-unit expansion and OOM-killed an 8 GiB scan.
    pub max_scc_depth: u32,
    /// Aggregate per-unit expansion budget: max spliced nodes admitted into one unit's inline
    /// variant. Over budget, the unit gets NO variant (never a truncated one), so this value
    /// never enters any fingerprint — it selects a variant's presence, never its content.
    ///
    /// A pure backstop. After `max_scc_depth` it binds on NOTHING measured: the largest unit on
    /// any of eight corpora is 12,232 spliced nodes (redis; next is linux/fs at 9,995, and p99
    /// anywhere is ≤ 3,077), and zero units truncate at any value in [25k, 500k]. The default is
    /// sited at **20× the largest unit ever observed** and ~100× below the pathology it exists to
    /// stop (a 25.1 M-node single-unit expansion that OOM-killed a 16 GiB scan). A `NormNode` is
    /// pinned at 64 B (`tree.rs`), so one pathological unit is bounded at ~16 MB. It is not set
    /// higher because `lib.rs` collects every `Expansion` before consuming any, so the aggregate
    /// ceiling scales with this value — no reason to loosen it past the margin actually needed.
    ///
    /// If this ever fires, `Stats::inline_budget_skipped_units` says so (and the terminal summary
    /// shows it): a backstop that drops a unit's inline-tier recall must never do it silently.
    pub max_expansion_nodes: u32,
    /// Skip a call site with more than this many resolution candidates
    /// (after the same-file → same-dir → repo-wide preference filter).
    pub max_candidates: usize,
    /// Caller-own floor for an inline-assisted match (source-present scoring): the larger
    /// side's DISTINCT caller-own aligned tokens (`au::OriginCounts::caller_tokens`) must
    /// reach this. Text spliced from the same callee on both sides exists once, so it is
    /// not evidence of duplication; without this floor a shared helper's mass manufactures
    /// clones between thin callers (the same failure `max_callee_tokens` guards). `None`
    /// = the unit floor (`Config::min_unit_floor`); `Some(0)` disables the gate.
    pub min_caller_tokens: Option<u32>,
}

impl Default for InlineCfg {
    fn default() -> Self {
        InlineCfg {
            enabled: true,
            max_callee_tokens: 120,
            max_depth: 2,
            max_scc_depth: 1,
            max_expansion_nodes: 250_000,
            max_candidates: 3,
            min_caller_tokens: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiProfileCfg {
    /// api-profile tier (spec §5.7, §9 `[api_profile]`): suspicion-only.
    pub enabled: bool,
    /// Weighted-Jaccard threshold; expect to tighten per §7.4(d).
    pub api_profile_sim: f64,
    /// Units with fewer distinct rare callees emit no signature.
    pub api_min_distinct_rare: usize,
}

impl Default for ApiProfileCfg {
    fn default() -> Self {
        ApiProfileCfg {
            enabled: true,
            // Spec §9 guessed 0.8 ("expect to tighten"); the §7.4(d) sweep
            // went the other way: the rare>=3 signature floor carries the
            // precision, and 0.8 leaves the tier inert (D29, CALIBRATION.md
            // Phase 4). 0.5/3 measured 55% useful-precision at n=20.
            api_profile_sim: 0.5,
            api_min_distinct_rare: 3,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TestsCfg {
    /// Test-code policy (spec §5.1) for test-only findings (`testrole::is_test_finding`).
    pub mode: TestsMode,
}

/// `[tests] mode`: where test-only findings go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TestsMode {
    /// Reported like production findings, in the main section.
    Normal,
    /// Their own report section, which never fails CI.
    #[default]
    Separate,
    /// Not reported.
    Exclude,
}

impl Default for TestsCfg {
    fn default() -> Self {
        TestsCfg {
            mode: TestsMode::Separate,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetrievalCfg {
    /// Which candidate-generation retriever runs. It is the SOLE source of near-tier
    /// candidates — retrieval is one candidate set, never a union of layers.
    /// Which candidate-generation retriever runs. The bake-off's entrants (minhash-lsh,
    /// winnowing, sourcerer-rare) implement the same `matchtree::Retriever` trait BENCH-SIDE
    /// (`examples/bakeoff.rs`) and are not selectable here: if it does not run in the shipped
    /// binary, it is not a variant. Matching-time only — retrieval is post-fingerprint, so
    /// this NEVER enters the extraction cache key (hash-neutral).
    pub retriever: RetrieverKind,
    /// §5.5.4 landmark pairs — rivalry winner (§7.4b, see CALIBRATION.md;
    /// hole-context hashes were dropped per the §5.5 rivalry clause).
    ///
    /// Master on/off for the landmark layer. Since landmark is the only retriever, `false`
    /// leaves the near tier with NO retriever at all: it proposes zero candidates and finds
    /// nothing. This is a kill-switch for near-tier retrieval, not a layer selector.
    /// Default `true`.
    pub landmark_pairs: bool,
    /// Minimum shared landmark-pair hashes for a candidate. The M3b value of 4
    /// cost real recall (D27 A/B: serde lost 15/43 pairs); 2 is recall-neutral.
    pub shared_landmarks_min: usize,
    /// Pair-event window for hashes with many owners; 0 = unlimited (df_cap
    /// already bounds the quadratic). The M3b window of 3 cost 30/43 pairs (D27).
    pub owner_pair_window: usize,
    /// Coverage-fraction candidate gate (docs/substantiality-metric.md §0.3):
    /// retain a landmark candidate only when its shared constellation is at least
    /// this fraction of the smaller unit's landmark set. A whole-unit clone covers
    /// most of each unit (accepted near-clones sit at median ~0.61); a coincidental
    /// boilerplate region covers little (rejected flood sits at ~0.06). Gating
    /// pre-AU cuts the landmark flood at zero recall cost: the live sweep found
    /// t=0.05 → recall 1.000, flood cut ~0.44 (fidelity-proven). A pure
    /// candidate-generation filter — it never touches the fingerprint or cache key
    /// (hash-neutral). 0 disables the gate.
    pub landmark_coverage_min: f64,
    /// Ordered near-tier FILTER cascade: a declarative list of named pre-`anti_unify`
    /// filters, each a PURE predicate on a candidate pair (pass/reject). A pair must
    /// pass ALL listed filters to reach `anti_unify`. The cascade is a conjunction, so
    /// order is result-invariant — it sets only short-circuit cost, never recall. Known
    /// filters:
    ///   - `coverage` — the §0.3 coverage-fraction filter, scoped to LANDMARK candidacy
    ///     (threshold = `landmark_coverage_min`). It runs in the landmark retriever's
    ///     phase, not as a per-pair `&Ctx` predicate. It applies UNCONDITIONALLY — there is
    ///     no second layer to re-propose a pair it drops — and is recall-neutral (measured:
    ///     no output change).
    ///   - `offset-histogram` — the Shazam Δoffset diagonal (spec §5.6), a consistency
    ///     predicate over the shared floor-3 subtree evidence.
    ///   - `h-tree` — H-tree-verify, the Δdepth diagonal (docs/substantiality-metric.md
    ///     §0.5), a consistency predicate over the SAME shared evidence (no extra walk).
    ///
    /// `anti_unify` is deliberately NOT a filter: it is the FIXED TERMINAL producer
    /// (yields the match, not pass/fail) and the dominant cost, run once on the pairs
    /// that survive every filter — the cascade exists precisely to minimize how many
    /// reach it (see its call site in `matchtree`). Keeping it out keeps this list
    /// homogeneous (pure predicates) and un-misorderable. The default
    /// `[coverage, offset-histogram, h-tree]` was promoted from `[coverage,
    /// offset-histogram]` after the whole-repo + inline-on byte-identical `verified_pairs`
    /// gate held (187=187, every clone-group set identical; only the diagnostic
    /// filter-rejection count moved, +98 = 98 fewer anti_unify calls — now attributed
    /// to `htree_rejected`). Unknown names error at
    /// load. Matching-time only — hash-neutral, never in the extraction cache key.
    pub filters: Vec<String>,

    /// How many following offset-sorted subtree peaks each peak is combinatorially
    /// paired with when forming constellation hashes (Shazam-style fan-out). The index
    /// carries ~`fan_out` hashes per peak, so this scales index size almost linearly.
    /// 0 disables landmark hashing (no pairs ⇒ no candidates). The dominant lever on
    /// the landmark constellation index — the largest memory row in a big scan — and
    /// on landmark generation, which is 41–46% of near-phase wall. Matching-time only —
    /// hash-neutral, never in the extraction cache key.
    pub landmark_fan_out: usize,
}

impl Default for RetrievalCfg {
    fn default() -> Self {
        RetrievalCfg {
            retriever: RetrieverKind::Landmark,
            landmark_pairs: true,
            shared_landmarks_min: 2,
            owner_pair_window: 0,
            landmark_coverage_min: 0.05,
            filters: vec![
                "coverage".into(),
                "offset-histogram".into(),
                "h-tree".into(),
            ],
            landmark_fan_out: 3,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScanCfg {
    /// Globs excluded from scanning, additive to .gitignore.
    pub exclude: Vec<String>,
    /// Path globs treated as generated code and skipped (spec §5.1).
    pub generated_paths: Vec<String>,
    /// Marker strings in the first 5 lines that flag a file as generated.
    pub generated_markers: Vec<String>,
}

impl Default for ScanCfg {
    fn default() -> Self {
        ScanCfg {
            exclude: Vec::new(),
            generated_paths: vec![
                "**/generated/**".into(),
                "*.pb.go".into(),
                "*_pb2.py".into(),
            ],
            generated_markers: vec![
                "@generated".into(),
                "DO NOT EDIT".into(),
                // Go generator convention (`// Code generated by X`) — many
                // generators omit the "DO NOT EDIT" suffix (M4a).
                "Code generated by".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Thresholds {
    /// Post-normalization unit size floor — the single most important
    /// precision knob (spec §5.1), for every language. 33 is the floor calibrated on the
    /// compact canonical IR trees (`40 × 0.815`, the IR/grammar-tree compaction ratio);
    /// TypeScript and Kotlin, which still lower through their per-language profiles, use the
    /// same floor (D84). See `Config::min_unit_floor`.
    pub min_unit_tokens: u32,
    pub min_seq_tokens: u32,
    /// Token floor for a subtree to enter `bag_set`. NOT a retrieval threshold: `bag_set`
    /// is not itself a candidate layer — it is a standalone bench-only helper
    /// (`matchtree::bag_set`) consumed by the retrieval bake-off's comparison retrievers
    /// (`examples/bakeoff.rs`), not part of `UnitDigest`.
    pub bag_min_subtree_tokens: u32,
    pub hole_hash_min_cover: f64,
    /// Near-tier offset-histogram vote floor, for every language: 4, calibrated on the compact
    /// IR trees (`5 × 0.815`; wild w6 lands at exactly 4 shared aligned subtrees). A near-tier
    /// pre-filter; AU's own divergence/hole gates still apply. See
    /// `Config::histogram_min_votes`.
    pub histogram_min_votes: u32,
    pub max_divergence: f64,
    pub max_holes: u32,
    pub fold_min_repeats: u32,
    /// Per-REP floor for an `internal-repeat` finding: a run is reported only when ONE
    /// repetition (the fold template) has at least this many normalized tokens. The
    /// extraction gate `template_tokens * count >= min_seq_tokens` bounds the run's TOTAL
    /// mass and so admits 3 x 10-token one-liners; this bounds the unit a reviewer would
    /// re-roll. Report-time only (applied at assembly, after the cache) — the fold itself,
    /// which is load-bearing canonicalization (t3-unroll convergence), is unaffected.
    /// `0` disables. D73: 15 drops 18 of the 21 labelled findings (all incidental) and keeps
    /// the tier's reference true positives (18 tokens per rep).
    pub repeat_min_template_tokens: u32,
    /// Micro-exact (D82): exact duplicates of units BELOW the unit floor are reported as
    /// `exact-normalized` groups at `prominence: micro` when the shared unit has at least
    /// this many tokens and passes the admission gate (`micro_exact_min_kinds`, and either
    /// cross-file with ≥ 2 external names or at most `micro_exact_max_literal_buckets`
    /// bucketed literals). `0` disables the pass.
    pub micro_exact_min_tokens: u32,
    /// Micro-exact admission: minimum distinct node kinds in the shared unit (a native
    /// node's tag counts as its own kind). Below it the unit is a one-idiom stub.
    pub micro_exact_min_kinds: u32,
    /// Micro-exact admission for a same-file or name-poor group: at most this many bucketed
    /// literals. Literal bucketing is what makes most small exact duplicates false (stubs and
    /// fakes differing only in their strings).
    pub micro_exact_max_literal_buckets: u32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds {
            min_unit_tokens: 33,
            min_seq_tokens: 30,
            bag_min_subtree_tokens: 6,
            hole_hash_min_cover: 0.5,
            histogram_min_votes: 4,
            // Spec §9 guessed 0.15; set empirically per §7.4(c) — see
            // CALIBRATION.md (whole-expression AU holes on realistic
            // subtree-substitution clones land at ~0.17).
            max_divergence: 0.18,
            max_holes: 5,
            fold_min_repeats: 3,
            repeat_min_template_tokens: 15,
            micro_exact_min_tokens: 15,
            micro_exact_min_kinds: 8,
            micro_exact_max_literal_buckets: 0,
        }
    }
}

/// `[retrieval] retriever`: the near tier's candidate generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RetrieverKind {
    /// The §5.5.4 rare-peak constellation retriever (the §7.4b rivalry winner).
    #[default]
    Landmark,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct NormalizeCfg {
    /// Literals whose identity is structural (spec §5.2.5). String literals are
    /// compared by their inner content, numeric literals by their text.
    pub literal_keep: Vec<String>,
}

impl Default for NormalizeCfg {
    fn default() -> Self {
        NormalizeCfg {
            literal_keep: vec!["0".into(), "1".into(), "-1".into(), "".into()],
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReportCfg {
    pub top: usize,
    /// `exact-region` findings below this token count are `Prominence::Micro` (D75):
    /// still reported, but ranked below every substantial finding, never gating
    /// `check`, and counted separately in the summary line.
    pub micro_region_tokens: u32,
    /// Substantiality line for `near-normalized` groups (D75): a near group whose
    /// template is below this many tokens is `Prominence::Micro` UNLESS it is replicated
    /// (see `micro_near_replicas`). 0 disables.
    pub micro_near_tokens: u32,
    /// Replication exemption: a micro-sized near group with at least this many
    /// members spanning ≥2 files is substantial (a pattern copied 3+ times is a
    /// missing helper whatever its size; a lone small pair is the shrug).
    pub micro_near_replicas: usize,
    /// PR mode: minimum tier that fails CI; "none" disables (Phase 3).
    pub fail_on: String,
    /// SARIF `partialFingerprints` source (spec §6.1/§9).
    pub sarif_fingerprint: SarifFingerprint,
    /// What to do with an `internal-repeat` finding that is a LITERAL TABLE: one statement per
    /// rep (`period == 1`) whose reps differ only in literal values (`litdom::LiteralDominance::
    /// literal_only`) — `out.extend(N.to_le_bytes())` x6, `project.write(path, text)` x3.
    /// Multi-statement literal-only runs (an unrolled loop) are never literal tables. Counted
    /// in `stats.internal_repeats_literal_table` in every mode (D73).
    pub literal_table_repeats: LiteralTableRepeats,
}

/// `[report] sarif_fingerprint`: what keys a SARIF alert across edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SarifFingerprint {
    /// Our structural/template-hash key in `partialFingerprints`, so an alert survives
    /// cosmetic drift (recommended).
    #[default]
    Structural,
    /// No key of ours: GitHub falls back to `primaryLocationLineHash` (churns on every edit).
    Line,
}

/// `[report] literal_table_repeats` (D73): the fate of a literal-table `internal-repeat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LiteralTableRepeats {
    /// Not reported.
    #[default]
    Drop,
    /// Reported as a substantial finding, like any other internal repeat.
    Report,
    /// Reported at `Prominence::Micro`: ranked last, never gating `check`, SARIF `note`.
    Micro,
}

impl Default for ReportCfg {
    fn default() -> Self {
        ReportCfg {
            top: 20,
            micro_region_tokens: 60,
            micro_near_tokens: 60,
            micro_near_replicas: 3,
            fail_on: "exact-normalized".into(),
            sarif_fingerprint: SarifFingerprint::Structural,
            literal_table_repeats: LiteralTableRepeats::Drop,
        }
    }
}

impl Default for ConfigV1 {
    fn default() -> Self {
        ConfigV1 {
            version: CURRENT_VERSION,
            scan: ScanCfg::default(),
            thresholds: Thresholds::default(),
            normalize: NormalizeCfg::default(),
            report: ReportCfg::default(),
            tests: TestsCfg::default(),
            retrieval: RetrievalCfg::default(),
            inline: InlineCfg::default(),
            api_profile: ApiProfileCfg::default(),
            baseline: BaselineCfg::default(),
            cache: CacheCfg::default(),
            memory: MemoryCfg::default(),
            metrics: MetricsCfg::default(),
        }
    }
}

/// The registry of the file's versions: 1 to 1, so no step yet (see the module doc for how
/// version 2 is added).
pub fn registry() -> Result<Registry<Config>, RegistryError> {
    Registry::<Config>::builder(CURRENT_VERSION, CURRENT_VERSION).build()
}

/// Where the version is (the root key `version`), and the type each version's text loads as.
/// An unstamped file is refused: the layout's default, never `Unstamped::As`.
fn layout() -> Layout<Toml> {
    Layout::new(Toml).root_key("version").at::<ConfigV1>(1)
}

/// A diagnostic in English: its message in the en-US catalog `ftl` (a crate's `EN_US.1`).
struct English<'a>(&'a str, &'a dyn coded_diagnostic::Diagnostic);

impl std::fmt::Display for English<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        coded_diagnostic::catalog::render(self.0, self.1, f)
    }
}

/// `e`, a refusal of the file at `path`, in words that say what to do about it. The two a
/// user meets on an upgrade are reprise's own words; the rest are tidemark's, in English.
fn refused(path: &Path, e: &FilesError) -> anyhow::Error {
    let file = path.display();
    match e {
        FilesError::Migrate {
            cause: MigrateError::NoVersion { .. },
            ..
        } => anyhow::anyhow!(
            "loading {file}: it has no `version` key; add `version = {CURRENT_VERSION}` as its \
             first line (reprise.toml is versioned)"
        ),
        FilesError::Migrate {
            cause: MigrateError::TooNew { found, current },
            ..
        } => anyhow::anyhow!(
            "loading {file}: it is version {found}, newer than version {current}, the newest \
             this build of reprise reads; upgrade reprise"
        ),
        FilesError::Migrate { cause, .. } => {
            let why = English(tidemark::EN_US.1, cause).to_string();
            anyhow::anyhow!("loading {file}: {}", why.trim_end())
        }
        // A parse error, an unknown key or a bad value: the file is not named by tidemark.
        other => {
            let why = English(tidemark_files::EN_US.1, other).to_string();
            anyhow::anyhow!("loading {file}: {}", why.trim_end())
        }
    }
}

impl Config {
    /// Load `reprise.toml` from the scan root if present, else defaults.
    pub fn load(root: &Path) -> anyhow::Result<Config> {
        let path = root.join(FILE);
        if !path.is_file() {
            return Ok(Config::default());
        }
        let path =
            std::path::absolute(&path).with_context(|| format!("reading {}", path.display()))?;
        let registry = registry().context("reprise.toml's version registry")?;
        let dir = path.parent().unwrap_or(&path);
        let fs = file_system::Os::new(os::host(), dir)
            .with_context(|| format!("reading {}", path.display()))?;
        // Every table is `deny_unknown_fields`: a misspelled or removed key is an error
        // naming the key, never a silent default. Bad enum values fail on the same path.
        let config = load_file(&fs, &path, &layout(), &registry)
            .map(|loaded| loaded.migrated.object)
            .map_err(|e| refused(&path, &e))?;
        config.validate()?;
        Ok(config)
    }

    /// Effective inline caller-own floor (`[inline] min_caller_tokens`, default the unit floor).
    pub fn inline_caller_floor(&self) -> u32 {
        self.inline
            .min_caller_tokens
            .unwrap_or_else(|| self.min_unit_floor())
    }

    /// The post-normalization unit-size floor (`[thresholds] min_unit_tokens`). A
    /// report/filter parameter, NOT a canonical-form input (it does not enter the
    /// fingerprint or cache key).
    pub fn min_unit_floor(&self) -> u32 {
        self.thresholds.min_unit_tokens
    }

    /// The near-tier offset-histogram vote floor (`[thresholds] histogram_min_votes`): a
    /// matching-time pre-filter, NOT a canonical-form input; AU's divergence/hole gates still
    /// bound precision. E.g. flask's `max_content_length`/`max_form_memory_size` near-clone
    /// lands at exactly 4 shared aligned subtrees, and AU then accepts it at divergence 0.06.
    pub fn histogram_min_votes(&self) -> u32 {
        self.thresholds.histogram_min_votes
    }

    /// Reject invalid enumerated values at load time with the full value list
    /// (a typo in `fail_on` must not surface only when `check` runs in CI).
    fn validate(&self) -> anyhow::Result<()> {
        crate::report::Tier::parse_fail_on(&self.report.fail_on)
            .map_err(|e| anyhow::anyhow!("reprise.toml [report] fail_on: {e}"))?;
        crate::matchtree::validate_filters(&self.retrieval.filters)
            .map_err(|e| anyhow::anyhow!("reprise.toml [retrieval] filters: {e}"))?;
        // `fold_min_repeats` is a run-length floor AND the divisor in fold.rs's period loop
        // (`(n - i) / min_repeats`). Zero divides by zero and panics mid-scan, so reject it at
        // load: a repeat is at least two occurrences, so the meaningful floor is >= 1.
        if self.thresholds.fold_min_repeats == 0 {
            anyhow::bail!(
                "reprise.toml [thresholds] fold_min_repeats: must be >= 1 (got 0); \
                 it is the minimum run length AND the fold-period divisor"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn inline_scc_and_budget_defaults_are_pinned() {
        // `max_scc_depth = 1` is the documented "inline an SCC partner once" intent
        // (src/inline.rs module doc); the aggregate
        // `max_expansion_nodes = 250_000` backstop sits 20x above the largest unit
        // measured on any of eight corpora (redis, 12,232 spliced nodes) and ~100x
        // below the 25.1 M-node pathology it exists to stop. Zero units truncate at
        // any value in [25k, 500k], so the default is inert by measurement, not hope.
        let cfg = Config::default();
        assert_eq!(cfg.inline.max_scc_depth, 1);
        assert_eq!(cfg.inline.max_expansion_nodes, 250_000);
    }

    #[test]
    fn floors_are_the_ir_calibrated_values() {
        // D84: one floor per knob, for every language, at the IR-calibrated values.
        let cfg = Config::default();
        assert_eq!(cfg.min_unit_floor(), 33);
        assert_eq!(cfg.histogram_min_votes(), 4);
    }

    #[test]
    fn default_filters_are_coverage_offset_h_tree() {
        // The promoted default: coverage (landmark-scoped) + both consistency filters.
        // anti_unify is NOT a filter — it is the fixed terminal producer.
        assert_eq!(
            Config::default().retrieval.filters,
            vec![
                "coverage".to_string(),
                "offset-histogram".to_string(),
                "h-tree".to_string(),
            ]
        );
    }

    /// Every table rejects a key reprise does not have, naming it: an unknown key in any
    /// section is an error, never a silent default. One case per section, so a section that
    /// loses `deny_unknown_fields` fails here.
    #[test]
    fn unknown_key_in_every_section_is_rejected_naming_it() {
        for section in [
            "", // top level
            "[scan]\n",
            "[thresholds]\n",
            "[normalize]\n",
            "[report]\n",
            "[tests]\n",
            "[retrieval]\n",
            "[inline]\n",
            "[api_profile]\n",
            "[baseline]\n",
            "[cache]\n",
            "[memory]\n",
            "[metrics]\n",
        ] {
            let toml = format!("{section}no_such_key = 1\n");
            let err = toml::from_str::<Config>(&toml).unwrap_err().to_string();
            assert!(
                err.contains("unknown field") && err.contains("no_such_key"),
                "{section:?}: error names the unknown key: {err}"
            );
        }
        // An unknown top-level TABLE is an unknown key of `Config`.
        let err = toml::from_str::<Config>("[thresholdz]\nmax_holes = 7\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("thresholdz"), "names the unknown table: {err}");
    }

    /// A typo one letter from a real key is rejected, not read as "unset, use the default".
    #[test]
    fn typo_near_a_real_key_is_rejected() {
        for (toml, bad) in [
            ("[thresholds]\nmax_divergnce = 0.2\n", "max_divergnce"),
            ("[thresholds]\nmin_unit_token = 40\n", "min_unit_token"),
            ("[report]\nfail-on = \"none\"\n", "fail-on"),
        ] {
            let err = toml::from_str::<Config>(toml).unwrap_err().to_string();
            assert!(err.contains(bad), "error names {bad}: {err}");
        }
    }

    /// Keys reprise no longer has are rejected like any other unknown key; no shim.
    #[test]
    fn removed_keys_are_rejected() {
        for (toml, bad) in [
            ("[thresholds]\ncandidate_sim = 0.70\n", "candidate_sim"),
            ("[cache]\nenabled = false\n", "enabled"),
            ("[normalize]\nnormalizer = \"ir\"\n", "normalizer"),
        ] {
            let err = toml::from_str::<Config>(toml).unwrap_err().to_string();
            assert!(
                err.contains("unknown field") && err.contains(bad),
                "error names the removed key {bad}: {err}"
            );
        }
    }

    /// `[cache] shared_root` is `serde(skip)`: internal, set by `check`, never a config key.
    /// `[baseline] pinned` is a serde alias of `ref`, so both spellings load.
    #[test]
    fn skipped_fields_are_not_keys_and_aliases_are() {
        let err = toml::from_str::<Config>("[cache]\nshared_root = \"/x\"\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("shared_root"), "{err}");
        for k in ["ref", "pinned"] {
            let cfg: Config = toml::from_str(&format!("[baseline]\n{k} = \"v1\"\n")).unwrap();
            assert_eq!(cfg.baseline.pinned.as_deref(), Some("v1"));
        }
    }

    /// `Config::load` names the file it rejected along with the key.
    #[test]
    fn load_error_names_file_and_key() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("reprise.toml"),
            "version = 1\n[thresholds]\nmax_divergnce = 0.2\n",
        )
        .unwrap();
        let err = format!("{:#}", Config::load(dir.path()).unwrap_err());
        assert!(err.contains("reprise.toml"), "names the file: {err}");
        assert!(err.contains("max_divergnce"), "names the key: {err}");
    }

    /// `text` written as `reprise.toml` in a fresh directory, and what `Config::load` says.
    fn load_text(text: &str) -> (tempfile::TempDir, anyhow::Result<Config>) {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("reprise.toml"), text).unwrap();
        let loaded = Config::load(dir.path());
        (dir, loaded)
    }

    /// `version` is required (D93): a file without it is refused, naming the file and saying
    /// what to add, never read as version 1. An otherwise-empty file too.
    #[test]
    fn load_refuses_a_file_without_version_naming_it() {
        for text in ["[thresholds]\nmax_holes = 7\n", ""] {
            let (_dir, loaded) = load_text(text);
            let err = format!("{:#}", loaded.unwrap_err());
            assert!(err.contains("reprise.toml"), "names the file: {err}");
            assert!(err.contains("version = 1"), "says to add the key: {err}");
        }
    }

    /// Version 1 loads, its keys read and the rest defaulted.
    #[test]
    fn load_reads_version_1() {
        let (_dir, loaded) = load_text("version = 1\n[thresholds]\nmax_holes = 7\n");
        let cfg = loaded.unwrap();
        assert_eq!(cfg.version, 1);
        assert_eq!(cfg.thresholds.max_holes, 7);
        assert_eq!(cfg.min_unit_floor(), Config::default().min_unit_floor());
    }

    /// A version newer than this build reads is refused, naming the file and both versions.
    #[test]
    fn load_refuses_a_newer_version_naming_both() {
        let (_dir, loaded) = load_text("version = 2\n");
        let err = format!("{:#}", loaded.unwrap_err());
        assert!(err.contains("reprise.toml"), "names the file: {err}");
        assert!(
            err.contains("version 2") && err.contains("version 1"),
            "names both versions: {err}"
        );
    }

    /// A `version` that is not a non-negative integer is refused, naming the file.
    #[test]
    fn load_refuses_a_version_that_is_not_an_integer() {
        for text in ["version = \"1\"\n", "version = -1\n", "version = 1.0\n"] {
            let (_dir, loaded) = load_text(text);
            let err = format!("{:#}", loaded.unwrap_err());
            assert!(
                err.contains("reprise.toml"),
                "{text:?}: names the file: {err}"
            );
            assert!(err.contains("version"), "{text:?}: names the key: {err}");
        }
    }

    /// An unknown key is still refused through the registry, in any table (D89).
    #[test]
    fn load_refuses_unknown_keys_at_version_1() {
        for text in [
            "version = 1\nno_such_key = 1\n",
            "version = 1\n[thresholdz]\nmax_holes = 7\n",
            "version = 1\n[memory]\nno_such_key = 1\n",
        ] {
            let (_dir, loaded) = load_text(text);
            let err = format!("{:#}", loaded.unwrap_err());
            assert!(
                err.contains("reprise.toml"),
                "{text:?}: names the file: {err}"
            );
            assert!(
                err.contains("unknown field"),
                "{text:?}: says the key is unknown: {err}"
            );
        }
    }

    /// No `reprise.toml` is the default config, at the current version.
    #[test]
    fn load_without_a_file_is_the_default() {
        let dir = tempfile::TempDir::new().unwrap();
        let cfg = Config::load(dir.path()).unwrap();
        assert_eq!(cfg.version, super::CURRENT_VERSION);
        assert_eq!(
            cfg.thresholds.max_holes,
            Config::default().thresholds.max_holes
        );
    }

    /// The registry builds: its versions line up with the layout's.
    #[test]
    fn registry_builds() {
        super::registry().unwrap();
    }

    /// Every enumerated key rejects an unknown value at DESERIALIZE (load) time, naming the
    /// bad value — a typo never falls through to a default. `winnowing` is a bench-side
    /// retriever the shipping binary cannot run; `excluded` once routed all-test groups into
    /// the CI-gating main section; `enabled` is not a cache mode.
    #[test]
    fn enumerated_keys_reject_unknown_values_at_load() {
        for (toml, bad) in [
            ("[retrieval]\nretriever = \"winnowing\"\n", "winnowing"),
            ("[tests]\nmode = \"excluded\"\n", "excluded"),
            ("[report]\nsarif_fingerprint = \"structual\"\n", "structual"),
            ("[memory]\nforce_gate = \"alway\"\n", "alway"),
            ("[cache]\nmode = \"enabled\"\n", "enabled"),
            ("[cache]\nmode = \"perfile\"\n", "perfile"),
        ] {
            let err = toml::from_str::<Config>(toml).unwrap_err().to_string();
            assert!(err.contains(bad), "error names the bad value {bad}: {err}");
        }
    }

    #[test]
    fn enumerated_keys_accept_every_variant_and_default() {
        use super::{CacheMode, ForceGate, RetrieverKind, SarifFingerprint, TestsMode};
        let parse = |t: &str| -> Config {
            let c: Config = toml::from_str(t).unwrap();
            c.validate().unwrap();
            c
        };
        for (v, want) in [
            ("normal", TestsMode::Normal),
            ("separate", TestsMode::Separate),
            ("exclude", TestsMode::Exclude),
        ] {
            assert_eq!(
                parse(&format!("[tests]\nmode = \"{v}\"\n")).tests.mode,
                want
            );
        }
        for (v, want) in [
            ("structural", SarifFingerprint::Structural),
            ("line", SarifFingerprint::Line),
        ] {
            let c = parse(&format!("[report]\nsarif_fingerprint = \"{v}\"\n"));
            assert_eq!(c.report.sarif_fingerprint, want);
        }
        for (v, want) in [
            ("auto", ForceGate::Auto),
            ("always", ForceGate::Always),
            ("never", ForceGate::Never),
        ] {
            assert_eq!(
                parse(&format!("[memory]\nforce_gate = \"{v}\"\n"))
                    .memory
                    .force_gate,
                want
            );
            assert_eq!(ForceGate::parse(v), Some(want));
        }
        for (v, want) in [("per-file", CacheMode::PerFile), ("off", CacheMode::Off)] {
            assert_eq!(
                parse(&format!("[cache]\nmode = \"{v}\"\n")).cache.mode,
                want
            );
        }
        assert_eq!(
            parse("[retrieval]\nretriever = \"landmark\"\n")
                .retrieval
                .retriever,
            RetrieverKind::Landmark
        );
        let d = Config::default();
        assert_eq!(d.tests.mode, TestsMode::Separate);
        assert_eq!(d.report.sarif_fingerprint, SarifFingerprint::Structural);
        assert_eq!(d.memory.force_gate, ForceGate::Auto);
        assert_eq!(d.cache.mode, CacheMode::PerFile);
        assert_eq!(d.retrieval.retriever, RetrieverKind::Landmark);
    }

    #[test]
    fn validate_rejects_an_unknown_filter() {
        let toml = "[retrieval]\nfilters = [\"offset-histogram\", \"bogus\"]\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        let err = cfg.validate().unwrap_err().to_string();
        assert!(err.contains("bogus"), "error names the bad filter: {err}");
        assert!(err.contains("coverage"), "error lists the known set: {err}");
    }

    #[test]
    fn validate_rejects_anti_unify_as_a_filter() {
        // anti_unify is the fixed terminal, never a filter — listing it is an error.
        let toml = "[retrieval]\nfilters = [\"offset-histogram\", \"anti-unify\"]\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_rejects_fold_min_repeats_zero() {
        // `fold_min_repeats = 0` is the divisor in fold.rs's period loop — it must fail at
        // LOAD, not panic 'attempt to divide by zero' mid-scan.
        let toml = "[thresholds]\nfold_min_repeats = 0\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        let err = cfg.validate().unwrap_err().to_string();
        assert!(
            err.contains("fold_min_repeats"),
            "error names the key: {err}"
        );
        assert!(err.contains(">= 1"), "error states the bound: {err}");
    }

    #[test]
    fn validate_accepts_positive_fold_min_repeats() {
        for n in [1u32, 2, 3, 8] {
            let toml = format!("[thresholds]\nfold_min_repeats = {n}\n");
            let cfg: Config = toml::from_str(&toml).unwrap();
            assert!(cfg.validate().is_ok(), "should accept fold_min_repeats={n}");
        }
    }

    #[test]
    fn metrics_defaults_are_pinned() {
        // The three history/co-change knobs, defaulted so `reprise metrics` runs
        // with zero config. `cochange_max_commit_files = 50` is the bulk-refactor
        // cutoff (a 200-file rename commit couples every pair in it, which is
        // noise, not co-change); `min_support = 2` is the floor at which "changed
        // together" means anything at all; `history_max_commits = 500` caps the
        // per-commit walk `--history N` can ask for.
        let m = Config::default().metrics;
        assert_eq!(m.cochange_max_commit_files, 50);
        assert_eq!(m.cochange_min_support, 2);
        assert_eq!(m.history_max_commits, 500);
    }

    #[test]
    fn metrics_keys_never_enter_the_cache_key() {
        // `cache::key`'s contract is "extraction-relevant config" (src/cache.rs).
        // The metrics knobs change no extracted fingerprint — they select which
        // COMMITS a metrics run walks and which pairs it reports. Feeding them
        // into the key would invalidate every cached file whenever a metrics knob
        // moved, and would do it silently.
        let base = Config::default();
        let mut moved = Config::default();
        moved.metrics.cochange_max_commit_files = 7;
        moved.metrics.cochange_min_support = 99;
        moved.metrics.history_max_commits = 3;
        assert_eq!(
            crate::cache::key("src/lib.rs", "fn a() {}", &base),
            crate::cache::key("src/lib.rs", "fn a() {}", &moved),
        );
    }

    #[test]
    fn metrics_table_loads_from_toml() {
        let toml = "[metrics]\ncochange_min_support = 5\nhistory_max_commits = 42\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.metrics.cochange_min_support, 5);
        assert_eq!(cfg.metrics.history_max_commits, 42);
        // Unspecified keys keep their defaults (serde(default) on the table).
        assert_eq!(cfg.metrics.cochange_max_commit_files, 50);
    }

    #[test]
    fn validate_accepts_reordered_and_empty_filter_lists() {
        // Filters are reorder-safe (a conjunction); an empty list is legal
        // (anti_unify still runs as the fixed terminal).
        for spec in [
            "filters = [\"h-tree\", \"offset-histogram\", \"coverage\"]",
            "filters = []",
        ] {
            let cfg: Config = toml::from_str(&format!("[retrieval]\n{spec}\n")).unwrap();
            assert!(cfg.validate().is_ok(), "should accept: {spec}");
        }
    }
}
