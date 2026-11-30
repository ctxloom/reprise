# Changelog

All notable changes to reprise. Format follows [Keep a Changelog](https://keepachangelog.com/);
this project adheres to [Semantic Versioning](https://semver.org/).

Per-phase measured evidence is in [`CALIBRATION.md`](CALIBRATION.md); every
deviation from the spec is in [`DECISIONS.md`](DECISIONS.md).

## [0.1.0-dev] — unreleased

The initial implementation, built in four phases against the Rev 9 spec
(`docs/PLAN.md`). Not yet published to crates.io (license pending — DECISIONS.md D33).

### Memory
- **A scan in a cgroup smaller than its peak completes instead of being OOM-killed (D92).** The
  memory gate reads RSS again after inline and before the near-tier join, not only at the end of
  extraction, which saw 38% of redis's peak. A late trip spills every tree there. Once over
  budget, freed pages go back to the OS (`tikv-jemalloc-ctl`), so a spill lowers the RSS a cgroup
  kills on. Inline expands and finishes each unit in one pass, so the corpus never holds every
  spliced tree at once. A 512 MiB-capped redis scan completes at a 375 MB peak; it was
  OOM-killed before, under `auto` and under `always`. Output is unchanged.
  `stats.memory_gate_rss_bytes` is replaced by `stats.memory_gate_reads`: one
  `{boundary, rss_bytes, tripped}` per reading, where `boundary` is `extraction`,
  `post-inline` or `pre-join`.

### Normalizers
- **One normalizer per language, not a setting (D84).** `[normalize] normalizer` and the
  `historical` normalizer for Rust, Python and Go are gone: Rust, Python, Go and C always lower
  to the canonical IR, and TypeScript and Kotlin through their per-language profiles. The
  `min_unit_tokens_ir` / `histogram_min_votes_ir` twins are gone too: `min_unit_tokens` (33)
  and `histogram_min_votes` (4) carry the IR-calibrated values, for every language.
  `EXTRACTION_VERSION` 12. `just bench-mutations-ir` and `-historical` are gone.
- **The inliner fires for TypeScript and Kotlin (D84).** It inlined nothing in either: the TS
  body is a `statement_block`, and Kotlin calls carry no `function` field and its functions no
  `body` field. Statement-site helpers and mutual recursion now inline in both, scored
  source-present per D72. The Kotlin api-profile tier, which read the same callee, now forms
  signatures.

- **Go `if` and `switch` initializers are lowered (D90).** `if err := f(); err != nil {…}` and
  `switch x := f(); x {…}` dropped the initializer, so two functions that differed only in
  what their initializers call were exact clones with divergence 0, and an `err` the
  initializer binds read as an external name. The statement now lowers to `Block{ init; stmt }`,
  the scope Go gives it. `EXTRACTION_VERSION` 14, `ir::kind::SCHEME_VERSION` 8.

### Precision — measured against 604 hand-labelled findings
- **Source-present scoring for `inline-assisted` (D72).** Code the inliner splices in
  may align two members but scores nothing: a group's `token_count` is its
  source-present (caller-own) token count, and its `value`, divergence and similarity
  stand on that text alone. Two thin callers of one helper no longer match on the
  helper's body (new `[inline] min_caller_tokens`, default the unit floor); a caller
  still matches a copy with the helper's body written out. New stats:
  `retrieval.inline_caller_floor_rejected`, `retrieval.inline_source_divergence_rejected`.
- **`internal-repeat` report gate (D73).** A finding needs at least
  `[thresholds] repeat_min_template_tokens` (15) tokens per repetition, and a
  single-statement run whose repetitions differ only in literals is dropped as a literal
  table (`[report] literal_table_repeats = "drop"`; `"report"` keeps it, `"micro"` keeps it
  at micro prominence). Both are counted:
  `stats.internal_repeats_below_rep_floor`, `stats.internal_repeats_literal_table`. The
  fold itself is unchanged. New `litdom` module: the literal census and
  `group_divergence`, a cross-unit literal-divergence measure. bench-mutations gains an
  `ir-unrolled-table` class that guards the tier's recall.
- **Operators inside Rust macros reach the fingerprint (D80).** A macro's token tree kept
  its identifiers and literals but dropped every anonymous token, so `assert!(x)` and
  `assert!(!x)` grouped as `exact-normalized` with divergence 0. Operator tokens (`!`,
  `-`, `&`, `*`, `?`, comparisons, arithmetic, logical, assignment, ranges) are now
  leaves of the token tree on both normalizers; delimiters, separators and path
  punctuation are still dropped. Macros stay unexpanded (D44).
- **Swapped and opposite comparisons are no longer identical (D87, D88).** A Local↔Local
  leaf mismatch is a free rename only when the use-site locals form a consistent one-to-one
  map, as D14 states. Before, every such mismatch was free, so `total < count` matched
  `total > count` and `count < total` at divergence 0. Locals are now numbered per binding,
  not per name, so a shadowed rebinding (`let text = …; let text = text.join(…)`) is
  recognised as a consistent rename rather than a swap. Binder sites keep their free
  renames, and TypeScript/Kotlin keep the per-name rule. Measured against the 604 labels:
  no strong group lost; three strong groups merge into one five-member `exact-normalized`
  group.
- **Rust `&mut x` differs from `&x` (D86).** A mutable borrow lowers with its own operator
  label, so shared and mutable twins (`get`/`get_mut`) cost one hole instead of matching
  exactly. Inside macro token trees the two are still indistinguishable.
- **An inconsistent update of a micro group is micro (D81).** The finding carries its base
  group's prominence (stored in the base-state snapshot), so it never fails `check`.
- **Micro-exact (D82).** Exact duplicates of units below the unit floor are reported as
  `exact-normalized` groups at `prominence: micro` when they pass an admission gate: at
  least `[thresholds] micro_exact_min_tokens` (15) tokens and `micro_exact_min_kinds` (8)
  distinct node kinds, and either cross-file with two external names or at most
  `micro_exact_max_literal_buckets` (0) bucketed literals. No new tier or section; they
  never gate `check`. Rejections are counted in `stats.micro_exact_rejected`.
- **`prominence` on every group (D75).** `"substantial"` or `"micro"`, one
  classification for both micro notions: `exact-region` below `micro_region_tokens`,
  and — new — `near-normalized` below `[report] micro_near_tokens` (60) unless
  replicated (`micro_near_replicas`, 3 members across ≥2 files). Micro groups are still
  reported but rank below every substantial group (micro regions now rank last too),
  never gate `check`, are SARIF level `note`, and are counted apart in the summary
  line. `stats.regions_substantial` is replaced by `stats.micro_by_tier`.

- **Test routing by role (D78).** Every member carries `role`: `production`,
  `test-support` or `test-body`. Only a finding whose every member is a test body goes to
  the test section; duplicated test helpers and fixtures stay in the main report. Rust
  classifies by harness attribute (`#[test]`, `#[tokio::test]`, `#[bench]`, `#[rstest]`,
  `#[test_case]`) and test context (`cfg(test)` scope, `foo.test.rs`/`tests.rs`, `tests/`),
  so `#[cfg_attr(test, …)]` on production code no longer marks it as a test.
  `stats.unit_roles { production, test_support, test_body }` replaces `stats.test_units`.

### Config
- **`reprise.toml` is versioned; `version = 1` is required (D93).** A `reprise.toml` must carry
  a top-level `version` key, before any table. A file without it is refused (exit 2) with
  `loading <path>: it has no `version` key; add `version = 1` as its first line`, and a
  version newer than the build reads is refused naming both versions. The file is read through
  rust-support's `tidemark` migration registry (the one cherenkov's `cherenkov.toml` uses), so
  a later version 2 migrates older files in memory. A missing file is still the defaults.
  **Existing `reprise.toml` files must add `version = 1`.**
- **Unknown keys are an error (D89).** Every table, and the top level, rejects a key
  reprise does not have: `scan`, `check` and `metrics` exit 2 naming the key and the
  `reprise.toml` path. A typo or a removed key (`candidate_sim`, `[cache] enabled`,
  `[normalize] normalizer`) no longer runs silently with defaults.
- **Modes are enums (D79).** `[tests] mode` (`normal`/`separate`/`exclude`),
  `[report] sarif_fingerprint` (`structural`/`line`), `[memory] force_gate`
  (`auto`/`always`/`never`) and `[retrieval] retriever` (`landmark`) reject an unknown value
  when `reprise.toml` is parsed. `[cache] mode = "per-file" | "off"` (default `per-file`)
  replaces `[cache] enabled`.
- **`[thresholds] candidate_sim` is deleted.** Nothing read it once reprise-mcp's
  `find_similar` began using production's size gate and acceptance rule
  (`matchtree::size_gate_passes`, `matchtree::is_accepted`). A `reprise.toml` that sets it
  is rejected as an unknown key.

### Mutation testing
- **`just mutants GLOB` runs cherenkov (D85).** Mutants are applied under GDB, with no
  source edits and no worktree, and are judged by the whole workspace's tests
  (`.cargo/mutants.toml`: `test_workspace = true`). Runs are resumable
  (`--store .cherenkov/store/runs.sqlite`) and bounded by `MUTANTS_JOBS` (default 2).
  Per-module verdicts are committed under `.cherenkov/verdicts/`. A kill rate counts only
  the mutants cherenkov can judge, so state it with its `unsupported` count. A
  workspace-scoped run peaks near 15 GB for one module, so run it on a quiet machine.

### Report
- **Templates show every compared position (D76).** A labelled node with a subtree (a
  macro invocation, a pattern) renders its children as `label(child, …)`, so holes inside
  it are visible: `macro_invocation(format, token_tree(STR, v0, ⟨h1⟩))`, not
  `macro_invocation`. Fingerprints and grouping are unchanged.
- **LSP severity follows prominence.** A micro finding is a `Hint` diagnostic, a
  substantial one `Information`; `data.prominence` carries the value. MCP `reprise_scan`
  returns `prominence` on every group.

### Cache
- **Stale caches are evicted (D77).** Per-file cache entries live in a generation
  directory named by the version legs; a scan deletes every other generation and the
  old flat layout (`stats.cache_evicted_entries`, `stats.cache_evicted_bytes`).
  `check`'s base-state snapshots are bounded by the new `[cache] base_state_entries`
  (8, least recently used evicted).
- **The cache is keyed on the sources reprise was built from (D91).** A build-time hash of
  `src/` and the tree-sitter versions in `Cargo.lock` replaces the hand-bumped
  `EXTRACTION_VERSION`, so two builds from different sources never read each other's entries.

### Structural metrics — the `metrics` command
- New report-only `reprise metrics <path>` with `--format terminal|json`, `--top N`,
  `--at <git-ref>`, `--history <N>`, and `--layers`. Exits 0 or 2, never 1: a coupling
  number is not a CI gate.
- LCOM4 cohesion per container, and per-language dependency-graph coupling (Martin
  Ca/Ce/I/A/D, cycles, propagation cost) at each language's native granularity — Go by
  package directory, everyone else by file, never pooled across languages.
- `--history N` reads each commit's tree from the git object store (no checkout, no
  worktree) and reports a per-commit metric series plus the file-level co-change matrix.
  Affordable because extracted facts are memoized by (blob oid, path): 209x a cold scan
  without it, 9.0x with it (D59).
- `--layers` compares static/co-change/clone coupling and ranks the disagreements. Off
  by default and explicitly unvalidated — a hypothesis under pre-registered testing
  (D61, D63), never a gate.
- Reporting refuses to print a number nobody measured: no LCOM4 below two methods, no
  distance ranking for edgeless nodes (excluded and counted), `n/a` propagation cost
  when nothing resolved, `external` kept distinct from `unknown`, resolver accuracy
  printed with the corpus it was measured on, and languages without a resolver counted
  as uncovered rather than scored.

### Resolver fixes found while building the above
- **Rust**: in-repo workspace path dependencies produced no edge and were counted
  `unresolved_external` — "not a failure" — hiding real coupling. Now resolved
  across crates; ripgrep 185 -> 228 edges, 0 false positives against the declared
  dependency graph (D63).
- **Go**: the same defect at larger scale — a multi-module repo resolved almost
  nothing. etcd 2 -> 2060 edges with 0 oracle false positives, and one semantics for
  every repo rather than a fork on module count (D64).
- **Python**: the mirror defect — a fixture or vendored package copy could shadow the
  real one, silently emitting a false edge into fixture code. An ambiguous import is
  now the resolver's error term, matching C, which already refused to guess (D66).
- All four wave-1 resolvers audited against the same question: what happens when a
  repo has more than one root (D66).

### Memory gate
- The spill gate now **measures** resident memory instead of predicting it. It
  previously estimated the scan's residency from unit and token counts; measured across
  eight corpora that model under-predicted actual peak every time — by up to 5x, past
  the gate's own 15% hysteresis on seven of the eight — while over-predicting at
  Linux-kernel scale. Under-prediction leaves the gate shut when it must open, which in
  a memory-capped CI container is an OOM kill (D70).
- Removed: `memory_estimated_bytes` from scan stats, and the five calibration constants
  behind the model. `memory_peak_bytes` and the gate's own readings (`memory_gate_reads`, D92) remain.
- The gate decision is no longer reproducible per (corpus, config, budget): a scan near
  the trip point may spill on one run and not the next. Output is unaffected — verified
  byte-identical before/after on eight corpora and resident-vs-spilled on four. Pin
  `force_gate` to fix the path.

### Phase 1 — skeleton + exact tier (Rust, Python)
- tree-sitter parsing, unit extraction, and normalization (strip/loop-decompose/
  abstract identifiers+literals/dead-syntax); whole-unit Merkle structural hash and
  bucket grouping; minimal terminal report.
- Gate met: 100% Type-1/Type-2 mutation recall; scans its own repo; a ~100k-LOC
  scan runs in 0.11 s (target < 30 s).

### Phase 2 — sequence tier, near-miss tier, folding
- Suffix-array sequence tier for exact runs; full Rust/Python desugaring; sibling-run
  folding; subtree-hash bags and Shazam-style landmark pairs with offset-histogram
  verification; anti-unification with Smith-Waterman list alignment and factorability
  classification; ranking, template rendering, JSON output, and the test-code policy.
- Retrieval rivalry resolved: landmark pairs kept, hole-context hashes dropped (D16).
- Gate met: 100% per Type-3 mutation class and tail-recursion; 0% on the designed-to-fail
  controls; 100% precision on the (small) manual sample.

### Phase 3 — inliner, baseline/drift, PR mode, remaining languages
- Best-effort inliner with the mutual-recursion SCC chain, and the suspicion-only
  api-profile tier (M3a).
- `check` against a base git ref (a pinned `[baseline] ref`, else the merge-base; no
  baseline file, D40), the `inconsistent-update` drift finding,
  `reprise:ignore` pragma, and a version-keyed on-disk cache; retrieval/parallelism
  hardening (M3b, audited in D27).
- TypeScript/TSX, Go, and Kotlin language profiles (M3c).
- SARIF / CPD-XML / jscpd-JSON output formats and the §7.3 jscpd comparison, which
  showed 438 reprise-only findings on ripgrep and 149 on flask (M3d).
- Gate met: inline and mutual-recursion recall above bar; scripted end-to-end drift
  scenario passes; 500k-LOC warm check within the renegotiated ≤10 s budget (D27).

### Phase 4 — hardening, calibration, and publish preparation
- Calibration/quality wave (M4a): api-profile retuned and kept (`api_profile_sim`
  0.8 → 0.5, D29); stratified 50-finding precision sample at 70% overall; dispatch-arm
  internal-repeat mitigation (D30); the `benches/wild/` recall net (D31); lossless
  perf pass to 8.1 s warm at 500k LOC (D32).
- Documentation and publish preparation (M4b): this README/CHANGELOG, `docs/CONFIG.md`,
  CLI help polish and a documented 0/1/2 exit-code split, Cargo.toml publish metadata
  (license is an unconfirmed placeholder — D33), and CI release-smoke job.

[0.1.0-dev]: https://github.com/OWNER/reprise
