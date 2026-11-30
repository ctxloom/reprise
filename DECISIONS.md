# DECISIONS.md

Deviations from and resolutions of ambiguities in `docs/PLAN.md` (the Rev 9 spec), per its
audience note. Entries D1–D8 were seeded during pre-implementation evaluation (2026-07-01),
before any code exists; they resolve under-specifications an implementer hits early, not
architecture changes. Later entries are appended as implementation proceeds.

---

## D1 — Definition of "normalized token"

**Problem:** Every threshold in §9 (`min_unit_tokens`, `min_seq_tokens`,
`bag_min_subtree_tokens`), the divergence ratio (§5.6), and the sequence tier's guarantee
framing denominate in "normalized tokens," but the spec never defines the unit.

**Decision:** One normalized token = one element of the pre-order serialization of the
normalized tree, where each node emits `(kind, label?)` — `label` present for kept external
names, kept literals, and literal buckets. A unit's token count is the length of this
serialization. The same serialization is the sequence tier's input (see D4), so the two
tiers count in the same unit. The definition is part of the fingerprint scheme and is
versioned with it (§4 cache keys, §12 stale-baseline risk).

## D2 — Identifier abstraction split: positional for the exact hash, masked for retrieval

**Problem:** Positional renaming (`v0`, `v1`, …) cascades: one inserted early declaration
renumbers every later local, which perturbs most subtree hashes and guts bag-Jaccard
retrieval (§5.5.2) — the near-miss tier's front door. This is a known weakness of
NiCad-style consistent renaming under statement insertion.

**Decision:** Positional names are used **only** for the whole-unit exact structural hash
(§5.5.1), where consistent-rename convergence is the point and structure is identical by
definition. All retrieval layers (subtree bags, hole-context hashes, landmark pairs,
characteristic vectors) mask every local to a single `LOCAL` marker. AU verification (§5.6)
sees the positional trees, so rename-consistency divergences still surface as holes there.
Effect on candidate recall is measured under §7.4(b) alongside the rivalry.

## D3 — Inline-variant tautology filter

**Problem:** An inlined variant of caller A textually contains callee B's body, so
"A-inlined matches B" is guaranteed by construction and worthless. §5.6's rule ("a unit
never matches itself or its own inlined variant") does not cover A-inlined vs B.

**Decision:** Suppress any finding in which the matched region of an inlined variant lies
entirely within spans produced by inline expansion, unless matched material extends beyond
those spans. Inline-expansion spans are recorded per variant at P5 for this purpose (they
are also needed for the §5.4 inline-chain display).

## D4 — Token stream provenance and sequence-tier mechanics

**Problem:** §5.1/§5.6 leave the stream underspecified: source of tokens, separators,
source mapping, and the fact that string-maximal repeats arrive in large overlapping
families.

**Decision:** (a) The stream is the D1 serialization of **normalized** trees — the sequence
tier and tree tier see the same canonical form, so a sequence-tier "exact run" means
exactly what the tree tier means by it. (b) Units are joined with per-unit unique sentinel
tokens (never equal to any real token) so no repeat crosses a unit boundary artificially.
(c) A parallel span array maps token index → original byte span (D1 nodes carry spans, §4
hard requirement). (d) Repeat extraction uses LCP-interval enumeration with a
supermaximal/local-maximality filter plus interval dedup per file pair — budgeted as a real
Phase-2 work item, not the "read off" the spec implies.

## D5 — Phase-1 normalization scope

**Problem:** §8 Phase 1 says "normalization without desugaring beyond loops," which names
§5.2 step 3 but leaves steps 6–7 ambiguous.

**Decision:** Phase 1 implements §5.2 steps 1 (strip), 2 (loop decomposition, excluding
recursion lowering which §8 gates in Phase 2), 4 (identifier abstraction), 5 (literal
abstraction), and 7 (dead-syntax removal). Step 3 (desugar) and step 6 (order
canonicalization — it wants subtree fingerprints anyway) move to Phase 2. The Phase-1 gate
(Type-1/Type-2 recall) exercises only steps 1, 4, 5; step 2 lands in Phase 1 because the
pass ordering (lowering before abstraction) is load-bearing and retrofitting it later would
churn every fingerprint.

## D6 — Mutation-benchmark hygiene

**Problem:** (a) The generator applies the same rewrite classes the normalizer inverts, so
class recall validates that rules exist, not that they match real LLM drift. (b) A naive
literal-mutation class that swaps `0`→`5` tests the keep-list (§5.2.5), not literal
abstraction.

**Decision:** (a) §7.2 manual sampling remains the counterweight and is non-negotiable; in
addition, real LLM-duplicated pairs found during dogfooding are accumulated into
`benches/wild/` as a second, non-synthetic recall set. (b) The literal-mutation class
mutates only non-keep-list literals to non-keep-list values; keep-list boundary behavior
gets its own tiny test, not a benchmark class.

## D7 — check-mode diff mapping and cross-tier subsumption

**Problem:** §2/§6 never say how a git diff maps to units; §5.6's subsumption rules don't
order `internal-repeat` vs sequence-tier findings on the same span.

**Decision:** (a) `check --base` parses `git diff -U0 <base>` hunk line ranges; a unit is
"touched" iff its line span intersects any hunk. (b) Subsumption ordering: within one span,
`internal-repeat` (a structural finding with a template) beats a sequence-tier repeat; the
existing containment rules otherwise apply unchanged.

## D8 — Cache storage: flat files, not sled

**Problem:** §4 offers "sled, or flat rkyv/bincode files."

**Decision:** Flat bincode files under `.reprise/cache/`, one per source file, named by
`xxh3(content ‖ normalizer_version ‖ grammar_versions)`. sled is effectively unmaintained
and a KV store buys nothing here; the spec's version-keying requirement is the filename.

---

## Environment facts recorded at evaluation time (2026-07-01)

- crates.io: `tree-sitter` is at **0.26.x**; pin it and grammar crates at M0 (API churn
  across 0.20→0.26 is real). `cargo search reprise` shows no name collision, consistent
  with the spec's Rev 8 claim; re-verify at publish (Phase 4).
- Toolchain: rustc 1.94.1, `just` available; grammar crates need a C compiler (present in
  the dev container image).
- Pinned at M0: tree-sitter 0.26.10, tree-sitter-rust 0.24.2, tree-sitter-python 0.25.0.
  These version strings feed the D8 cache keys.

---

## D9 — Phase-1 implementation notes (2026-07-01)

- **Lowered forms mirror probed CST shapes exactly.** The loop core is synthesized to
  byte-match what tree-sitter produces for the manually written form (verified with
  `examples/probe.rs`, kept in-repo): Rust statements wrap in `expression_statement`;
  Python's manual `not (x)` puts the operand in the `argument` field after paren
  flattening. Any grammar upgrade can shift these shapes — the convergence tests
  (`tests/convergence.rs` while↔loop cases) are the regression guard, and the pinned
  grammar versions above are load-bearing.
- **Idempotence by label lifecycle**, not by re-checking: conversion emits transient
  `Raw`/`RawLit` labels; passes only consume transients, so a second application is
  identity. The one kind-based check: `while True` conditions are recognized as
  already-core by node kind (`true`), which also correctly treats hand-written
  `while True:` as the core form.
- **Anonymous-token policy**: operators are kept as their own node kind only under an
  explicit parent-kind allowlist (binary/unary/compound-assign/range for Rust;
  comparison/binary/boolean/unary/augmented for Python); all other anonymous tokens
  (punctuation, keywords) are implied by parent kinds and stripped. `not_operator` is
  deliberately outside the Python allowlist so synthesized and manual `not` converge.
- **Property tests are corpus-based for now** (seeds + inline snippets, normalize-twice
  equality), not generative proptest — revisit once the tree API stabilizes through M2;
  if generative testing still isn't warranted then, record why here.
- **Mutation-benchmark mutators live inside `tests/mutation_recall.rs`** rather than a
  reusable generator crate; extract when Phase-2 classes (loop-form swap, reorder,
  unroll, recursion rewrites) outgrow the file.

---

## D10 — Sequence-tier implementation notes (Phase 2, 2026-07-02)

Region findings carry tier **`exact-region`** (the spec's §6 list doesn't name the
sequence tier; ranked between `internal-repeat` and `near-normalized` in confidence).
Simplifications vs. §5.6, recorded per D4d: repeats come from adjacent-SA-pair scans
with left-maximality + per-pair containment dedup, not full LCP-interval supermaximal
enumeration (adequate at current scale; revisit if multi-way region groups are needed).
Same-unit repeats are skipped (folding owns internal duplication). **Nested units**
(an inner `fn` and its parent) serialize the same source text twice — regions between
overlapping same-file units are artifacts and are excluded (this removed 316 of 369
raw regions on ripgrep). Regions and internal-repeat findings follow the test-code
policy like any other group.

## D11 — Phase-2 desugaring subset

Implemented: loop decomposition (incl. Rev 5 recursion lowering with identity-pair
elision), loop-exit normalization, iteration-protocol rewrite (Python `range(len(x))`
form AND the while-index analogs in both languages), order canonicalization
(commutative chains sorted by (MaskedLocals, Exact) hash — masked-primary so local
index shifts don't reorder operands; dict/struct-field sorting), paren flattening,
dead-syntax (+ loop-tail `continue`). Deferred per the §12 rule-addition principle
(no benchmark class or calibration FN demanded them yet): `if let`→`match`,
comprehension→loop, `with`-multi→nested, f-string→format-call, fold epilogue
(divergent last iteration), the accumulator (near-tail) recursion rule. Each needs a
driving test case when added.

## D12 — Deckard characteristic vectors not built

Bag + landmark retrieval covers current scale; the vector/LSH layer (§5.5.5) would
add a third index with no demonstrated recall gap. Revisit if landmark candidate
volume (the §7.4b watch item) forces banding anyway.

> **Still not built; the premise narrowed.** The bag layer is since deleted (D48), so retrieval is
> landmark alone — a vector/LSH layer would be a *second* index, not a third. The decision is
> unchanged: no demonstrated recall gap.

## D13 — `max_divergence` = 0.18 (was spec-guessed 0.15)

Set empirically per §7.4(c): the honest whole-expression hole for `X` vs `X op Y`
substitution costs ~0.17 on realistic functions (score_rows case). Controls stay
comfortably rejected (unrelated pairs measure ≥0.27).

## D14 — Zero-cost holes in AU

Two hole classes count toward neither divergence nor the hole budget:
(a) **consistent Local↔Local leaf pairs** — alpha-renaming discovered post hoc, the
positional-cascade noise D2 predicted, not semantic divergence. "Consistent" is checked
(D88, IR path): a use-site rename hole is free only while the use-site locals the template
pairs, exact matches included, form a bijection; a swap of two locals' roles is counted.
Binding-site rename holes stay free. TypeScript and Kotlin keep the unchecked exemption; (b) **synthetic
machinery gaps** — one-sided gaps consisting solely of lowering-generated guard/bind
statements (`__has_next`/`__next`, ≤12 tokens), which are canonicalization artifacts
of comparing folded REPEATs and differently-lowered loops. Both remain visible in
templates as holes; they just don't penalize. Without (a), positional index drift
alone blew every hole budget; without (b), rolled↔unrolled convergence paid for the
machinery the normalizer itself introduced.

## D15 — Subsumption refinements

Weak-similarity groups do NOT subsume sequence regions (verbose-only findings must
not eat harder evidence). AU alignment refuses to pair machinery statements with real
code (forces the free gap). Binary-operator AU: differing operators hole the whole
expression (an operator-token hole is a partial construct, §5.6); matching operators
align flattened operand chains (order canonicalization can sort divergent operands
differently on each side).

## D16 — Rivalry verdict (§5.5/§7.4b): landmark pairs KEPT, hole-context hashes DELETED

> **Partially superseded by D48.** The hole-context verdict below stands. But this rivalry only asked
> which *challenger* to keep **beside** the bag-Jaccard layer — it never asked whether the **bag
> itself** earned its keep. It did not: measured later, its unique verified yield was **0** on every
> corpus, and it is now deleted. Retrieval is the landmark retriever **alone** — there is no candidate
> union. Do not read the "bag + landmark" configuration below as current.

Measured 2026-07-02 (full table in CALIBRATION.md): landmark-only retrieval achieves
100% Phase-2 benchmark recall; hole-context-only misses light-edit and unroll; on
three real repos hole-context hashes contributed **zero** verified pairs that other
layers didn't already propose, at ~44% of the landmark layer's index cost. Layer code
removed per the spec's "dropped, not kept alongside." The `hole_hash_min_cover`
threshold key remains in §9/config as dead-but-accepted for config compatibility.

## D17 — M3a aggregation notes (2026-07-02)

(a) **Cross-granularity region dedup:** inline-variant token streams legitimately
feed the sequence tier (spec §5.1), but the same duplication can then surface once
from plain-unit streams and again from variant streams. Regions are now deduped by
file-pair line-span containment across ALL regions (largest covering run wins), not
just within one unit pair. (b) **api-profile coverage** at spec defaults is near-zero
at function granularity (see CALIBRATION §7.4d); tune-or-drop decision deferred to
Phase 4 as the spec provides. (c) M3a implementation detail worth its own line: the
definition table and inline splicing operate on RAW (pre-pass) trees so that the
existing recursion lowering fires on SCC-expanded units — this is what makes the
mutual-recursion chain converge, and it is why the inliner runs before P3 rather
than at the spec's nominal P5 slot in the pipeline diagram (detection-equivalent,
order recorded here per the §8 no-silent-gate rule).

## D18 — M3a inline-tier refinements (recorded late; code referenced D18 already)

Two M3a decisions whose code comments cite D18; the entry itself was omitted at
the time and is recorded now, unchanged in substance. (a) **Base-equal
suppression:** an inline pair whose BASES are exact-equal is tautological — the
plain exact tier owns that pair, or the size floor deliberately excluded it, and
equal bases inlining equal callees match by construction (extends the D3 filter;
see `matchtree::tautological`, `group::build_inline_exact_groups`). (b)
**`max_callee_tokens` measures the raw body**, not the post-fold unit: folding
under-reports the mass a splice actually inserts (see `inline::Def`).

## D19 — Cache implementation (D8 concretized, 2026-07-02)

Per-file cache value = the whole `unit::FileUnits` (units incl. normalized
trees, internal repeats, raw trees for the inliner's definition table,
suppressed-unit count), serialized with **bincode 1.3** via serde derives on
`NormNode`/`Label`/`Bucket`/`Lang`/`Unit`. Key = xxh3-128 of (root-relative
path ‖ file content ‖ `FINGERPRINT_SCHEME` ‖ `CARGO_PKG_VERSION` ‖ grammar
version list ‖ extraction-relevant config: `literal_keep`, `fold_min_repeats`,
`min_seq_tokens`). Notes: (a) grammar versions are a **hardcoded constant list**
(`cache::GRAMMAR_VERSIONS`) adjacent to the Cargo.toml pins — Cargo exposes no
dependency versions at build time; the list must move with any grammar bump
(the D9 pins are load-bearing anyway). (b) The relative path is in the key
because `is_test` and repeat coordinates depend on it; a moved repo still hits
(paths re-anchored on load). (c) Writes are best-effort (read-only roots
degrade to cold scans) and write-then-rename (no torn reads). (d) The cache
dir writes its own `.reprise/.gitignore` containing `*` — scanned repos need
no .gitignore edit; reprise's own repo also ignores `.reprise/` explicitly.
(e) Config knob `[cache] enabled` (default true) exists for perf comparison
and forcing cold runs. Cold-vs-warm byte-identity is asserted by test.

## D20 — Baseline and check semantics (spec §2/§6 concretized, 2026-07-02)

(a) The baseline records **all four report sections** (main/test/api/weak,
tagged), satisfying §2's "all current findings"; `check` gates on `main` only —
the other sections never fail CI by construction, and inconsistent-update
tracking also reads `main` only (test-code drift never gates, per the §5.1
test policy). (b) **Member identity** between a baseline snapshot and current
state: same root-relative file AND (same non-anon name OR overlapping line
span) — names are stable across line drift, spans across renames; the
fingerprint key is the group identity (§6.1). For inconsistent-update mapping
(d) a span stands in for a vanished name only where something else vouches for
it: on the exact tiers the unit must carry the group fingerprint; near and
inline members have no per-member fingerprint, so a NAMED member whose name is
gone from its file is unmapped — only an anonymous member falls back to span
overlap. (Amended 2026-11-29, disloyal-fading: unguarded, a deleted near or
inline member mapped onto whatever unrelated unit shifted into its old lines,
was scored touched by its own deletion, and failed CI against the untouched
survivors — ctxloom's 85% near group. The cost is a rename-plus-edit of one
fuzzy copy: it leaves the group here, so no inconsistent-update; while the
current group survives, its divergence growth can still surface as `worsened`
(c), which maps members by (b) unchanged.) A fingerprint match additionally
requires ≥1 member match, guarding against key collisions between disjoint
groups. (c) **Worsened** = a member with no baseline counterpart (member
added), or divergence increased beyond `DIVERGENCE_EPS = 0.01`. (d)
**Inconsistent-update findings are computed from the baseline state + diff**,
not from current groups: a group whose members drifted past `max_divergence`
(and thus vanished from the current scan) still fires — that is the fault
window §6 exists for. Baseline members map to current units via (b). An
unmapped member — deleted, or rewritten past recognition into a different unit
— has LEFT the group and counts as neither touched nor untouched; the live
members alone decide consistency. (Amended 2026-10-13, explicit-muster: it
used to count as touched, so deleting one copy of a group — the remedy the check
recommends — fired a false inconsistent-update against the untouched survivors.
A span-overlap map onto a unit that is itself a sibling member is likewise
rejected, and a pure deletion touches a member only if it removes lines of that
member's BASE span — not via the new-side adjacency that `touches` uses.) A
deletion does not launder a real one-sided edit: delete one member and edit
another, and the edited survivor against its untouched siblings still fires. (e) When an
inconsistent-update finding already reports a group's drift, the same group is
not re-emitted as `worsened` unless a member was also added; untouched
baselined groups with divergence growth are emitted as non-failing `drifting`
notes with the trend. (f) Exit codes: 0 clean, 1 findings at/above `fail_on`
(CLI `--fail-on` overrides `[report] fail_on`; `none` disables). The §6
confidence order for the gate is inconsistent-update > exact-normalized >
internal-repeat > exact-region (D10) > near-normalized > inline-assisted;
api-profile and weak-similarity never fail.

## D21 — `reprise:ignore` pragma semantics (spec §2 concretized)

Suppression is a **substring check** for `reprise:ignore` on the unit's first
line or the line immediately above (spec wording), without verifying the match
sits inside a comment token — a string literal containing the marker on a
unit's first line would false-suppress; accepted as negligible against the
cost of per-language comment parsing at this stage. "Line immediately above"
is literal: Rust attributes / Python decorators between the pragma and the
`fn`/`def` line defeat it (the pragma must sit directly on/above the
definition line). A suppressed unit is removed from the entire pipeline —
all tiers, the sequence-tier stream, AND the inliner's definition table (the
pragma means "leave this unit alone"; callers lose inline-assisted convergence
through suppressed helpers, a deliberate simplification). Counts appear in
scan stats and the terminal header (§12).

## D22 — M3b performance work: retrieval hardening + parallelism (2026-07-02)

The Phase-2 watch item (landmark candidate volume) fired at 500k LOC: warm
scans took 130–150 s, ~90% in the near tier — 776k landmark candidates of
which ~566k passed the offset histogram and paid full AU. Changes, in
principle order:

- **Histogram hardening** (the §5.6 gate, semantics change): each shared hash
  now votes at most once per Δ-bin (multiplicity of a repeated small idiom no
  longer fakes a diagonal), and the acceptance threshold scales with unit
  size — `max(histogram_min_votes, min_inventory/8)` — because a pair that
  can survive `max_divergence` must share a material fraction of the smaller
  unit's subtree inventory; 5 absolute votes on a 250-token unit is 2%
  coverage, admitting pairs AU is guaranteed to reject. (Wang's original
  scores by aligned-cluster size for the same reason.)
- **Landmark candidate floor** raised from ≥2 to ≥4 shared pair hashes
  (`SHARED_LANDMARKS_MIN`) — true clones share constellations.
- **Windowed pair-event enumeration** for hashes with >8 owners (window 3,
  owner order = unit order): grouping is transitive via union-find, so
  adjacent-owner chains connect large clone families without O(owners²)
  events per hash. Non-adjacent members of a big family may lose their direct
  pairwise finding but stay in the same group.
- **Mechanical parallelism/allocation work** (no semantics change): sort-based
  pair counting (was BTreeMap per event), sorted-vec offset inventories merged
  linearly in the histogram (was HashMap probes), parallel rep building /
  landmark generation / corpus serialization (dense token ids by sorted-hash
  rank replace the sequential interner) / DefTable construction and call-graph
  edges / api-profile extraction, suffix-array prefix-doubling over
  materialized u128-packed keys with parallel sorts, borrowed (not cloned)
  callee bodies in `Def`, borrow-keyed inline resolution, file-pair-bucketed
  region dedup. `REPRISE_TIMING=1` prints per-stage timings; `phase_ms` is in
  scan stats.

**Recall evidence:** mutation benchmark unchanged (all classes 100%/0%
controls); ripgrep re-scan matches Phase-2/M3a exactly (5 exact / 53 near /
11 internal / 3 inline-assisted), flask matches exactly (2 / 9 / 26 regions);
ripgrep cold scan 1.9 s → 0.31 s. Numbers in CALIBRATION.md M3b.

## D23 — M3c language additions: grammar crates, versions, TS/TSX partitioning (2026-07-02)

Phase-3 milestone M3c adds **TypeScript (incl. TSX), Go, and Kotlin** profiles
(spec §3 priority order 3–5).

- **Grammar crates pinned** (added to `cache::GRAMMAR_VERSIONS` per D19, and the
  Cargo.toml pins): `tree-sitter-typescript 0.23.2` (exposes both
  `LANGUAGE_TYPESCRIPT` and `LANGUAGE_TSX`), `tree-sitter-go 0.25.0`,
  `tree-sitter-kotlin-ng 1.1.0`. All resolve against the pinned
  `tree-sitter 0.26`.
- **Kotlin crate choice — `tree-sitter-kotlin-ng` 1.1.0 (chosen) over
  `tree-sitter-kotlin` 0.3.8.** Spec §12 flags Kotlin grammar quality. The
  `-ng` fork (tree-sitter-grammars org) parsed every M3c fixture with **zero
  ERROR nodes** and exposes clean fields (`name`, `condition`, binary
  `left`/`operator`/`right`). It is actively maintained against current
  tree-sitter. Recorded per the working agreement to evaluate and justify.
- **`.ts` and `.tsx` are separate `Lang` variants sharing one
  `TypeScriptProfile`** but routed to distinct grammar objects
  (`LANGUAGE_TYPESCRIPT` / `LANGUAGE_TSX`) as the scope instructs ("route .tsx
  to the TSX language object"). Consequence: `.ts` and `.tsx` units land in
  **separate language partitions** and never cross-group. Same-language-only
  matching (§3) makes this sound; cross-dialect `.ts`↔`.tsx` grouping is a
  deferred nicety, not a correctness gap.
- **New trait hook `splice_kind`** (default `false`): kinds whose children are
  hoisted into the parent during conversion. Go returns it for
  `statement_list` (Go wraps every `block` body in a `statement_list`); Kotlin
  for `function_body` (the body block sits under a `function_body` wrapper).
  This makes Go/Kotlin blocks hold statements directly, matching the
  Rust/Python shape every downstream pass assumes. Rust/Python use the default.

## D24 — M3c per-language normalization quirks (2026-07-02)

Probed shapes (`examples/probe3.rs`, D9) drove these; the notable non-obvious ones:

- **Go loop core = infinite `for {}`** (no `while`/`loop` keyword). All three
  `for` forms lower to it: condition-only lowers like `while`; three-clause
  hoists init + appends step at the **block level** (a single-node rewrite
  can't emit init+loop, so `expand_for_clauses` runs on statement lists); range
  lowers with `__has_next`/`__next`. The range/for-in binding uses the
  language's **declaring** form (`:=` short_var_declaration) so
  `collect_declared` binds the loop var as a local — a plain `=` assignment
  left it External and broke rename/index convergence.
- **Kotlin quirks:** `break`/`continue`/`true` parse as bare `identifier`s
  (not keyword nodes), so `is_loop_core`/`is_continue_stmt` match identifier
  text (`Raw`/`External` "true"/"continue"); the loop core is
  `while (true)`. Function body is `function_body > block` with **no `body`
  field**, navigated by kind. **Navigation targets** (`x.field`) carry no
  positional field/kind that `always_external` can key on, so a pre-pass
  (`externalize_nav`) relabels them External before identifier abstraction. The
  for-in binding uses `property_declaration` (the declaring form) for the same
  collect-declared reason as Go.
- **TypeScript:** type-level nodes (`type_annotation`, `type_parameters`,
  `type_arguments`, `decorator`, `accessibility_modifier`) are stripped
  wholesale — behaviorally neutral for clone detection, like Rust lifetimes,
  and they otherwise inflate/drift the tree. `number` is the sole numeric kind
  (int and float alike) → `Bucket::Int`. Loop core is `while (true)`; the
  already-`true` guard (mirrored from Python) prevents re-lowering a manual
  core.

## D25 — M3c desugaring subset and deferrals (spec §5.2.3, §12 rule-addition rule)

Implemented per language: loop decomposition (while / do-while / for-of/for-in /
three-clause / Go-range), loop-exit normalization, tail-recursion lowering,
iteration-protocol rewrite (Go `for i:=0;i<len(xs);i++` → range — the canonical
Go pattern; TS `for(let i=0;i<xs.length;i++)` → for-of; Kotlin `for(i in
xs.indices)` and `for(i in 0 until xs.size)` → for-in), commutative-operand and
key sorting, paren/dead-syntax removal. **TS arrow → function-expression
desugaring is implemented** (parenthesized-param arrows; expression bodies wrap
as `{ return … }`), so `(x)=>x+1` converges with `function(x){return x+1}`.

Deferred (no driving benchmark/calibration case yet — the §12 principle):

- **TS for-of vs for-in are not distinguished.** The `of`/`in` operator is an
  anon token that convert() drops (for_in_statement is not a keep-anon parent),
  so both lower alike. A for-in (object keys) can converge with a for-of
  (values); accepted as a minor false-positive risk under the unsoundness
  tolerance.
- **TS arrow/function assigned to a const is not extracted as a unit** (only
  `function_declaration`/`method_definition` are units, mirroring
  Rust/Python's decl-only extraction). `export const f = (x)=>…` is invisible.
  The scope explicitly permits deferring this; recorded as a gap.
  **(Closed by D43: const-bound arrows/function-expressions are now extracted.)**
- **Kotlin `when` is left as its native `when_expression`** (spec instruction).
- **Kotlin multi-param tail recursion emits sequential single assignments**
  (Kotlin has no simultaneous multi-assign). Unsound for coupled updates but
  tolerated for detection; single-changed-param recursion (the common case,
  incl. identity-dropped partners) converges cleanly.
- **Kotlin is not an inliner definition source** (no `body`-field access path in
  `inline.rs`); Kotlin units still inline *callers* nowhere and are matched by
  every other tier. Near-tail (accumulator) recursion remains deferred from D11
  for all languages.

## D26 — Inliner: unreachable multi-statement splice → graceful skip (2026-07-02)

`inline::try_expr_inline` pre-checked `def.body.children.len()==1` to guarantee
an expression-position splice stays single-statement, then `unreachable!()`d
otherwise. But `splice_body` runs nested inlining (`walk`), so a one-statement
callee body (`return g(...)`) can expand to several statements; with no
expression block (Go/Python `make_expr_block == None`) this hit the
`unreachable!` and **panicked on the gin corpus**. A latent bug (Python could
trip it too) exposed by Go. Fix: the `None` arm now returns the call
un-inlined. No behavior change for cases that previously succeeded; only
formerly-panicking sites now skip. Rust/Python inline tests unchanged.

## D27 — Coordinator audit of the D22 perf trims: two reverted, gate renegotiated (2026-07-02)

The D22 recall evidence ("findings identical on ripgrep/flask") was too coarse — those
were the repos the tuning was validated against, and group-set comparison hides member
loss. A pair-level A/B on repos the tuning never saw (serde, click) showed the fast
configuration losing **43/381 reportable member-pairs on serde (11%), 7 members
vanishing entirely** — including textbook true positives (`visit_bytes`/`visit_byte_buf`
family, `deserialize_bool/map/seq`, `visit_str`×6). Bisection attributed the loss:

| Trim | serde pairs lost | 500k warm cost of reverting |
|---|---|---|
| histogram hardening (distinct votes + size-scaled threshold) | **0/43** | reverting → >100 s (this WAS the perf fix) |
| `SHARED_LANDMARKS_MIN` 2→4 | 15/43 | ~negligible |
| owner windowing (window 3, >8 owners) | 30/43 | ~2 s |

**Verdict:** keep the histogram hardening (zero recall cost, the entire AU-flood fix);
revert the landmark floor to 2 and disable owner windowing by default. Both are now
config keys (`[retrieval] shared_landmarks_min = 2`, `owner_pair_window = 0` meaning
unlimited — df_cap=50 already bounds the per-hash quadratic), so tuning constants can
no longer hide behind rebuilds. Verified after the change: serde 381/381 pairs (parity
with fully-thorough), all 98 tests green, mutation gates unchanged.

**Gate renegotiation (per spec §8's explicit mechanism and §4's "targets, not hard
gates"):** warm 500k-LOC check is now ~7.0 s against the §8 "<5 s" line. The lossy
configuration met 5 s by dropping 11% of true pairs on unseen repos; for a tool whose
flagship finding is the PR-time `inconsistent-update`, recall dominates 2 s of CI
latency. Phase-3 perf gate restated: **≤10 s warm at 500k LOC, with zero recall
regression vs. the thorough configuration** (both measured). Further speed must come
from mechanically-lossless work (banding, AU memoization), not retrieval trims.

## D28 — M3d output formats + §7.3 baseline comparison (spec §6.1/§7.3, 2026-07-02)

Standard-format emitters (`--format sarif|cpd|jscpd`) for scan AND check, plus
the deferred prior-art comparison. Pure serializers — no matching/grouping/
ranking touched; scan tier counts on ripgrep/flask are byte-for-byte the D22
figures (5 exact / 53 near / 11 internal / 3 inline). New module `src/formats/`
(`sarif.rs`, `cpd.rs`, `jscpd.rs`, shared `mod.rs`); config key
`report.sarif_fingerprint` ("structural" default | "line"); Stats gains the §6.1
duplication metrics (`total_lines`, `total_tokens`, `duplicated_lines[_pct]`,
`duplicated_tokens[_pct]`, `clones_per_kloc`).

**SARIF mapping (the three §6.1 decisions, implemented exactly):**
- (1) **Group = one result at N locations.** Primary `locations[0]` = highest-
  ranked member (scan: `members[0]`) or the diff-touched member (check: first
  member matching `CheckFinding.touched`); remaining members are
  `relatedLocations[]` with integer `id`s, referenced from `message.text` as
  `[member](id)` per GitHub's multi-location convention; the AU template is
  embedded in the message.
- (2) **`partialFingerprints` = structural.** Key `reprise/structuralFingerprint/v1`
  = `Group.fingerprint` (the D20 stable hash — exact/AU-template/region/internal
  as applicable). `report.sarif_fingerprint = "line"` **omits** our key entirely
  so GitHub falls back to `primaryLocationLineHash` (asserted by test).
- (3) **`level` not overloaded.** Tier → `properties.tier` (+ `divergence`,
  `value`, `tokenCount`, `section`, inline chain); `level` is only the CI-gate
  coarse map: api-profile/weak → `note`, tier at/above `fail_on` → `error`, else
  `warning`. Spec-valid skeleton: `$schema`, `version` "2.1.0",
  `runs[0].tool.driver{name:"reprise", version: CARGO_PKG_VERSION, rules[]}` one
  rule per tier with `shortDescription`; region via `physicalLocation` +
  relative `artifactLocation.uri` + `region.startLine/endLine`.

**Section policy (all three formats).** SARIF emits `main` (full), `test` + `api`
(note-level, `properties.section` marker), and `weak` **only under `--verbose`**
(picked: weak is verbose-only elsewhere too). CPD/jscpd emit `main` + `test`
(+`weak` verbose); they **exclude `api`** (structurally different — no shared
fragment to slice) and **exclude single-member `internal-repeat`** (CPD/jscpd
need ≥2 locations).

**Duplication ratios.** Line ratio = union of covered source lines over `main`
groups ÷ total scanned lines (∈[0,100], the GitClear copy/paste-line shape).
Token ratio = `Σ token_count·(members−1)` over `main` groups ÷ `total_tokens`
(D1 normalized tokens — removable-copy mass, more stable across formatting).
Both are §6.1 "context, not primary evidence." jscpd's own `statistics.total`
block is recomputed independently from the emitted `duplicates[]` for faithful
drop-in.

**jscpd pairwise expansion.** An N-member group → N−1 `duplicates[]` entries
(first member vs. each other), because jscpd models a clone as a
`firstFile`/`secondFile` pair. Fragment/`lines`/`tokens` come from the group's
first member / `token_count`.

**Tests** (`tests/formats.rs`, 6 tests): structural assertions, **not** golden
files (golden files churn on every ranking/token tweak and add no coverage the
structural checks miss). SARIF/jscpd parsed as JSON via serde_json (existing
dep); CPD well-formedness hand-checked (balanced tags/CDATA, attribute presence)
rather than adding a quick-xml dev-dep.

**§7.3 comparison harness** lives in `benches/compare/` (`run.sh` + `compare.py`)
so it re-runs later on any host: it checks `npx`/`java` availability, runs jscpd
(and PMD CPD iff a `pmd` binary is present), scans with reprise, and diffs by
file + line-range overlap. On THIS host node 22 + java 21 are present but no
`pmd` binary — so jscpd (npm `jscpd`, engine `cpd 5.0.11`) is the comparator;
PMD is wired but skipped with an honest note. Numbers in CALIBRATION §7.3.
Comparator note: the npm `jscpd` now ships a Rust engine reporting as `cpd`; it
emits standard jscpd JSON, so the mechanical diff holds. jscpd's `duplicates[]`
are filtered to the target language `format` (it also clones YAML/TOML/comments,
which reprise's per-language function-scoped model does not cover).

## D29 — api-profile §7.4(d) verdict: KEPT, retuned `api_profile_sim` 0.8 → 0.5 (M4a, 2026-07-02)

The mandated tune-or-drop measurement (spec §7.4d; deferred from M3a where the
tier was near-inert: 1 finding on ripgrep, 0 elsewhere). Threshold sweep over
sim ∈ {0.5, 0.6, 0.7, 0.8} × rare ∈ {2, 3} on ripgrep/flask/serde/click/gin
(full table in CALIBRATION.md Phase 4), then 20-finding hand-labels of the two
candidate settings, TP = plausibly the same task reimplemented; structurally-
true-but-useless labeled FP (the tier is suspicion-only and must earn reviewer
attention).

- **rare=2 settings fail.** Dropping the rare floor to 2 creates volume
  (s0.7/r2: 42 findings) but the findings are boilerplate-family bridges: pairs
  of tiny functions sharing 2 generic-ish calls, mostly BETWEEN near-tier
  groups the structural tiers already report (ripgrep `update` families, flask
  `record_once` one-liners). Hand-label: **3/20 TP (15%)**; at the sim=0.8
  cutoff within the same labels, 3/15 (20%).
- **s0.5/r3 passes, barely.** The rare≥3 signature floor carries precision;
  sim=0.5 restores volume (ripgrep 24 / serde 13 / gin 12 — ≥10 per large
  repo; flask 2 / click 2). Hand-label of 20 (seeded, cross-repo): **11/20 TP
  (55%)** — genuine catches include serde's cross-crate `end()` copy family,
  serde_derive ser.rs scaffolding, gin's Run*/LoadHTML* families (the repeated
  proxy-warning block is a textbook inconsistent-update hazard), click's
  stream-getter pair, ripgrep help generators. FP mode: hand-written
  serde-impl families where field lists are the content (jsont.rs), enum
  parse tables, tutorial view-pattern echoes.

**Verdict per the decision rule** (drop only if NO setting reaches ≥50%
useful-precision with ≥10 findings per large repo): the tier stays; defaults
become `api_profile_sim = 0.5`, `api_min_distinct_rare = 3`. Honest caveats
recorded: 55% at n=20 is a narrow pass; per-repo precision skews (serde/gin
high, ripgrep low — the jsont serialize family dominates its FPs); the spec's
"expect to tighten" prediction inverted — the rare floor, not sim, is the
precision knob at function granularity. Open issue: pairwise family inflation
(6 profile-similar functions → up to 15 findings); a family-grouping pass
would improve reviewer economics but changes report shape — deferred until
the tier proves it earns attention at all.

## D30 — internal-repeat: dispatch-arm tables fold but are not findings (M4a, 2026-07-02)

The §7.2 stratified sample measured internal-repeat at **2/5 TP (40%)** — below
the 50% tier bar, mandating a mitigation. All three FPs were the same shape:
match/case dispatch tables (enum→literal `fmt` arms, completion-string tables)
where the "repeated template" is the idiomatic language construct for a lookup
table and no reviewer action exists. The two TPs were statement-run repeats
(detect-feature/push sequences) — loop-able real duplication.

Mitigation: new profile hook `is_dispatch_arm` (Rust `match_arm`, Python
`case_clause`; other languages' switch bodies are not fold list kinds, so
their arms never fold and need no hook). `fold_repeats` still FOLDS dispatch
runs — the REPEAT canonicalization is load-bearing for cross-unit convergence
— but emits no report-level finding when every template node is a dispatch
arm. Effect: ripgrep internal-repeat 11 → 5, serde 6 → 4; every dropped
finding hand-verified as a match-arm table; all other tiers byte-identical.
Post-mitigation, both sampled survivors are TPs.

**Cache-key gap found while validating:** extraction outputs changed but every
cache-key component stayed put, so warm scans served pre-D30 findings. New
`cache::EXTRACTION_VERSION` constant in the D19 key, bumped on any change to
`FileUnits` content for identical input that doesn't already bump
`FINGERPRINT_SCHEME`. A baselined match-arm finding simply goes unmatched
after upgrade (no CI effect; check gates only on diff-touched main findings).

## D31 — M4a correctness batch + wild corpus (2026-07-02)

- **D21 pragma refinement:** `is_suppressed` now scans upward past contiguous
  single-line attributes/decorators/annotations (trimmed `#[`- or `@`-prefixed
  lines), so `// reprise:ignore` above `#[inline]` above `fn` suppresses.
  Multi-line attribute arguments (`@deco(\n…)`) remain unhandled — recorded
  limitation, same substring semantics otherwise.
- **Generated-code first-line signatures (spec §5.1):** (a) a first line ≥512
  chars marks the file generated (minified/bundled signature — no supported
  language keeps such a line in human source); (b) default `generated_markers`
  gains `"Code generated by"` (the Go generator banner prefix; many emitters
  omit "DO NOT EDIT"). Lockfiles need no signature: no lockfile extension maps
  to a scanned language, and yarn-style banners already contain covered
  markers.
- **`fail_on` validated at config load** (`Config::validate`): a typo in
  `[report] fail_on` now fails `Config::load` with the full valid-tier list
  instead of surfacing only when `check` runs in CI.
- **`--top 0` shows all groups** (terminal renderer; help text updated).
- **`benches/wild/` created (closes the D6 mandate):** 9 fixtures = verbatim
  source of hand-labeled TP findings from the M4a precision sample, covering
  all five reportable tiers across all five languages' repos (provenance
  table in benches/wild/README.md). `tests/wild.rs` asserts each converges at
  its labeled tier and that no fixture exists without a test row.

## D32 — M4a lossless perf pass: AU memoization + histogram early-exit (2026-07-02)

Profile (warm 500k scan, this host, back-to-back): 10.2 s total; near-verify
3.23 s of which histogram-only accounts for 0.51 s — anti-unification
dominated, and inspection showed `au_list` recomputing `merkle` +
`collect_hashes` (full subtree hashing) for **every DP cell** of the graded
Smith-Waterman similarity matrix.

Changes (both provably output-identical):
1. **Per-call AU memo** (`Ctx::node_info`): exact merkle + sorted MaskedAll
   subtree-hash multiset per input node, keyed by node address (input trees
   are borrowed/immovable for the call). Hole token counts and machinery
   checks read the same memo (multiset length IS the D1 token count).
2. **Histogram early exits:** return true the moment `best ≥ needed`; return
   false when `best + min(remaining_a, remaining_b) < needed` (each remaining
   shared hash adds ≤1 vote per bin under the D22 distinct-vote rule).

Result: warm 500k scan 10.2 → **8.1 s** (near-verify 3.23 → 1.14 s); warm
`check --base HEAD` **8.1 s** against the D27 ≤10 s gate. **Parity evidence
(the D27 method, `benches/compare/pair_ab.py`):** serde 1526/1526 and ripgrep
2155/2155 reportable member-pairs identical vs. the pre-change binary, zero
lost, zero demoted; 117/117 tests green.

**The original 5 s line is NOT reachable losslessly:** zeroing the entire
remaining near tier would still leave ~5.4 s (sequence 2.6 s — SA
construction is already early-terminating prefix-doubling with parallel
sorts; inline 1.0 s and extract 0.8 s — both already parallel). Banded S-W
was considered and skipped: verify is no longer the bottleneck and banding is
not provably lossless (alignments leaving the band change divergence).
Reaching 5 s needs algorithmic swaps (SA-IS; incremental def tables), out of
scope for a polish pass under the D27 constraint. Gate standing: ≤10 s with
zero recall regression — met with margin.

## D33 — M4b publish preparation: license placeholder, name-check, metadata, exit codes (2026-07-02)

Phase-4 milestone M4b is docs/polish/publish **preparation only** — no
`cargo publish`, no git tags, no push. Decisions made while making the crate
publish-ready:

- **License is UNCONFIRMED — COORDINATOR MUST ESCALATE.** The Cargo.toml carries
  `license = "MIT OR Apache-2.0"` as the **Rust-ecosystem default PLACEHOLDER
  only**. This is a significant decision the user must approve before any publish.
  No `LICENSE`/`LICENSE-MIT`/`LICENSE-APACHE` files were added (adding them would
  imply a confirmed choice). **Blocker for publish:** confirm the license with the
  user, then set it and add matching LICENSE files. A `# PLACEHOLDER` comment sits
  directly above the key in Cargo.toml.

- **crates.io name-check (re-verified per D-eval note and spec Rev 8).**
  `cargo search reprise` on 2026-07-02 returns **no crate named `reprise`** — the
  three results (`constitution`, `embassy-bmp280`, `kalman-fixed-agnostic`) are
  fuzzy matches, none is the name. The name is **still free**, consistent with the
  spec's Rev 8 claim and the M0 environment note. (Not reserved/held — first
  publish claims it.)

- **Publish metadata added:** `description`; `keywords = [clone-detection,
  duplicate-code, tree-sitter, code-quality, static-analysis]`; `categories =
  [development-tools, command-line-utilities]`; `readme = "README.md"`.
  `repository`/`homepage` are `https://github.com/OWNER/reprise` **placeholders**
  with a `TODO(publish)` comment — real URLs are a pre-publish step (no repo host
  is decided).

- **`exclude` decisions (verified with `cargo package --list` — local only, no
  publish).** Excluded: `benches/**` (planted-clone calibration corpus + wild net
  + perf/compare harnesses — not shippable crate content), `examples/**` (internal
  debug probes: `probe.rs`, `dbg_*.rs`, `debug_near.rs` — they use the crate for
  debugging, they are not user-facing usage examples), `reprise-baseline.json` and
  `.reprise/**` (dogfood/cache state, meaningless downstream; `.reprise/` is also
  auto-ignored by cargo). **`docs/PLAN.md` stays IN** — it is the authoritative
  spec and the README links it. Result: **package drops from 120 → 53 files**, no
  benches/examples/baseline/.reprise, `docs/PLAN.md` retained. Note: shipped
  `tests/` reference `benches/` fixtures only at **runtime** (via
  `CARGO_MANIFEST_DIR`), never `include_str!`, so the crate still **compiles**
  without benches/ (verification build is unaffected); downstream simply can't run
  reprise's own fixture tests, which is expected.

- **Exit-code split implemented (spec §8 / D20f: "implement the 2 distinction if
  trivial").** It was trivial and is now done: `main` maps any `anyhow` error to
  **exit 2** (usage/runtime error), reserving **exit 1** for genuine `check`
  findings at/above `fail_on`, with **0** clean. clap's own argument errors already
  exit 2, so the three codes never collide. Previously bad-`--format`/bad-git-ref
  errors shared exit 1 with real findings — now disambiguated. Verified:
  bad-format/missing-arg/bad-git-ref → 2; check-with-findings → 1; clean → 0. The
  `check --help` epilogue documents the three codes.

- **CLI help polish:** every `<PATH>` arg now has help text; flag help strings name
  their config-file equivalents (`--top` → `[report] top`, `--fail-on` → `[report]
  fail_on`, etc.); `--version` verified (`reprise 0.1.0`, from `CARGO_PKG_VERSION`).

- **Dogfood baseline written:** `reprise baseline .` at repo root produced
  `reprise-baseline.json` (305 findings: 233 main / 60 test / 6 api / 6 weak),
  capturing the repo's known duplication — chiefly the five deliberate parallel
  `src/lang/*.rs` profiles. **`check . --base HEAD` does NOT work yet:** the repo
  has a `.git` but **no commits** (`git rev-parse HEAD` → "Needed a single
  revision"), so there is no `HEAD` to diff against. Per the milestone's
  do-not-commit rule, this is left as-is and documented in the README development
  section; `check` will work once the repo has its first commit.

## D34 — License confirmed: BSD-3-Clause; static-link install targets (2026-07-02)

User-approved license: **BSD-3-Clause** (supersedes the D33 placeholder). `LICENSE`
file added (copyright holder inferred from the user's address as "Ben Abbitt" —
correct the name in LICENSE if wrong); `Cargo.toml` license key set; README updated.

`just install` (cargo install --path) and `just install-static`/`build-static` added.
Static linking uses `-C target-feature=+crt-static` on `x86_64-unknown-linux-gnu`,
producing a static-pie binary verified to run the self-scan — chosen over the musl
target because the tree-sitter grammar crates compile C and this host has no musl C
toolchain; the musl route (`rustup target add x86_64-unknown-linux-musl` + musl-tools)
is documented in the justfile comment as the alternative where available. Note the
standard glibc/crt-static caveat (NSS/dlopen unavailable) — irrelevant to this CLI.
(**Superseded by D42**: the static-link path is now musl-static via cargo-zigbuild;
the glibc build didn't run on older images. The license decision here still stands.)

## D35 — Repository host: github.com/ctxloom/reprise (2026-07-02)

User decision. Cargo.toml repository/homepage set; README clone URL set. Initial
push as a private repository (visibility is the owner's call to flip). Session/tool
state (.claude/, .ctxloom/, .mcp.json, .codex/) added to .gitignore before the first
commit so no local agent state ships.

## D36 — Report-quality feedback round (2026-07-02)

User feedback from a real scan (ctxloom/main): (a) cross-tier membership-subset
groups (an inline-assisted superset alongside its plain-tier subset) now dedupe —
survivor keeps the larger membership at its own tier, annotated when the dropped
subset carried a stronger tier (`group::dedupe_subset_groups`, unit-tested with the
reported shape); (b) the summary line reports `exact-region: N substantial of M`
using `report.micro_region_tokens` (default 60) so the headline reflects what the
ranking values instead of the micro-region long tail.

## D37 — Check-mode noise fixes from field feedback (2026-07-02)

Real-usage feedback (lefthook pre-commit wiring): (a) `check` now applies the
`report.micro_region_tokens` floor to exact-region emission — micro-regions (4-line
map-copy idioms shared across unrelated functions) stay in `scan` output but are
noise in exactly the mode an agent reads at commit time; this also covers the
reported prod-unit↔4-line-test-fake pairing, which entered as a micro region (a
4-line fake cannot clear the 40-token unit floor). (b) Units whose body is a single
top-level statement (pure delegation wrappers) get no inline variant: expanding one
folds a freshly-extracted helper back in, making reprise flag its own recommended
fix pattern. Real reimplemented-helper callers have surrounding code by definition.
(c) `check` without a baseline file prints an adoption hint (run + commit
`reprise baseline .`) since every finding otherwise reports as new.

**D37 addendum:** the thin-delegation rule relabeled wild fixture
`w8_ripgrep_convert` (M4a sample TP → by-design non-finding): `convert::usize`/`u64`
are single-statement wrappers around the already-extracted `str` helper — the same
shape as the field-reported fix-pattern noise. The fixture stays in the corpus as a
NEGATIVE (must-stay-silent) case, pinning the suppression. This is one hand-labeled
TP consciously traded for the remedy-pattern suppression; net field precision wins.

## D38 — Two-scan is check's default; baseline demoted to optional, transient-by-default curation (2026-07-02)

User decision ("I'm not a fan of storing derivative artifacts in VCS"; "yes, two
scan"; "though that file may live as a transient"). `check` without a baseline file
now synthesizes base state by scanning the base ref in a temp git worktree (reusing
the content-keyed cache via `cache.shared_root`, so unchanged files are warm hits)
and caches the synthesized state transiently under `.reprise/base-state/<sha>-<cfg>`.
Adoption therefore needs no artifact: pre-existing duplication is exempt, and
inconsistent-update/worsened findings fire from base state. The baseline file remains
as an opt-in curation layer — it uniquely provides a FIXED drift reference (cumulative
drift across PRs, vs two-scan's per-PR moving reference) and a reviewable/editable
acceptance set — and its default path moved to the untracked `.reprise/baseline.json`
(spec §9 said repo root; deviation recorded here). The repo's own committed
reprise-baseline.json was removed; reprise dogfoods two-scan mode in CI.

**D38 addendum / D39 — IU drift tracking is unit-granularity (+ span-precise regions).**
First CI run of two-scan mode failed on our own commit: 8 inconsistent-update
findings, all pairing the 450-line `scan()` with small functions — exact-region
entries whose members were mapped to their ENCLOSING UNIT spans, so any edit
anywhere in a large function "touched" every idiom-run it contains. Fix: IU tracks
unit-granularity tiers (exact/near/inline-assisted) with unit mapping; exact-region
entries fire only when the diff intersects the run's own span (span-precise);
internal-repeat never qualifies. Regression test: tail edit beside a shared run is
silent, in-run edit fires. Region IU reports but does NOT gate (informational):
the Juergens evidence is function-level clones, and a legitimate one-sided change
to a shared run has no acceptance path in artifact-free mode — unit-tier IU
remains the hard gate.

## D40 — The baseline is a git ref; the baseline file is gone (2026-07-02)

User decision: "baseline will never exist as a persistent, tracked file. they can
specify a git hash for a persistent baseline and rescan." The `reprise baseline`
subcommand and `[baseline] file` are removed. A persistent acceptance point is a
pinned ref — `[baseline] ref = "<sha|tag>"` (the default for `check` when `--base`
is omitted) — and base state is always (re)scanned from the ref via the D38
worktree path, with the transient `.reprise/base-state/` SHA-keyed cache. The
`Baseline` type survives solely as that cache's serialization; a scheme mismatch
is treated as a cache miss (rescan), no longer a user-facing re-baseline error.
What the file bought (D38) maps onto refs: fixed drift reference = pinned ref;
"moving the acceptance point" = an ordinary reviewable one-line pin bump. The one
capability with no ref equivalent — surgically un-accepting a single group while
keeping the rest — falls to `reprise:ignore` pragmas or an actual cleanup.

## D41 — Field-feedback round two (2026-07-02)

(a) **`reprise:accept-drift` pragma** — the missing per-finding IU exemption
("the big one" in the report). A file-based `reprise exempt` store would
reintroduce the derived artifact D40 killed; a source pragma is reviewable,
co-located, and survives refactors. Semantics: the unit stays covered by every
tier; IU findings whose TOUCHED members all carry the pragma report as info.
(Widened by D71, 2026-09-09: the same rule now also demotes `new` and
`worsened`.)
(b) **`git archive` fallback** for base-state extraction: `git worktree add`
failed in the field on a multi-worktree clone (".git/index: Not a directory",
unreproducible); archive reads only objects — no per-checkout admin state.
Caveat recorded: archive honors export-ignore, so the fallback path can omit
attribute-excluded files. (c) **Verbose source dumps**: `scan --verbose` and
`check --verbose` print each member's actual source (line-numbered, capped)
under its reference. (d) Report items 3 (check substantiality floor,
prod-vs-test-fake pairing) were already fixed in D37/D39 — the field binary
predated them; item 4a (`reprise baseline` arg errors) is moot post-D40.
(e) Follow-up recorded, not built: rare-token (IDF) substantiality floor so
ubiquitous-idiom runs (getFS/result/warnings-class) don't reach reports even
at length — needs calibration against the M4a sample method.

## D42 — Linux ships musl-static (supersedes D34's glibc static-pie); mimalloc on musl (2026-07-02)

> **The allocator half of this decision is SUPERSEDED by D49** (jemalloc on every target but
> Windows). The *finding* below stands unchanged — musl's default allocator is ~16x slower under the
> parallel scan — but the **musl-only gate** was wrong, and D49 explains why. The musl-static
> shipping decision (the other half of D42) still stands.

Supersedes the static-link half of D34. The shippable Linux binary is now
**musl-static via cargo-zigbuild**, not glibc `+crt-static`. Trigger: a glibc
binary built on a newer-glibc host (this dev host, trixie) links the host's
glibc symbol versions and **fails to run on an older image** (Debian bookworm) —
caught in the real agent-image build, whose gate now drops an incompatible
companion with a loud warning rather than failing the whole image. A fully
static musl binary has no libc dependency at all (verified: `ldd` → "not a
dynamic executable", no GLIBC symbols, plain SYSV ELF), so it runs on any Linux
regardless of glibc — kernel floor only.

D34's reason for avoiding musl ("this host has no musl C toolchain" for the
tree-sitter grammar C) no longer holds: **zig (via cargo-zigbuild) supplies the
musl C toolchain**, so `cargo zigbuild --target x86_64-unknown-linux-musl`
compiles the grammars and links static with no musl-tools install. `build-static`
/`install-static` and the release targets (`.goreleaser.yaml`,
release-completer, release-dryrun) switched from `*-linux-gnu` to `*-linux-musl`;
os/arch labels are unchanged (libc isn't in the name), so archive/cask names and
the tap URLs stay `reprise_<ver>_linux_<arch>`. macOS is not glibc — left as-is.

**Allocator, the catch:** musl's default allocator is pathological under
reprise's rayon-parallel, allocation-heavy scan — **~16x slower than glibc**
(77–80 s vs 4.7 s warm on the 500k perf corpus), which blows the ≤10 s gate
(D27/D32) by 8x. Fix: **mimalloc as `#[global_allocator]`, gated to
`cfg(target_env = "musl")`** (mirrors ripgrep's musl-jemalloc precedent). glibc
and macOS keep the system allocator (no dep, no change — mimalloc is absent from
their dep graph). Result: musl+mimalloc **3.4 s** warm — under the gate and
faster than the glibc build itself (a 23x swing from the one allocator line).

## D43 — TS `const f = () => …` extracted as a unit; Go/TS/Kotlin recall calibration (2026-07-03)

Closes the D25 gap "TS arrow/function assigned to a const is not extracted — is
invisible." A new `LanguageProfile::binding_unit` hook (default None) lets a
language extract a named callable bound in a declaration; TS implements it for a
`variable_declarator` whose value is an `arrow_function`/`function_expression`,
returning (name, callable). `collect_units` extracts it via the shared
`push_unit`. Decl-only by construction: inline callbacks (`xs.map(x => …)`) are
not variable_declarators, so they are never extracted (matches Rust/Python
decl-only extraction; verified by test). Extraction output changed for every TS
file, so **`cache::EXTRACTION_VERSION` bumped 2→3** (the D30 stale-cache lesson).

Scope caveat (v1): the unit root for a const-arrow is `arrow_function`, so it
converges with other const-arrows/function-expressions but NOT yet with a
top-level `function f(){…}` declaration (different root kind). Arrow↔declaration
cross-matching is a follow-up. Verified end-to-end: two duplicated const-arrow
functions now form an exact-normalized group (were invisible before).

**Calibration (audit follow-up).** The audit found Go/TS/Kotlin had NO recall
gate — Phase-2/3 mutation variants existed only for rust+python. Added seed1
`t3-loop-swap` and `t3-subtree-sub` variants for all three; both classes now
gate at 5/5 across five languages. Surfaced a real capability gap while doing it:
the `while (i < n) { x = a[i]; i++ }` manual-index loop form canonicalizes for
Rust but NOT for TS/Go/Kotlin (their `rewrite_iteration` handles the three-clause
`for`/`for i in indices` index forms, not while-with-manual-index). The
loop-swap variants use each language's handled index form; the while-index gap is
recorded here as a follow-up, not yet built. Wild-corpus pairs for TS/Kotlin
remain unbuilt — real-repo provenance labeling (the M4a method) is a separate
exercise and was deliberately not fabricated.

## D44 — Substrate stays source-via-tree-sitter + purpose-built IR; execution bytecode rejected (2026-07-03)

Design discussion, not a code change: whether to shrink the five parallel
`src/lang/*.rs` profiles by moving the normalization substrate off tree-sitter
**source** onto an existing lowered/desugared form — JVM bytecode (Java/Kotlin),
CPython bytecode (Python), CIL (C#) — read either directly or as textual
disassembly (`javap -c`, `python -m dis`) parsed by a tree-sitter grammar.
Recorded per the §8 no-silent-architecture rule and the D16 habit (weigh a rival
substrate on the merits, put the verdict on the record).

**Motivation acknowledged — the instinct is right about the smell.** The
normalization phase (§5.2: loop lowering, tail-recursion→loop, iteration-protocol
rewrite, positional identifier abstraction, literal bucketing) is a hand-grown IR,
and its per-language rewrites are exactly where the standing self-scan duplication
lives (the `lower_recursion`/`reassign_stmts` families, D43). Those rewrites
reimplement, per language, desugarings a compiler already performs: `lower_loops`
synthesizing `__has_next`/`__next` is literally CPython's `FOR_ITER`; positional
locals are literally bytecode slot numbers. "Stop hand-rolling an assembler and
borrow a real one" correctly names what reprise is accreting.

**Verdict: substrate stays.** Four properties reprise is *defined by* are each
broken by an execution-bytecode substrate:

| Property | Broken how |
|---|---|
| **Buildless / works on broken code** | Bytecode needs a successful compile of the whole project with resolved deps. The flagship `check` runs at PR time on frequently-non-compiling LLM-agent code and on arbitrary file subsets; tree-sitter parses one broken file in isolation. Product-defining — disqualifying on its own. |
| **Tree-structured evidence** | A method's bytecode is a flat instruction stream; control flow is jump labels, not nested subtrees. Subtree hashing, the offset-histogram diagonal (§5.6), and anti-unification templates all need structural nesting. Lowering collapses matching toward jscpd's linear-window regime — the thing reprise beats (§7.3) — and degrades the flagship source-shaped template into "a run of ops with holes." |
| **Toolchain-deterministic baseline** | Same source, different compiler/version/opt-level → different bytecode. CPython bytecode churns every minor release (3.11's specializing adaptive interpreter reworked it wholesale). A drift baseline (D40) that shifts when CI bumps the toolchain is dead. |
| **Uniform matrix coverage** | Only Python (CPython) and Kotlin (JVM) of the five current languages have a clean stable pseudo-assembly; Java is the only one of four planned. Rust→MIR(internal)/LLVM-IR(opt-soup), Go→SSA(internal), TS→V8(internal), C/C++→none structured. Forces a hybrid pipeline whose halves aren't comparable — more architecture, not less. |

**The "disassemble, then tree-sit it" variant does not rescue it.** Parsing
`javap`/`dis` text with a tree-sitter grammar recovers the *uniform frontend* —
but uniformity was never the problem (`NormNode` and the whole back half are
already language-agnostic; that is the existing win). The four properties above
are untouched by *how* the bytecode is parsed, and the CST of a disassembly is a
flat instruction listing — nesting is still jump labels, so the tree tier still
collapses. Recovering structured control flow means heuristic decompilation,
which rebuilds the source AST you started from, minus fidelity.

**Honest counterweight (why the idea keeps looking attractive).** For VM-family
languages the multiplier is real: Java/Kotlin/Scala/Groovy all disassemble to
JVM, so one grammar + one profile would cover the ecosystem; C#/F#/VB → one CIL.
That is genuine N→1 consolidation — but only purchasable at the cost of the four
properties, and same-language-only matching (§3) means cross-family unification
isn't even a goal reprise would spend them on.

**Direction if the profiles are reduced (a separate decision, not taken here):**
author the IR, don't borrow it. A purpose-built neutral normalization IR —
desugared, inspectable, textual for golden tests, tree-shaped exactly as clone
detection needs — *emitted from tree-sitter source* keeps every ergonomic (one
lowering target, controlled desugaring, one home for the rewrites) with none of
the four poisons, because it stays buildless, deterministic, and source-mapped.
§5.2 already half-specifies that instruction set. The smaller near-term step —
lifting the `lower_recursion`/`reassign_stmts` family out of the profiles into
shared generic functions parameterized by a per-language shape — is a
cross-profile consolidation and gets its own sign-off before it lands (it changes
topology across five deliberately-independent units).

**Escape hatch preserved.** Bytecode's one genuine fit in reprise is an *opt-in,
requires-build, deep-Type-4 tier* for JVM/CLR languages — semantic-clone
detection that sees through source-level obfuscation, added alongside the
source-first core, never replacing it. Bytecode-based clone/plagiarism detection
is an established technique for exactly that setting (compiled, whole-repo, fixed
toolchain); it is a different tool's default, not reprise's.

## D45 — Similarity IR: design promoted, P1 underway (2026-07-03)

D44 rejected borrowing an execution IL and pointed at a purpose-built IR "designed,
not merely chosen." That design is now written up as the authoritative
**`docs/SIMILARITY-IR.md`** (the D-IR-1…10 register lives there), and P1 implementation
is beginning on branch `similarity-ir`. What is decided vs. what P1 measures:

- **Scope.** Greenfield the *front half* — an IR node-set + per-language frontends
  lowering tree-sitter CST **directly to a canonical form**. The matching back half
  (`fingerprint`/`seq`/`tree`/`au`/`inline`) is preserved unchanged — it is not where
  the duplication lives. tree-sitter stays the sole frontend (buildless, D44).
- **The win.** The front-half algorithms currently copied across the five
  `src/lang/*.rs` profiles (loop lowering, recursion/tail, iteration rewrite, order
  canonicalization) move onto the IR, written once; the standing self-scan findings
  (`lower_recursion`/`reassign_stmts`) die by construction.
- **Resolved.** Node-set is a per-language shared *skeleton*, **not** a universal
  cross-language vocabulary — the trap that archived source{d} Babelfish and GitHub
  `semantic`; §3 same-language-only makes reprise immune (the shared vocabulary exists
  for algorithm reuse, never cross-language matching). `Branch` unified
  (if-chains/match/switch/ternary + value-producing branched-assignment; a dispatch
  table becomes a *recognized shape* of `Branch`, retiring the per-language
  `is_dispatch_arm` hook — D30 goes language-agnostic). Decomposition normalization via
  **ANF named intermediates** (not collapse-to-nested — the `(data,err)` multi-return
  case flipped it). The artifact is **lossless** (normalization *relocates* discriminators
  into per-transform witnesses, does not destroy them); transforms are reversible **for
  display only** (no compile-from-IR). The transform log is an append-only event stream
  held **in memory, never persisted** (excluded from the D19 cache) — the CQRS/ES *model*,
  not its infrastructure.
- **Measured in P1, not asserted (the D-IR register).** Container choice
  (same-`NormNode`-container vs typed enum), ANF naming granularity, e-graph threshold,
  fallthrough/arm-sort, and every ⚠ node-set boundary — all gated by `bench-mutations`
  + the §7.2 precision sample + `pair_ab` parity vs the current binary. The transform
  log doubles as the per-transform recall/precision **attribution harness**.
- **Rollout.** P1 = IR + Rust/Python frontends behind a flag, parity-gated; P2 =
  TS/Go/Kotlin; P3 = retire the `LanguageProfile` normalization hooks (bumps
  `FINGERPRINT_SCHEME`/`EXTRACTION_VERSION`, D19/D30).

## D46 — LSP & MCP server surfaces promoted in-scope; the "CLI + CI only" non-goal reversed (2026-07-03)

The spec (docs/PLAN.md §non-goals) said "a daemon/server/IDE plugin — CLI + CI only"
and "do not build a daemon." That is **reversed here**: two server surfaces move in-scope,
designed in the authoritative **`docs/SERVERS.md`** (the D-SRV-1…7 register lives there).
The reversal is deliberate, not accretion — the agent thesis pulls **MCP** in (reprise's
founding use case is agents reimplementing helpers; MCP lets the agent consult reprise
mid-write), and multi-editor reach + the live drift guardrail pull **LSP** in.

- **One substrate, two projections.** Neither server is a source of truth: both project the
  existing serde report model (`ScanReport`/`CheckReport`). The SARIF emitter already does
  the exact LSP projection (one finding → N `relatedLocations`, structural-hash
  `partialFingerprints`), so the model work is largely done. `scan()`/`check::run()` are
  already printing-free, exit-free lib calls — v1 needs near-zero core change.
- **Resolved (D-SRV register in docs/SERVERS.md).** Separate workspace crates
  (`reprise-mcp`/`reprise-lsp`/thin `reprise-server-core`); the core lib + static CLI stay
  **sync and tokio-free** (server deps `rmcp`/`tower-lsp` never enter the CLI binary). v1 is
  **stateless-per-request** — hold the warm D19 cache, re-run scan/check debounced (warm
  real-repo scans are sub-second, so a full re-scan is viable). LSP analyses on `didSave`.
  `find_similar` (MCP, on-thesis) is **append-and-rescan** over existing primitives
  (`units_from_source` + `au::anti_unify`), not new matching machinery. Build order: MCP and
  LSP **in parallel** after a shared-core M1.
- **Deferred, latency-gated (§6).** A held in-memory index + incremental single-file
  re-match — the only part that collides hard with the old non-goal — is built **only if a
  real repo trips a written latency trigger**. It also unlocks dirty-buffer
  live-as-you-type and the affordable live `inconsistent-update` guardrail (the standout LSP
  feature). Per the D-IR-4 driving-case discipline: no daemon-with-index until measurement
  demands it.
- **Relationship to D45 (the IR effort, same branch).** Orthogonal by construction. The
  servers depend on the **stable lib API** (`scan`/`check::run`/the report model) and the
  **preserved back half** (`au`/`group`/`fingerprint`) — both of which D45 §3 keeps
  unchanged. The IR rewrites the *front half* (`LanguageProfile` lowering) *behind* those
  API signatures, so server code is insulated. The one avoidable collision — factoring
  `scan()`'s extract half into a corpus-units accessor (M1) — is **deferred/coordinated with
  the IR work**; v1 `find_similar` uses `units_from_source` as-is instead. Server warm caches
  key on `FINGERPRINT_SCHEME`/`EXTRACTION_VERSION`, so the IR's scheme bump invalidates them
  automatically (D19) — no special transition handling. **Numbering note:** if the IR agent's
  next entry also claims D46, reconcile at commit (agents don't cut releases/commits here).

## D47 — Substantiality via landmark-density + IDF, not token size (novel direction; 2026-07-05)

The precision floors (`min_unit_tokens` 40, `min_seq_tokens` 30, `histogram_min_votes` 5,
`fold_min_repeats`) all gate on a **raw count** as a proxy for "enough distinctive structure to trust a
match." Two faults the D45 IR work made unavoidable: **(1) representation-dependent** — IR trees are ~18%
more compact, so every floor grew a per-normalizer twin (`min_unit_tokens_ir=33`, `histogram_min_votes_ir=4`,
each = original × 0.815); the knobs multiply with every representation (a third frontend / grammar bump
re-opens the calibration). **(2) crude** — raw count can't separate a substantive 25-token unit (w7's
chunked-I/O loop) from a trivial 25-token idiom (plumbing), forcing the Decision-4 (w7 / `min_seq_tokens`)
recall-vs-precision either-or that has no answer in the size domain.

**Decision (direction; not yet implemented).** Replace the size floors with a representation-invariant
substantiality score `f(distinct_landmark_count, idf_content)`, computed from quantities reprise **already
builds for retrieval** — the Shazam landmark constellation (§5.5.4; peaks = rare low-DF subtrees at
structural offsets, `matchtree.rs:143-176`) is a rarity-weighted structural-richness signal with
boilerplate excluded by construction. Because a unit's rare-peak count does not scale with raw token count,
`K` calibrates **once** for all normalizers (retiring the `_ir` twins), and it separates substantive-small
from trivial-small directly (recovers w7 while rejecting its ~134 plumbing look-alikes — the recall *and*
precision size floors make mutually exclusive). Subsumes the `elder-wow` IDF-substantiality item; the
landmark layer already shares the §5.7 IDF machinery (`api.rs:102`).

**Non-optional companion — the gate justifies itself.** Ships with diagnostics that report its **marginal
usefulness every scan**: units it decides differently than the token floor (recoveries / rejections vs the
size gate), the TP/FP split of that marginal set, and the score's TP-vs-FP separation — modeled on the
§7.4b retrieval-rivalry measurement (drop-the-loser), so a future representation change that quietly makes
it useless surfaces in the readout instead of hiding.

Full design + plan + caveats (corpus-relative rarity; match-time locus): **docs/substantiality-metric.md**.
Post-flip effort (the D45 default-normalizer flip lands first). Numbering: reconcile D46/D47 at commit.

**MEASURED NO-GO (2026-07-05, `fond-mute` measure-before-implement).** The score was prototyped against the
exact landmark/IDF machinery over realistic corpora on a 9-pass/9-fail labeled set. It **fails**:
**landmark_count is a size proxy** (r=0.994 with token_count → same AUC 0.654 as the baseline, same ~0.79
IR/historical shift → NOT representation-invariant), **structural IDF saturates** (nearly every ≥6-token
subtree is unique → idf≈max), and **the premise is empirically false** — plumbing runs have *as many* rare
peaks as (and IDF ≥) genuine small clones (`is_self_call` has `max_df=139` — it *contains* the corpus's
single commonest subtree). Root cause: substantive-vs-trivial-small is a **semantic/authorial** judgment,
not a structural-rarity property the landmark/IDF layer can observe. **DECISION: keep the per-normalizer
token floors (`min_unit_tokens_ir`, `histogram_min_votes_ir`) as-is; do NOT swap. w7 stays a Decision-4
hold-out; `elder-wow` is NOT subsumed.** A different axis (shared-fragment corpus-recurrence df, or callee
semantics) would be a new design. Full data: docs/substantiality-metric.md §0.

---

## D48 — The bag-Jaccard candidate layer is DELETED; retrieval is landmark alone (2026-07-11)

Near-tier retrieval was a **union of two candidate layers**: bag-Jaccard over the floor-6 subtree
hash set (`bag_set`, spec §5.5.2, thresholded by `candidate_sim`) and the landmark constellation
retriever (§5.5.4, the D16 rivalry winner). The union is gone. **The landmark retriever is the sole
source of near-tier candidates.**

**Measured, on every corpus (self/fs/net):**
- `candidates_total == candidates_landmark` **exactly** — the bag layer's candidate set was a strict
  *subset* of landmark's. It never proposed a pair landmark did not.
- `verified_only_bag = 0` — zero unique verified yield, everywhere.
- Disabling it left **every tier's group set byte-identical**. Output does not change.

The failure mode it nominally existed for — a clone family so large that its subtrees stop being rare,
starving landmark's rarity gate — **does not occur**. What the layer actually was: an unswitchable,
always-on, corpus-wide par-sort join over `bag_set` that contributed nothing, for the life of the
project.

**What survives.** `bag_set` itself — it is still a `UnitDigest` field and, by default, the
**document-frequency substrate** the landmark rarity gate is computed over (see
`retrieval.landmark_df_over_offsets`). **Only the JOIN dies.** So `bag_min_subtree_tokens` is still
live and still behavior-determining — it decides which subtrees are rarity-tested at all — it is just
no longer a *retrieval* threshold. `candidate_sim` is now read by nothing in the core; it survives
only because `reprise-mcp` reuses the value as an unrelated size-compatibility ratio (that coupling is
accidental and should get its own key).

**Consequences.**
- The §0.3 coverage gate is now **unconditional**. It was previously softened by the union: a pair the
  bag also proposed re-entered the candidate set independently and so survived a coverage drop, and
  that exemption was documented as the source of the gate's recall-safety. It was not — with every
  pair coverage-exposed, group sets are byte-identical.
- Stats `candidates_bag` and `verified_only_landmark` are **removed**: with one retriever,
  `candidates_total == candidates_landmark` and `verified_only_landmark == verified_pairs`, both by
  construction.
- The landmark layer's former hard-coded constants become config, all defaulting to the previous
  values so the default path stays byte-identical: `retrieval.landmark_fan_out` (3),
  `landmark_rare_floor` (3), `landmark_rare_divisor` (20), `landmark_rare_cap` (unset = derive), and
  `landmark_df_over_offsets` (false).

**Why this went unnoticed for so long — the lesson, and the invariant it buys.** The D16 rivalry
measured which *challenger* (hole-context vs landmark) to keep **beside** the bag. It never asked
whether the **incumbent** earned its own keep, and no counter existed that could have answered:
`verified_only_bag` did not exist. **INVARIANT, now enforced in `matchtree.rs`: any second candidate
layer added here MUST ship with a unique-yield counter.** A layer whose marginal contribution over the
layers it runs beside is not a live, per-scan number cannot be shown to earn its keep — and an
always-on join that yields nothing is indistinguishable from one that yields everything, until someone
counts.

Supersedes the retrieval-union half of D16 (its hole-context verdict stands). Spec §5.5.2/§5.6 updated
(PLAN.md Rev 10); CALIBRATION.md §7.4(b) annotated.

---

## D49 — One allocator: jemalloc on every target but Windows (supersedes D42's musl-only mimalloc gate; 2026-07-11)

D42 made mimalloc the `#[global_allocator]` **gated to `cfg(target_env = "musl")`**. glibc and macOS
kept the system allocator. D42's *finding* was right and is unchanged: musl's default allocator is
**~16x slower** than glibc under reprise's rayon-parallel scan (77 s vs 4.7 s on the 500k perf corpus).
**The gate was the mistake.**

**What the gate cost: a 6.8 GB dev/prod skew.** Dev, CI, and release-on-glibc all ran plain glibc
malloc and peaked at **22.7 GB** on `drivers/`; only the shipped musl binary got a fast allocator and
peaked at **15.8 GB**. Every Tier-2 memory budget was reasoned from a profile that **no shipped binary
had**. A whole optimization campaign was aimed at a build no user runs — this is the entry CLAUDE.md's
first rule cites.

**glibc has its own, independent allocator problem** (this is the second, separately-measured reason —
not a restatement of D42's): glibc malloc **cannot give back the trees the memory gate frees**.
Extraction packs ~12.7 GB of `NormNode` (64 B each) into rayon's per-thread arenas as *millions* of
small chunks; the gate spills and frees the trees, leaving ~8.7 GB of free chunks (18.3 M of them at
`drivers/` scale) scattered **mid-arena** — so almost no page is wholly free and `malloc_trim` reclaims
~nothing. The near tier then demands **large contiguous** Vecs (the landmark entries/events), which
exceed the mmap threshold and are served by **fresh mmap** rather than out of that 8.7 GB. The freed
memory is the wrong *shape* to satisfy the new demand, so both are resident at once. jemalloc's
arena/extent reclaim returns it: **peak RSS 22.70 → 15.37 GB (−7.33 GB, −32%) and wall −29%** at
`drivers/` scale, interleaved. Output identical.

**DECISION: jemalloc (`tikv-jemallocator`) as `#[global_allocator]` on every target except Windows.**
jemalloc measured strictly better than mimalloc on both `drivers/` and `fs/`, with no fs-scale
regression, so it replaces mimalloc *everywhere it can* rather than merely closing the musl gate.

**Windows keeps the system allocator — not by choice.** `tikv-jemalloc-sys` does not build for
`x86_64-pc-windows-gnu` (reprise's shipped Windows target): "could not find native static library
`jemalloc`", mirroring long-unresolved upstream Windows gaps in jemalloc itself (MSVC explicitly
unsupported; `-gnu` has an open, unmerged fix attempt). This is a hard build failure, not a judgment
call. Consequence to remember: **a Windows memory figure is not comparable to any other target's.**

**The general rule this buys:** *the binary you measure must be the binary you ship.* A per-target
allocator gate silently forks the memory profile, and the fork will be discovered — expensively — only
after budgets have been built on the wrong branch of it.

**Amendment (2026-10-08, owner ruling): macOS joins Windows on the system allocator.** reprise's first
release failed on both apple-darwin targets: `tikv-jemalloc-sys` does not cross-compile under
cargo-zigbuild (the release toolchain) — its configure step fails on a missing `sys/syscall.h`. The gate
is now `cfg(not(any(target_os = "windows", target_os = "macos")))`. The invariant: **jemalloc wherever it
builds and has been measured; Windows and macOS use the system allocator.** macOS's system allocator is
**unmeasured** on reprise's workload (a follow-up measures it), so a macOS memory figure is not comparable
to a jemalloc target's. musl keeps jemalloc (D42's ~16x finding is untouched).

---

## D50 — The inliner's SCC bypass is rationed (`max_scc_depth`), with an aggregate node backstop (2026-07-11)

`resolve_policy` exempted mutual-recursion **SCC partners from BOTH `max_depth` and
`max_callee_tokens`**. The intent (spec §5.4, and the inline module's own doc) was always "inline each
SCC partner **once**" — but nothing enforced the *once*, so the exemption was effectively unbounded.

**What that cost.** One redis unit expanded to **25.1 M nodes — 22× the entire corpus** — and exhausted
the machine's memory. And the size cap was not only a cost cap: **`max_callee_tokens` is also the
precision guard.** Skipping it splices a large shared helper's mass into every caller and *manufactures
false clones out of the shared bulk* — observed concretely in btrfs, where `check_system_chunk` and
`btrfs_reserve_chunk_metadata` were reported as clones purely on the mass of the 74-line
`reserve_chunk_space` they both call. A cap that is bypassed for cost reasons silently takes a
precision guarantee with it.

**DECISION — ration the bypass, and backstop the unit:**
- **`inline.max_scc_depth` (default 1).** The SCC bypass still exists (an SCC partner *must* be able to
  bypass the caps or mutual recursion cannot be converted to self-recursion at all), but it is bounded:
  at most `max_scc_depth` SCC-partner splices may be on the stack. Default 1 = exactly the "once" the
  module always documented.
- **`inline.max_expansion_nodes` (default 250,000).** A pure aggregate per-unit backstop, charged
  across the whole expansion and checked **before** the SCC bypass (the SCC round does not get to
  bypass the backstop). It sits ~20× above the largest unit measured on any of eight corpora (redis,
  12,232 spliced nodes) and ~100× below the 25.1 M-node pathology it exists to stop. **Zero units
  truncate at any value in [25k, 500k]** — so the default is inert *by measurement*, not by hope.

**The budget is NOT fingerprint-determining, by policy.** Over budget, the unit is **skipped whole** —
it gets no inline variant at all, never a *partially* expanded one. This is the load-bearing design
choice: a partially-expanded unit would make the fingerprint a function of the budget (and thus of
config, and of expansion order), which would make the cache key and the output depend on a resource
limit. A whole-unit skip only ever *removes* an inline-assisted candidate; it can never alter one.

New stat **`inline_budget_skipped_units`** reports when the backstop fires, so it cannot fire silently
(it currently fires on nothing). Spec §5.4 updated (PLAN.md Rev 10).

---

## D51 — The landmark rarity gate is DELETED, not tuned (2026-07-12)

The landmark retriever (§5.5.4) gated which offset-sorted subtree peaks become constellation
anchors on a document-frequency cap: `rare_cap = landmark_rare_floor.max(n_units /
landmark_rare_divisor)` (historically `3.max(n/20)`), computed by default over `bag_set` rather
than the `offsets` inventory the gate actually filters (the E5b defect: every 3-to-5-token subtree
is absent from that `df` map, hits `unwrap_or(0)`, and is admitted as maximally rare regardless of
its true frequency).

**Measured, on real corpora (fs: 754,254 hashes; drivers/net):** the shipped gate is inert — it
rejects 3 of 754,254 hashes on fs and has never rejected a subtree of ≥7 tokens. The derived cap
sits 40–160× above the `df` distribution it gates (p99 of 3-token `df` is 46 on fs; the cap is
~1,968). Fixing the E5b defect so the gate binds on the inventory it filters does not help: at
every percentile tried, from the mildest (top 0.1%) up, it removes candidates and index rows but
**zero junk groups** — every group it costs is a real, tight clone family (median divergence
0.08–0.10), concentrated in units near the size floor (~46 median tokens: a unit that small has
few peaks to begin with, so culling its common ones drops it below `shared_landmarks_min` and it
stops being a candidate at all). `df` says nothing about whether the pair an anchor mints is real;
no threshold on it can separate signal from noise.

**DECISION: delete the gate outright, not tune it.** Every offset-sorted subtree peak is now
admitted into the constellation. Deleted: the `df` map construction in `Landmark::candidates` (a
754,254-entry `HashMap` per language, built solely to feed the gate), and the three config keys
that existed only to parameterize it (`landmark_rare_floor`, `landmark_rare_divisor`,
`landmark_rare_cap`, plus `landmark_df_over_offsets`, the E5b toggle). `landmark_fan_out` stays —
it is the real memory/recall lever, orthogonal to rarity.

**Measured effect of deletion, on real corpora:**

| corpus | groups | candidates | landmark index | peak RSS |
|---|---|---|---|---|
| fs (linux/fs) | 6,484 → 6,484 (1 group absorbed into a larger family, net 0) | +3.1% | +0.6% | flat to slightly lower |
| net (linux/drivers/net) | 28,743 → 28,747 (+4; every one of the 8 "lost" groups is a strict member-subset of a "gained" group — 100% absorption, zero true loss) | +3.4% | +0.7% | flat to slightly lower |

Peak RSS does not regress — if anything it trends slightly down, because the deleted `df` `HashMap`
had its own real cost that offset the modest growth in admitted candidates and index rows.

**The architectural point.** Flood control belongs at the **candidate** level, where pairwise
evidence exists to weigh a match — the §0.3 coverage-fraction gate already drops more candidates on
fs than survive it, at zero measured recall cost, because it weighs a shared constellation against
the size of the smaller unit. A rarity gate acts on **anchors**, before any pair exists to weigh:
it destroys evidence pre-emptively rather than adjudicating it. That is why one mechanism is free
and the other never was.

Spec §5.5.4/§9 updated (PLAN.md); `docs/substantiality-metric.md` and `CALIBRATION.md` annotated
where they described the gate as live.

## D52 — `check` reads the git object store: the INDEX, never the worktree (supersedes D41's base-worktree + archive fallback; 2026-07-13)

`reprise check` resolved both halves of its input from the **working tree**: the changed-unit set
came from `git diff -U0 <base>` (no `--cached`), and the file *content* came from a filesystem walk.
Base state was synthesized by materialising the base ref as a real checkout — `git worktree add`
**inside the scanned repo**, removed in `Drop`, with a `git archive | tar` fallback (D41(b)) for
clones where `worktree add` fails.

Both halves were wrong, and for the same reason: **the scanner could only read a filesystem**, so
`check` had to conjure a filesystem to read.

**Defect 1 — it judged code that was not being committed.** Reported from the field: a commit of
five staged files was failed by `inconsistent-update` findings in two files that were merely *dirty*
in the checkout, left there by a different concurrent session. On a shared or multi-agent working
tree — the workflow reprise is explicitly built for — the flagship pre-commit gate fails commits
over other people's work-in-progress. A gate that cries wolf is a gate people disable, and CLAUDE.md
tells agents never to bypass it.

**Defect 2 — a report-only tool wrote to the scanned repo.** `Drop` does not run on `SIGKILL`, and
an OOM-killed scan is exactly that; a killed `check` strands a worktree registration in the *user's*
`.git`. Not observed in the wild, but structural.

**The decision: make the content source an abstraction** (`src/source.rs`, `ContentSource`).
`scan` reads the live checkout (`FsSource`). `check` reads git objects (`GitSource`): the **index**
for the prospective commit, the **base ref** for base state — via `ls-files --stage` / `ls-tree -r`
plus one `cat-file --batch` pass. `git diff` gains `--cached`.

Consequences:
- **The bytes judged are the bytes committed.** An unstaged edit is invisible to `check` by
  construction, not by filtering. (Filtering findings to the staged *file list* while still reading
  worktree *content* was considered and rejected — it fingerprints bytes that are not being
  committed.)
- **No worktree is created in a user repo, ever.** The guarantee is structural rather than
  best-effort cleanup, so `Drop`-vs-`SIGKILL` stops mattering.
- **D41(b)'s archive fallback is deleted, not ported.** It existed solely to work around checkout
  layouts where `worktree add` fails; object reads do not care about checkout layout. Its
  shell-injection hardening (cute-coral) is preserved by construction: the base ref is resolved to a
  SHA via `rev-parse` and passed as a verbatim argv element, never through a shell.
- **Cache-neutral.** The D19 per-file cache is content-addressed, so a staged blob whose bytes equal
  the on-disk bytes is a cache HIT across sources (measured on ctxloom: 1031 hits, 0 misses).
- **`scan` is byte-identical** — verified on reprise itself and on ctxloom, every group, finding and
  stat, timings excluded.

**In CI this changes nothing:** a CI checkout has index == HEAD, so `--cached` against the merge-base
yields exactly the PR's changes. It changes local use: `check` now reports on what you have *staged*.
An unstaged edit is not part of the prospective commit and is not reported.

## D53 — `check` is a PR check: the CLI resolves the merge-base by default (2026-07-13)

`check` is specified as PR mode (PLAN.md §2; README: "this is what runs in CI on a PR"), and the
base-resolution policy for it already existed — `resolve_base`: explicit → pinned `[baseline] ref`
→ **merge-base with the default branch** → `HEAD`. But it lived in `reprise-server-core` and was
wired into the **MCP and LSP servers only**. The CLI required an explicit `--base` or a pinned ref
and **errored** otherwise. The flagship PR check had no PR base.

**What that cost.** The one deployment that mattered — a real pre-commit hook — could not use the
default, so it pinned `--base HEAD`. That silently turns a PR gate into a **per-commit** gate: a
duplicate introduced in branch commit 1 is no longer "touched" by commit 2, so it passes the local
hook and then fails in CI, which diffs against the merge-base. **The local gate and the PR gate
disagreed by construction.** With `--base HEAD`, the only thing separating "the commit" from "the
checkout" is the index — which is precisely the confusion D52 had to untangle.

**Decision.** `resolve_base` moves into the core (`reprise::baseline`), and the CLI uses it. Bare
`reprise check .` now answers the question the command is for. `reprise-server-core` re-exports it
rather than keeping a copy: **one resolution rule for the CLI and both servers**, because a base
that differs between a local run and CI turns a green hook into a red PR.

This also retires an axis-1 duplication: server-core carried its own `git()` helper whose doc
comment said it scrubbed `GIT_INDEX_FILE` "for the same reason as `reprise::check::git_cmd`". The
core helper is now the only one.

**Consequence for hooks.** A pre-commit hook should pass no base (or the merge-base) rather than
`--base HEAD`, so it previews exactly what CI will say. Once every copy of a duplicate lives on the
branch, the gate stays quiet; while the branch carries a finding, it keeps reporting — which is what
a drift gate is for. Base state is SHA-keyed and cached, so the extra scope costs one cached base
scan.

## D54 — Self-edges are not coupling, and a self-loop is not a reported cycle (2026-07-22)

WP5's graph engine had to answer two questions the metrics plan left open: does an edge
from a node to itself contribute to Ca/Ce, and does a node whose only edge is a self-loop
count as a strongly-connected component worth reporting?

**Decided: no to both.** Self-edges are excluded from the coupling counts, and SCC
reporting keeps the literal "size >= 2" rule, so a self-loop is a degenerate cycle the
report does not surface.

**Why.** Martin's package metrics measure coupling *between* units — afferent and efferent
coupling are about who depends on you and whom you depend on. A unit depending on itself
answers neither question, and counting it inflates both numbers with a quantity that says
nothing about the unit's position in the graph. The SCC rule follows from the same
reasoning: the cycle report exists to surface mutual dependencies between distinct units.

**What this gives up.** A genuine self-import is often a bug signal in its own right — a C
translation unit including itself, say. That signal is now invisible in the metrics output.
If it is wanted it should be a separate finding with its own name, not a silent contribution
to a coupling score, because the two mean different things to a reader.

**Instrumented, not argued.** Both behaviours are pinned by tests
(`self_edge_does_not_count_as_coupling_and_is_not_reported_as_a_cycle`), so a future change
here is a visible test edit rather than a drift.

## D55 — Wave-1 metrics: measured mutation kill rates and the C shadow error bar (2026-07-22)

The metrics modules landed with kill-rate claims attached. Some were measured, one was
*inferred* from re-running only the mutants a fix had just targeted — which is the shape
of measurement that flatters itself. All six modules were then measured unscoped, one
module per run, via `just mutants-metrics`:

| Module | Mutants | Caught | Missed | Kill rate (viable) |
|---|---|---|---|---|
| `metrics/lang/rust.rs` | 49 | 45 | 0 | 100% |
| `metrics/lang/python.rs` | 44 | 41 | 0 | 100% |
| `metrics/lang/go.rs` | 45 | 42 | 0 | 100% |
| `metrics/lang/c.rs` | 45 | 44 | 0 | 100% |
| `metrics/graph.rs` | 60 | 51 | 2 | 94.4% |
| `metrics/cohesion.rs` | 14 | 12 | 1 | 92.3% |

Every module clears its target. **Every survivor is a provably equivalent mutant**, each
verified by reading the code rather than accepted from a report: the `graph.rs` pair turn
`<` into `<=` at sites that then rewrite a value with itself, and `cohesion.rs:82`'s
`(i+1)..n` → `(i*1)..n` adds only the self-pair `(i,i)`, which union-find ignores. One
`graph.rs` mutant is a timeout — an induced infinite loop, functionally a kill.

**The C shadow error bar, measured rather than argued.** C's use-detection is shadow-aware
but function-wide, not scope-precise: a local sharing a file-static's name suppresses every
use of that name in the function. The error runs in the unsafe direction — a suppressed use
drops an edge, splits a component, and reports a file as LESS cohesive than it is. Frequency
on real code (redis + curl, `deps/` excluded), measured through the extractor's own
`collect_top_level`/`shadow_set` rather than a reimplementation:

- 163 files carrying at least one file-static, 6452 functions, 610 static declarations
- **2 suppressed (function, static) pairs**, in 2 files, both under `curl/docs/examples/`

So the approximation is ~0.03% of functions and touches no core code in either project.
It is a real unsoundness with a measured cost near zero — not a reason to add scope
tracking, and not a reason to pretend the limitation is absent. The probe is a retained
`#[ignore]`d test, so the number can be refreshed instead of remembered.

**Caveat kept with the number:** this measures how often the condition fires, not the
precision impact per firing, and the probe skips `tests/` directories alongside `deps/`.

## D56 — S0.2/S0.3 measured: per-commit-snapshot gate deferred behind an OID-aware GitSource (2026-07-24)

Measured on a full-history ripgrep clone (2280 commits), last 100 first-parent commits,
within-run ratios against an interleaved cold single-scan control (median of 3; the
control drift was 188/270/169 ms — the ±50% wall drift, live and real, which is why the
headline is a ratio, not a millisecond).

- **S0.3 — no gix.** Subprocess git is 2.79% of end-to-end warm wall. `git log
  --name-status` over the whole 2280-commit history is 81 ms; the per-commit ls-tree loop
  is 2.2 ms/commit. Subprocess git does not scale-limit historical mode. Decision: stay on
  the shell-git funnel (`vcs.rs`); do not adopt gix.
- **S0.2 per-commit-snapshot gate FAILED at face value** — warm 100-commit walk = 57.76×
  a single cold scan, against a 20× threshold. But the reading is not "too expensive":
  warm per-commit (108 ms) is *cheaper* than one cold scan (188 ms), and the walk hit a
  **100% adjacent-commit cache hit rate** (0 misses over 100 commits). The 57× is simply
  100 scans, and the 20×-for-100-commits threshold demands each warm commit cost <20% of a
  full cold scan — near-impossible while `GitSource::new` re-cats every blob of every
  commit's full tree.
- **The coupled OID-aware trigger FIRED** — git-plumbing share 35.86% (≥20%). Decomposed:
  ls-tree is ~2 ms of GitSource's ~39 ms/commit, so ~37 ms/commit is `cat-file` reading
  ~222 unchanged blobs. That is the waste, and the 100% hit rate proves adjacent commits
  barely differ.

**Decision (coordinator + user, escalation #2b):** do NOT cut per-commit snapshots. Build
an OID-aware `GitSource` that cats only blobs whose OID changed since the previous commit,
then re-run S0.2 and apply the gate to the improved number. Cutting the feature now would
abandon it on a cost the plan already named the fix for. Co-change (WP6's other half) is
unaffected and cheap; it proceeds regardless.

The harness (`examples/s0_history.rs`, `just s0-history`) is retained so the re-gate is a
re-run, not a rebuild.

## D57 — OID-memoized GitSource built; the §4.5 facts memo is what actually closes the S0.2 gate (2026-07-24)

Escalation #2b: the user directed building the OID-aware GitSource, then re-gating. Both
done, on ripgrep (100 first-parent commits, within-run ratios vs a cold single-scan
control). The result changed the picture the naive proxy painted.

- **OID-memoized `GitSource` (`BlobMemo`)** cats each distinct blob ONCE across a walk —
  **183 distinct blobs vs ~22,000 naive re-cats** — byte-identical to a fresh construction
  (the invariant is tested). It drops the git-plumbing share from ~35% to **~9%**, closing
  the OID-aware trigger it was built for.
- **But the git win is not the gate.** The S0.2 harness had measured `corpus_units_from`
  (the clone pipeline) as a proxy. Measuring the REAL WP6 per-commit cost — metrics-facts
  extraction — showed **253× a cold scan** (99% extraction, 1% git): metrics facts have no
  per-file cache, so every unchanged file is RE-PARSED every commit (10048 parses, 0 reused).
- **The §4.5 blob-OID facts memo is load-bearing.** Memoizing facts by content identity
  (identical content ⇒ identical facts) collapses 253× → **8.76×**, under the 20× gate —
  9865 memo hits, 183 misses (each distinct blob parsed once). Without it the feature fails
  the gate by 12×; with it, it passes comfortably.

**Decision:** per-commit metric snapshots SHIP, conditional on WP6 implementing the §4.5
OID→facts memo — which is therefore a REQUIRED, gate-critical component of WP6, not an
in-run nicety. The OID-`GitSource` remains valuable (cheap construction for any walk) but
is insufficient alone. S0.3 unchanged: no gix (subprocess git ~4% of wall).

The harness (`just s0-history`) measures all four walks (naive/OID/facts/facts-memo) so the
WP6 implementation can re-confirm the real facts-memo number, not the proxy.

## D58 — WP4 resolvers: all four wave-1 languages ship; S0.1 measured (2026-07-24)

Every wave-1 Tier-2 resolver clears the §8.1 gate (precision >= 0.90 AND recall >= 0.60).
Go and Python were gated by full-coverage automated oracles; C and Rust by hand-labelled
samples against the real corpus (the user chose full sampling over lighter proxies).

| Lang | precision | recall | oracle | mutation |
|---|---|---|---|---|
| Go | gin 0.92, cobra 1.00 | 1.00 | `go list` (±`-test`) | 100% |
| Python | flask 1.00, click 1.00 | 1.00 | `importlib` path arithmetic | 100% |
| C | 1.00 (n=100) | 1.00 (n=78) | hand-labelled, redis+curl | 100% |
| Rust | ~1.00 (n=25 hand + full-pop screen) | ~0.83–0.91 | hand-labelled, serde+ripgrep | 100% |

**The systemic bug S0.1 caught (all four):** every resolver assumed relative `FileFacts.file`,
but production sources hand out ABSOLUTE paths. Edges came out absolute (C, Rust) or
absolute-from/relative-to (Go, Python) — internally inconsistent and invisible across WP7's
root-relative layers (§4.2). Only real-corpus S0.1 exposed it (0% precision on gin before
the fix); unit tests with relative fixtures all passed. All four now strip root, each with
an absolute-path regression test.

**Rust bare-module fix (found by hand-labelling serde):** `use crate::{bound, dummy, ...}`
collapsed to the crate root `lib.rs` instead of the sibling module files — a mis-target AND
a recall loss. The non-glob walk now descends into a trailing segment that names a literal
`mod`-declared child. Recovered 29 serde edges. The initial 0.894 precision estimate was a
MIS-ASSESSMENT: the remaining crate-root edges are correct (`crate::private` is a `struct`
defined in lib.rs, not a module), so post-fix precision is ~1.00, not 0.90.

**Rust `super::` is deliberately unresolved** (the agent's call, confirmed): WP3's flat
`ImportFact` cannot tell `use super::*` inside an inline `mod tests {}` from a real top-level
`super::`, so resolving it would forge a false edge on every file with unit tests. It is
9% of serde's in-repo sites, 17% of ripgrep's — the dominant recall loss, and why Rust
recall is ~0.85 rather than ~1.0. A bounded, measured recall trade for precision.

**Precision fixes shared across resolvers (D54-consistent):** testdata dirs are not Go
packages; a package/file importing itself emits no self-edge (Go and Python both).

## D59 — WP6 ships: the facts memo is keyed on (blob, path), and the S0.2 gate now measures the shipped memo (2026-07-24)

WP6a/WP6b/WP6c are implemented and `reprise metrics --history N` reports a per-commit
metric series plus the raw file-level co-change matrix over the same window. Three things
were learned by measuring or by testing, and each changed the code.

**The facts memo cannot be keyed on the blob OID alone.** `lang::extract(path, src, lang)`
is a pure function of its inputs, and the PATH is one of them: it becomes `FileFacts.file`,
and C names its `FileModule` container after it. Git stores content once, so two
byte-identical files share a single blob OID — an OID-only key served the second file the
first one's facts, and with them its identity. A tree with two identical Python files
produced a graph carrying one node TWICE and silently dropping the other. Identical files
are ordinary (empty `__init__.py`, duplicated headers, re-exported stubs), so this is a
live corruption, not a corner case. The memo now keys on the extractor's full input, which
makes the failure unrepresentable. It costs no hit rate: across a walk a file keeps its
path, and only identical-content-different-path misses — the correct answer.

**Co-change had to be scoped with `git log --relative`.** `git log` names files from the
REPO root and reports the whole repo; a metrics run is scoped to its SCAN root and names
every node relative to that. Run against a subdirectory the two disagreed twice over: every
path gained a prefix no other layer uses, and files from outside the scan appeared as if
inside it. Because WP7 compares layers by node NAME, that mismatch does not error — it
silently finds nothing. `--relative` is git's own answer (exclude changes outside the
directory, emit paths relative to it), so no prefix arithmetic is hand-rolled.
`ls-tree`/`ls-files` are already cwd-relative, so `GitSource` needed no equivalent change.

**S0.2 re-gated against the SHIPPED memo, not a stand-in.** The harness had stood a content
hash in for the blob OID and skipped extraction outright on a hit, so it never paid the
`FileFacts` clone a real hit pays — it measured a mechanism that does not ship, the same
way `bench-retrieval` reimplemented production helpers. `FactsMemo::facts_for` is now the
one implementation both the walk and the harness drive. Re-measured on ripgrep, 100
first-parent commits, machine otherwise idle:

| walk | ratio vs cold scan | gate |
|---|---|---|
| REAL WP6 cost, no facts memo | 209.89x | FAIL |
| REAL WP6 cost, with the §4.5 facts memo | **9.00x** | **PASS (< 20x)** |

hits 9865 / misses 183 — the same hit/miss split the stand-in reported, so the (oid, path)
key costs no hit rate on this corpus. D57's 8.76x reproduces at 9.00x, within the box's
drift. **Per-commit metric snapshots ship.**

**Report honesty rules carried into the new surface.** An absent measurement is never
printed as a score: a container below two methods has no LCOM4 and is not ranked; a node
with no edges has `I = 0` by definition so its `D = 1.00` is the maximum by construction
and it is excluded from the distance ranking AND counted; propagation cost prints `n/a`
when no edges resolved, because its diagonal convention floors an edgeless N-node partition
at 1/N. Dogfooding found the D-ranking bug — on reprise itself the ranking was entirely
unconnected files until it was fixed (70 now excluded and counted).
## D60 — WP7 three-layer coupling ships as a mechanics-only gate; usefulness is pre-registered, not judged (2026-07-25)

Static (WP4 resolvers), co-change (WP6c), and clone-group (a `ScanReport`) are compared per
language partition, in that partition's native node space (`resolve::node_kind`), never
pooled across languages. `--layers` is off by default; `src/metrics/layers.rs` is the pure
comparison engine (`LayerPair`/`Layer`/`compare`), holding no reference to `resolve`,
`cochange`, or `report` — it consumes plain `String` pairs plus a `&'static str` node-kind
tag, so deleting it plus its call sites orphans nothing in WP4/5/6. Projection (turning
resolved edges / co-change pairs / clone groups into that pair currency) lives in the
separate `src/metrics/layers_report.rs`, which is allowed to depend on WP4/6/the clone scan.

**The measured hazard the prompt named, confirmed and fixed:** `reprise scan . --format
json` shows `Member.file` as `"./src/frontend/c.rs"` (a `./`-prefixed
`ContentSource`-supplied path) while `resolve::node_file` yields `"src/frontend/c.rs"`. An
unnormalized clone-layer projection would silently overlap the static layer in zero names.
Every projection (`layers_report::project_cochange`/`project_clone`) routes through
`resolve::node_name` against the source's own root; a regression test
(`clone_layer_pairs_are_normalized_through_node_name_matching_the_static_layer`) fails if
`project_clone` ever reverts to a raw `Member.file`.

**Gate is mechanical only, per the prompt:** the agreement matrix's row/column identity
(`agreement[i][i]` = layer i's own distinct-pair count, `agreement[i][j]` = the symmetric
intersection size) is asserted on hand-drawn fixtures; the node-space mismatch check
(`debug_assert!` + a hard `ensure!` returning `anyhow::Error`, since the assert alone
compiles out in release) is exercised via `catch_unwind` so the test holds under either
build. No usefulness threshold gates `just test`.

**Pre-registration (escalation #3 — judgement is the user's, not recorded here):** written
to `/home/babbitt/.ctxloom/sessions/gaunt-moot-floss/wp7-prereg.md` before running on
ripgrep (2280 commits, 110 tracked `.rs` files, a ~10-crate Cargo workspace), predicting the
top extraction-candidate shapes and naming concrete failure conditions. The actual run (HEAD
`f9c05a949d1a0dc8e16dee28ca9605d38611faeb`, clean tree before and after): static
`agreement[0][0]` = 162, `commits_covered` = 498, top extraction candidates dominated by
cross-crate production-code parallels with no static edge (`pcre2::matcher` vs
`regex::matcher`, `printer::json` vs `printer::standard`/`summary`, `flags/doc/help.rs` vs
`flags/doc/man.rs`) rather than test-fixture boilerplate alone. Recorded as data in the
pre-registration file, not as a verdict.

## D61 — WP7's usefulness verdict: the head of the ranking holds, but 69% of the tail is a resolver artifact (2026-07-25)

Coordinator's judgement on WP7's pre-registered check (escalation #3;
pre-registration at `sessions/gaunt-moot-floss/wp7-prereg.md`, written before the run).
**The build gates on none of this** — WP7 is mechanics-gated only, by design.

**Against the pre-registered failure conditions, the hypothesis is NOT refuted.** None of
the four fired: the static layer is not degenerate (162 pairs over 110 files, 185 edges),
`commits_covered` is 498 rather than a shallow window, no top-15 pair looks like
commit-authorship noise, and the list is not all test/fixture boilerplate. The
pre-registered POSITIVE condition is met: `crates/core/flags/doc/help.rs <-> man.rs`
(clone 331), the `printer::json`/`standard`/`summary` family (207/106/42), and
`pcre2::matcher <-> regex::matcher` (118) are parallel implementations with no static
edge — the shape a maintainer would plausibly consolidate.

**But a confound the pre-registration did not consider, found by measuring the output:**
the Rust resolver treats each workspace member as an independent crate root, so it never
resolves cross-crate edges at all. Every cross-crate pair is therefore "statically
independent" BY CONSTRUCTION, not because the code is decoupled. Counted on ripgrep:

| extraction candidates | count | share |
|---|---|---|
| cross-crate (static layer cannot connect these) | 207 | **69%** |
| same-crate (genuinely statically independent) | 91 | 31% |

The ranking's HEAD survives — 4 of the top 5 by clone weight are same-crate — which is why
the verdict is "useful, with a caveat" rather than "degenerate". But a reader working down
the list past the first few entries is reading a resolver limitation as a finding, and the
report currently presents both kinds identically.

**Decision:** WP7 ships as-is (it gates nothing, and the head of the ranking is real). The
cross-crate/same-crate distinction is NOT implemented here: "compilation unit" is a
per-language notion, and forcing a shared cross-language version of it is the convergence
this project stops on when it turns costly (CLAUDE.md axis 2). The next measurement, before
any second repo is read as confirmation, is to mark each pair with whether the static layer
could have connected it — an honesty fix of the same kind as excluding unconnected nodes
from the D ranking, and one this table now quantifies rather than assumes.

## D62 — mutation gates for the metrics modules, and the two gaps accepted rather than gamed (2026-07-25)

The plan gates `history.rs` and `layers.rs` at >= 75%. Measured on the committed tree
(`just mutants-metrics <module>` — note it builds its worktree from HEAD, so uncommitted
tests are invisible to it, which silently produced an unchanged score once):

| module | caught | missed | kill rate |
|---|---|---|---|
| `history.rs` | 11 | 0 | **100%** |
| `layers.rs` | 23 | 0 | **100%** |
| `report.rs` | 16 | 0 | **100%** |
| `cochange.rs` | 39 | 2 | 95% |
| `layers_report.rs` | 11 | 1 | 92% |

**`report.rs` started at 42%** — the lowest of the set and the module assembling every
number the report prints. Raising it found a real defect rather than just adding
assertions: the SCC size filter there was **dead code**. `Graph::sccs` already retains only
components of two or more, so `report.rs` re-filtered the same invariant — no mutation of
that filter could change any output, which is exactly how mutation testing reports dead
code. A second copy of an invariant is free to drift from the one that decides, so it is
deleted, and the call site names the contract it relies on. The rest of the lift was
coverage the honesty features never had: the resolver error bars (an empty accuracy string
silently removes the warning that stops an edge count being read as a census), the
generated-file and unreadable-file counters, Go package-node type aggregation, and the
abstract/concrete split behind Martin's A — a fixture of only concrete types reads A = 0
whether the numerator works or not, so the Go fixture now declares an interface too.

**Two survivors are accepted, not gamed.** `cochange.rs`'s remaining pair mutate the
`hops > 64` bound inside `canonicalize`'s cycle backstop: its only observable behavior is
"does not hang", which IS tested (the `|| -> &&` mutant is caught by that test hanging), and
pinning the exact bound would couple a test to an implementation constant that real
rename chains never approach. `layers_report.rs`'s survivor replaces
`count_cross_language`'s return with a constant; the count is asserted in a fixture where
its true value is 1, so the constant coincides. Both are recorded here rather than papered
over with an assertion written to move a number.

## D63 — in-repo cross-crate Rust dependencies resolve; D61's confound is fixed at its source (2026-07-25)

D61 recorded that 69% of WP7's extraction candidates on ripgrep were "statically
independent" only because the Rust resolver could not connect them, and named marking those
pairs as the next step. Measuring the cause first — this project's first rule — showed
marking was the wrong fix: the resolver's blind spot was itself the defect.

**The defect was a misreported error term, not only a recall gap.** A declared in-repo path
dependency (`beta = { path = "../beta" }`, `use beta::helper;`) produced ZERO edges and was
counted as `unresolved_external` — a counter `src/metrics/resolve.rs` documents as "the
target is outside the scanned root … excluded BY DEFINITION, **not a failure**". A workspace
member is inside the scanned root, so a real miss was filed under "not a miss". The Go
resolver, checked on a synthetic `go.work` repo, has the same recall gap on multi-module
layouts but counts it `unresolved_unknown` — its own error term. Go fails visibly where Rust
failed silently, which settled the classification rule: an in-repo target that cannot be
walked is `unknown`, never `external`.

**The fix.** Each crate's `[package] name` is read as TEXT (buildless intact — no cargo, no
rustc), mapped `-`→`_` to its Rust identifier and to that crate's LIB root. `resolve_import`
consults that map before either `External` return, reusing the SAME module walk `crate::`
uses rather than a second walker. Local modules still shadow a same-named crate; genuine
external crates still resolve external; a crate referencing itself emits no self-edge (D54).

**Measured on ripgrep (110 files), and independently re-verified by me:**

| | edges | unresolved_external | unresolved_unknown |
|---|---:|---:|---:|
| before | 185 | 582 | 127 |
| after | **228** | 456 | 139 |

The 126-fact drop in `external` reconciles exactly against a raw count of `ImportFact`s
whose leading segment names one of the 11 workspace crates: 114 became edges, 12 became
honest `unknown` (unwalkable deeper paths). **Precision: 0 false positives** — checked twice
independently, once by the executor and once by me parsing every `Cargo.toml` with `tomllib`
and requiring each cross-crate edge to connect a declared `path`-dependency pair (33
cross-crate static edges sampled, all declared).

**D61's finding is superseded, not merely improved.** The cross-crate share of extraction
candidates fell 69% → 56%, but the share is no longer the point: before, a cross-crate pair
was statically independent VACUOUSLY, because no such edge could ever exist. Now that 44 of
them resolve, a cross-crate pair that remains independent is a real observation. WP7's
ranking tail is trustworthy for the first time, and the "mark unconnectable pairs" task D61
proposed is obsolete.

**Two residual gaps, stated rather than closed.** `pub extern crate grep_pcre2 as pcre2;`
is captured under the source name, not the alias (the same `as`-alias gap already documented
for `pub use`), so a few cross-crate deps still miss — a recall loss, never a false edge.
And D58's Rust recall (~0.83–0.91) was hand-labelled over INTRA-crate resolution; this
change adds a cross-crate slice measured only against the declared-dependency oracle. That
figure is therefore not restated here: a combined recall number would need the hand-labelling
D58 did, and inventing one would be exactly the unmeasured-number habit CLAUDE.md exists
to stop.

## D64 — Go multi-module repos resolve; and a correction to D63's claim about Go's honesty (2026-07-25)

**Correction first.** D63 stated that the Go resolver "has the same recall gap on
multi-module layouts but counts it `unresolved_unknown` — its own error term… Go fails
visibly where Rust failed silently." **That is wrong**, and it was wrong because it
generalized from a synthetic fixture. That fixture was a `go.work` tree with NO root
`go.mod`, so `module_path(root)` returned `None` and the resolver took its unresolved-stub
path, counting everything `unknown`. A real multi-module repo HAS a root `go.mod`, so every
import belonging to a sibling module fails the module-prefix check and lands in `external` —
the identical misfiling Rust had, at far larger scale. Measured on etcd (13 in-repo modules,
1078 Go files): **2 edges, 6,989 `unresolved_external`, 0 `unknown`**, against **2,248
import sites naming an in-repo module**. Generalizing from a fixture instead of a real repo
is precisely the failure mode this project's first rule exists to prevent, and it produced a
false entry in this log one decision earlier.

**The fix.** Every non-vendor `go.mod` under the root is discovered and read as TEXT
(buildless intact — no `go list`). An import resolves against the LONGEST matching in-repo
module prefix on path-segment boundaries, and the target directory is that module's own
declaring directory joined with the import's remainder. Mapping the declared module path to
its declaring directory handles version suffixes with no arithmetic: `api/go.mod` declares
`go.etcd.io/etcd/api/v3` while living in `api/`, and `client/v3/go.mod` declares
`go.etcd.io/etcd/client/v3` living in `client/v3/`. An in-repo prefix match onto a package
the scan never saw counts `unresolved_unknown`, never `external`.

| etcd, go partition | edges | unresolved_external | unresolved_unknown |
|---|---:|---:|---:|
| before | 2 | 6,989 | 0 |
| after | **2,060** | 4,886 | 37 |

Reconciled with no remainder: of 2,224 `go.etcd.io/`-prefixed sites in scanned facts, 119
are genuinely external (bbolt, gofail, protodoc, raft — separate modules sharing the domain,
not among etcd's 13); of the remaining 2,105, 2,060 became edges, 37 `unknown`, 8 dropped by
the pre-existing self-edge/testdata rules; and 2,105 − 2 pre-fix edges = 2,103, exactly the
measured `external` drop. **Precision: 0 failures** against a buildless oracle requiring
every emitted edge's target directory to exist, contain a `.go` file, and be owned by a real
in-repo `go.mod`. gin and cobra are byte-identical, so D58's Go calibration stands.

**One semantics for every Go repo.** The change first landed with the
"was this package actually scanned" check gated on `modules.len() > 1`, to protect the
single-module baseline. Measurement removed the justification: with the gate deleted, gin
and cobra are still byte-identical, and etcd is unchanged. What the gate actually protected
was seven unit fixtures that import a package they never create — an impossible repo, since
`import "example.com/app"` means that package has files. Those fixtures now create the
package they import (strengthened, not weakened), and the test that existed only to lock the
two-regime behavior is replaced by one asserting the uniform rule. The fork itself was the
defect: identical code must not resolve differently because a repo gained a second `go.mod`,
and emitting an edge to a never-scanned package invents a graph node carrying afferent
coupling with nothing behind it.

**Still open:** `report.rs`'s per-language accuracy bar prints Go's "recall 1.00 (oracle: go
list)" — measured on gin and cobra, both single-module — with no indication of the corpus it
came from. An accuracy figure is only a statement about what it was measured on, and that
should be visible to a reader running against a repo of a different shape.

## D65 — the Go S0.1 oracle was not full-coverage; measured properly, multi-module Go passes (2026-07-28)

D64 shipped Go multi-module resolution validated only against a buildless disk oracle
(target dir exists, holds a `.go` file, owned by a real `go.mod`). Running the REAL S0.1
oracle on etcd first read **precision 0.504 — a gate FAIL**, which under §8.1 escalation #1
is a kill recommendation. It was the instrument that was broken, not the resolver, in three
separate ways. Each was found by checking the oracle against the repo rather than believing
the number.

1. **`go list ./...` at the repo root lists only the ROOT module's packages.** On etcd that
   is **13 packages** against the **174** the scan sees; the entire `cache` module (18 `.go`
   files) never appeared. Every correct edge inside an unlisted module counted as a false
   positive. Fixed by running one `go list` per in-repo module and unioning — a single-module
   repo yields exactly `[root]`, so gin/cobra measurements are unchanged. A module that
   cannot be listed is now REPORTED, never skipped silently, because missing oracle coverage
   is indistinguishable from a resolver error.
2. **`XTestImports` was never joined.** Go's convention for black-box tests is an EXTERNAL
   test package (`package foo_test`), whose imports `go list` reports in a third field. The
   oracle joined only `Imports` and `TestImports`, so real edges out of etcd's
   `package backend_test` files read as false positives.
3. **The harness extracted files the shipped tool skips.** `collect_facts` had no
   generated-file filter, so it measured 2064 edges where `reprise metrics` reports 2060 —
   accuracy for a file set no user scans. It now applies the same `walk::is_generated` skip
   the assembly does, and the two now agree exactly.

Precision against the `-test` oracle, as each fix landed: **0.557 → 0.914 → 0.992**. The
resolver was never touched.

| etcd, `go list -test` oracle | value |
|---|---|
| oracle edges | 833 |
| ours (package-aggregated) | 798 |
| correct | 792 |
| **precision** | **0.992** |
| **recall** | **0.951** |
| §8.1 gate (P>=0.90, R>=0.60) | **PASS** |

The `-test` oracle is the apples-to-apples comparison because our extractor reads every file
including `_test.go` — the same reason D58 recorded Go as "`go list` (±`-test`)". Both
residual error classes are principled and stay: false negatives are generated `.pb.go` files
reprise deliberately skips (`api/authpb/auth.pb.go` opens with "Code generated by
protoc-gen-go. DO NOT EDIT."), and the remaining false positives sit in `tests/`, where
build-tag-gated files are invisible to a buildless scan by design (D44).

**Decision:** Go multi-module resolution ships on a measured gate pass, not on the disk
oracle D64 settled for. The report's Go accuracy bar now carries both regimes — single-module
(gin, cobra) and multi-module (etcd) — because a figure from one shape does not transfer to
the other, which is the whole reason these bars name their corpus.

**The general lesson, and it has now bitten twice.** The S0.2 harness simulated the memo it
gated (D59); the S0.1 harness under-covered the oracle it gated. A measurement instrument is
code, it is not exercised by the test suite, and nothing else checks it — so a number it
produces must be reconciled against the repo before it is believed, especially when it says
KILL.

## D66 — audited Python and C for the single-root bug class: both immune, but Python guessed on ambiguity (2026-07-28)

Two of the four wave-1 resolvers silently misreported in-repo dependencies as `external`:
Rust for workspace crates (D63) and Go for sibling modules (D64). Both languages declare a
module identity in a manifest, and both resolvers read exactly one of those manifests.
Python and C read no manifest at all, so the bug class plausibly could not reach them — but
"plausibly" is an argument, and this work has repeatedly shown arguments wrong. Audited by
construction.

**Neither under-matches.** A Python src-layout monorepo whose import root sits four levels
below the scan root (`projects/bar/src/bar/main.py` importing `foo.thing` from
`projects/foo/src/foo/thing.py`) resolves: 1 edge, 0 external, 0 unknown. A C project with a
separate include root (`src/main.c` doing `#include <lib/foo.h>` against `include/lib/foo.h`)
resolves likewise. Both derive their picture from the scanned file index rather than a
declared root, which is exactly why they are immune.

**But that same index-matching invites the MIRROR defect — over-matching — and Python had
it.** Given a repo with a real top-level `foo/` and a fixture copy at `tests/fixtures/foo/`,
an `import foo.thing` resolved to the FIXTURE. Roots are searched longest-first and the first
that resolved won, so the deeper root claimed the name. That is a false edge redirecting a
real dependency into fixture code, and it was reported with full confidence
(`unresolved_unknown` stayed 0). Fixture and vendored package copies are ordinary in Python
repos; flask and click simply have none, which is why D58's precision of 1.00 never saw it.

**C, facing the identical shape, already fails closed:** two `util.h` for one
`#include "util.h"` yields 0 edges and 1 `unresolved_unknown`. C was right and needed no
change, so it set the rule: which package an ambiguous import reaches depends on `sys.path`
ordering, which a buildless resolver cannot know, and "what cannot be resolved without a
build is counted, never guessed" (§ resolve doctrine, D44). Python now returns `Unknown`
when two roots resolve one import to DIFFERENT files; two roots reaching the SAME file is one
answer found twice, not ambiguity, and still resolves.

Verified no regression against the automated importlib oracle: flask 183/183/183 and click
129/129/129, both precision 1.00 / recall 1.00 — identical to D58.

**Scoreboard for the audit:** Rust under-matched (fixed, D63), Go under-matched (fixed, D64),
Python over-matched (fixed here), C was correct. All four wave-1 resolvers have now been
checked against the same question — what happens when a repo has more than one root — and
the answer is recorded rather than assumed.

## D67 — WP7's second repo: the hypothesis survives, on a different language and a coarser granularity (2026-07-28)

Coordinator's verdict on the second pre-registered WP7 run (escalation #3). D61 and D63 both
required a second repo before any ranking counted as confirmation; etcd is it, and it differs
from ripgrep on three axes — Go rather than Rust, **package-directory nodes rather than
files**, and a far larger, older codebase. Pre-registration at
`sessions/gaunt-moot-floss/wp7-etcd-prereg.md`, written before the run. **The build still
gates on none of this.**

**No pre-registered failure condition fired.** The static layer is not degenerate (796
static-only pairs over 2060 real edges, on the repo where D65 measured precision 0.992 /
recall 0.951 against a real oracle); `commits_covered` is exactly 500, not a short window;
the top of the list is neither test boilerplate nor semantically unrelated pairs. The
positive condition is met.

**The named prediction landed.** The pre-registration bet, by name, on
`etcdctl/ctlv3/command <-> etcdutl/etcdutl` as a printer-family duplication. It came out #1
at clone weight 528, 2.8x the runner-up. Verified by hand: both packages carry a COMPLETE
parallel printer family — `printer.go`, `printer_fields.go`, `printer_json.go`,
`printer_simple.go`, `printer_table.go`, `printer_protobuf.go`, identical filenames, one
copied from the other (copyright 2016 vs 2021) and since drifted substantially. Neither
package imports the other, so "statically independent" is literally true. This is the exact
shape reprise exists to catch, found by the layer comparison rather than by the clone tiers'
own ranking.

**The strongest evidence was not pre-registered, and it inverts D61's confound.** On ripgrep
the first run was polluted because cross-crate pairs were statically independent VACUOUSLY —
the resolver could not connect them at all. The Go analogue would be cross-module pairs.
Measured independently (I recomputed it rather than accepting the executor's figure):

| list | cross-module | base rate over all 15,051 possible pairs |
|---|---|---|
| extraction candidates | 68/140 = **48.6%** | 83.3% |
| dependency-removal candidates | 450/702 = **64.1%** | 83.3% |

Both lists are BELOW the base rate. Had the ranking been tracking a resolver blind spot it
would be ENRICHED in cross-boundary pairs (>= 83%); instead same-module pairs are
over-represented ~2.9x against chance. The confound that polluted the first repo is not
merely absent here — it is inverted, which is what distinguishes "this ranking tracks
structure" from "this ranking tracks what the resolver cannot see." D64's cross-module
resolution is what made that check possible at all.

**Also verified:** generated code stays out (15 `*.pb.go` excluded by glob, 3 `*.pb.gw.go` by
content marker, reconciling 1096 total `.go` files = 1078 measured + 18 excluded), and
`api/membershippb` — a package that is ONLY generated code — correctly vanishes as a node and
appears in neither list.

**Verdict: the hypothesis is not refuted, and has now been tested against pre-registered
predictions on two repositories of different languages and granularities, passing both.** It
is still not proof — two repos is two repos, and "would a maintainer actually act on this?"
stays a human judgement — so `--layers` remains off by default and gates nothing. One
side-prediction was flatly wrong and is recorded as such in the pre-registration
(`rafthttp <-> etcdserver` was predicted absent from the dependency-removal list; it appears
at static 7.00), which is the point of writing predictions down.

## D68 — Rust cross-crate resolution now has an automated oracle; and the oracle-coverage bug appears a THIRD time (2026-07-29)

D63 shipped cross-crate Rust resolution validated only by an ad-hoc check. `just s0-resolution
rust-xcrate <repo>` now measures that slice repeatably against `cargo metadata --no-deps`
(chosen over hand TOML parsing because cargo resolves `{ workspace = true }` path-dependency
inheritance for free; `--no-deps` means no registry contact, verified `--offline`). The
shipped resolver still reads `Cargo.toml` as TEXT only — the toolchain runs in the oracle,
which is exactly D-M1's allowance.

**The recurring defect, now three for three.** D59: the S0.2 harness simulated the memo it
gated. D65: `go list ./...` at the root covered only the root module. Here: a single
`cargo metadata --no-deps` at the root sees only ONE workspace, and ripgrep's `fuzz/` crate
declares its own (`# Prevent this from interfering with workspaces`) and is absent from the
root `members` list — verified by hand. It has a real `globset` path-dependency and
`fuzz_targets/fuzz_glob.rs` really does `use globset::Glob;`. Root-only metadata never saw
it, so a correct edge scored as the run's ONLY false positive. Fixed as Go's was: one
`cargo metadata` per manifest-holding directory, unioned. ripgrep went 11 -> 12 crates,
18 -> 19 declared pairs, precision 0.972 -> **1.000**.

Three separate measurement instruments have now failed the same way — each assumed one root
where the repo had several, exactly the assumption whose failure in the RESOLVERS this work
spent D63/D64/D66 fixing. The instruments deserve the same suspicion as the code they judge.

| corpus | crates | declared pairs | cross-crate edges | precision | declared-pair coverage (PROXY, not recall) |
|---|---:|---:|---:|---:|---:|
| ripgrep | 12 | 19 | 36 | **1.000** | 0.947 (18/19) |
| serde | 6 | 9 | 150 | **1.000** | 0.444 (4/9) |

Zero false positives on either corpus; §8.1 precision gate PASSES on both. Crate and pair
counts were reconciled against hand greps, and I re-ran both measurements independently.

**Coverage is NOT recall, and the harness says so in its own output.** The declared graph is
crate-level while our edges are file-level, so "how many real cross-crate edges exist" is not
derivable from it. Coverage answers only "does each declared dependency have at least one
edge", and every uncovered pair was inspected by hand rather than averaged away:

- `ripgrep -> grep-index` — a REAL resolver miss with a newly-quantified cause:
  `grep_index::Index` is referenced only through fully-qualified inline paths, never a
  `use grep_index::...;`. WP3's import extraction captures `use`/`mod`/`extern crate` only.
  This is the same root cause measured earlier on the `as`-alias gap, where 85 of 86 facade
  references turned out to be fully-qualified expression paths rather than imports. The gap
  is **fully-qualified path references**, of which alias re-exports are one symptom.
- serde's five are D44 blind spots by design, spot-verified: `serde -> serde_core` is a
  `pub use serde_core::{...}` sitting INSIDE the `crate_root!` `macro_rules!` body (confirmed
  by reading the enclosing construct), plus doc-comment/doctest-only references and one
  derive-generated dependency whose source never spells the crate name.

**D58's Rust figure is still not restated as a combined number.** The cross-crate slice now
has measured precision (1.000, two corpora); intra-crate recall remains hand-labelled at
~0.83-0.91. Merging them would require the hand-labelling protocol D58 used, extended to
cross-crate sites. The report's Rust accuracy bar already says cross-crate is oracle-checked
rather than folded into the recall figure, and that stays true.

## D69 — qualified-path extraction closes the last cross-crate gap; and a silent CLI root bug found while measuring it (2026-07-28)

Two findings. The intended change worked; the incidental one matters more.

**Qualified-path extraction (task #12).** WP3 captured `use`/`mod`/`extern crate` statements
only, so a dependency spelled solely as a fully-qualified inline path was invisible —
measured twice: 85 of 86 references through ripgrep's `grep` facade are qualified paths rather
than imports, and D68's single uncovered declared pair (`ripgrep -> grep-index`) had exactly
this cause. Extraction now also walks standalone scoped identifiers, filtered to a
snake_case-leading first segment. That filter needs no type information: Rust convention makes
crates and modules snake_case and types/variants CamelCase, and mod-tree lookup is
case-sensitive, so `Ordering::Less`, `Vec::new`, `Self::foo` and `T::method` drop out.

**Qualified-path facts contribute EDGES ONLY, never the unresolved counters.** Those counters
are per-import-STATEMENT error terms whose meaning the report depends on; every
`std::mem::swap` in a codebase would otherwise become an "external import" and destroy
`unresolved_external`. Verified: both counters are byte-identical before and after on both
corpora.

| | ripgrep before | ripgrep after | serde before | serde after |
|---|---:|---:|---:|---:|
| cross-crate precision | 1.000 (36/36) | **1.000 (42/42)** | 1.000 (150/150) | **1.000 (151/151)** |
| declared-pair coverage | 0.947 | **1.000 (19/19)** | 0.444 | 0.556 |
| edges (whole repo) | 228 | 235 | 293 | 294 |
| unresolved_external | 456 | **456** | 355 | **355** |
| unresolved_unknown | 139 | **139** | 265 | **265** |

**Cross-crate recall is now a real number, not the coverage proxy (task #13).** The proxy could
only ask "does each declared pair have an edge", because the declared graph is crate-level. The
denominator is now enumerated from source independently of the resolver: every
`use <ident>::` statement whose leading ident names a DIFFERENT in-repo crate. That is genuine
ground truth and not a second resolver — it never decides WHICH file the import reaches, only
that the dependency exists. Line comments are stripped; `macro_rules!` bodies stay in the
denominator and are invisible by design (D44), so the figure is a FLOOR.

**ripgrep 1.000 (18/18); serde 0.938 (150/160)**, and every serde miss is attributable rather
than averaged away: 8 are `test_suite/tests/*.rs`, which `rust_resolve`'s own module doc
already documents as not being crate roots (it even predicts serde's case), 1 is `serde/build.rs`
(a build script is its own compilation unit), and 1 is the `serde -> serde_core` `pub use`
sitting inside the `crate_root!` macro body. No unexplained resolver error. The report's Rust
bar now states both regimes: intra-crate hand-labelled, cross-crate oracle-measured.

**The incidental finding: `reprise metrics` was silently wrong for a multi-segment relative
root.** `rust_resolve::has_manifest` checks `root.join(dir)`, which is correct when `dir` is
absolute (join replaces) or root-relative — and wrong when the root is a nested relative path,
because the file paths already carry that prefix and it is applied twice
(`benches/corpus/serde/benches/corpus/serde/...`). No manifest is found, every crate root
collapses into one, and the numbers come out badly wrong **with no error whatsoever**:
`benches/corpus/serde` reported **31 edges where the absolute path reported 293**. An absolute
root and a bare `.` both work by accident, which is why every measurement recorded in this log
is unaffected — they all used one or the other, checked. The CLI now canonicalizes the root, so
two spellings of one directory cannot disagree, guarded by an end-to-end test that runs both
spellings and compares every partition's counters.

This is the class of bug this whole effort keeps surfacing: not a crash, not a wrong-looking
number, but a **plausible** number that is wrong, produced by an assumption nobody stated. It
was found only because a measurement was run twice by different paths.

## D70 — the memory gate reads residency instead of predicting it; the estimator is deleted (2026-08-04)

Gate 2 decided whether to spill by **estimating** the scan's resident bytes from unit and token
counts through a pinned phase-max model. That model is deleted. The gate now reads
`/proc/self/status` and compares the reading to the budget's hysteresis point, through one rule
(`memory::over_budget`) shared with `scan()`'s per-wave spill guard.

**The measurement that killed it.** Re-measured on the shipping release binary (jemalloc) with
the gate forced off, across eight corpora, using reprise's own `memory_estimated_bytes` /
`memory_peak_bytes` rather than an external harness:

| corpus | lang | tokens | est MB | act MB | est/act |
|---|---|---:|---:|---:|---:|
| flask | py | 52,238 | 31.2 | 84.7 | 0.369 |
| cobra | go | 58,477 | 32.5 | 178.6 | **0.182** |
| click | py | 75,426 | 44.1 | 95.4 | 0.463 |
| gin | go | 92,819 | 52.4 | 212.3 | 0.247 |
| serde | rs | 101,778 | 58.3 | 166.1 | 0.351 |
| ripgrep | rs | 118,155 | 69.5 | 214.5 | 0.324 |
| curl | c | 734,417 | 405.3 | 419.5 | 0.966 |
| redis | c | 1,112,830 | 618.2 | 783.5 | 0.789 |

It **under-predicted on every one**, and `TRIP_FRACTION`'s 15% hysteresis covered the gap on
only one (curl). The code asserted the opposite: `memory.rs` claimed the estimate landed "+0.8%
(fs) / +11.7% (net) **over** measured resident peak — conservative by construction". That was
calibrated on three corpora and does not generalize.

**Why it could not be re-fit.** The error **flips sign with scale**: this population
under-predicts, while at `drivers/` the same model over-predicted 26 GB against 9.2 GB actual.
No single per-node constant set is both 5x low on cobra and 2.8x high on drivers, so any
coefficient chosen to fix one end moves the error to the other — which is what `free-yoga`
already recorded from the opposite direction. A fixed floor does not rescue it either: fitting
`act = 103.9 MB + 1.009 x est` leaves -26%..+60% per-corpus error, and two corpora with token
masses 12% apart (cobra 58,477, flask 52,238) differ **2.1x** in actual peak — the model's only
inputs cannot separate them. There is a real per-language component the model has no term for
(bytes/token: C 571-704, py 1,265-1,621, rs 1,632-1,816, go 2,287-3,055 — 5.3x between
languages, 1.11-1.34x within), but language and corpus size are aliased in this population (C
appears only at the large end, Go only at the small), so that is a lead, not a fitted term.

**Why it mattered.** Under-prediction is the dangerous direction — the gate stays shut when it
must open. In a 2 GiB cgroup the budget resolves to 1 GiB and the gate trips at 850 MB
*estimated*; at these ratios actual peak is well past 1 GiB, so the cgroup kills the scan before
the gate that exists to prevent exactly that ever opens. `memory.rs` names the containerised-CI
case as "exactly where `reprise check` runs".

**Why the deletion is small rather than a rewrite.** The reading was already the real decision.
`scan()`'s per-wave guard spilled on measured RSS, and then **overwrote the model's verdict**
with what actually happened (`gate.over = spill.spilling`). The estimator ran after extraction,
steering nothing, and its one remaining consumer — the resident-out `corpus_units_from` path —
has no shipping caller. Deleted with it: `estimate_bytes` and five calibration constants
(`PER_TOKEN_TREE_BYTES`, `PER_TOKEN_EXTRACT_BYTES`, `PER_FANOUT_TOKEN_INDEX_BYTES`,
`VARIANT_INFLATION`, `REPDATA_PER_UNIT_BYTES`) and the `memory_estimated_bytes` stat.
`TRIP_FRACTION` stays — the measured path uses it. `rawmemo.rs` keeps a 234 B/token weight as
`LRU_WEIGHT_PER_TOKEN_BYTES`, renamed and documented for what it is: relative eviction
accounting, where a constant-factor error only rescales the cache uniformly, never compared to
an absolute budget.

**What the old test could not have caught.** `estimator_tracks_measured_peaks_on_the_calibration_corpora`
asserted "never under-predicts" against hardcoded fs/net figures — **the two corpora the
constants were fit to**. A calibration-set tautology. Its replacements assert a property a model
cannot fake: the gate's decision must move when the process actually allocates 512 MiB, with no
change to corpus or config. Those live in their own integration binary, because both RSS and
`REPRISE_MEMORY_FORCE_GATE` are process-global and the neighbouring scan tests perturbed each —
observed, not anticipated.

**Identity.** Verified on both axes. Before-vs-after across all eight corpora (3,150 groups):
byte-identical with `memory_*`/timing stripped. Resident-vs-forced-spill on the new binary
(click, serde, ripgrep, redis — redis genuinely spilling 16,600 trees into a 170 MB pack):
byte-identical. P2 holds — the gate changes performance, never output, which is what makes a
reactive, non-deterministic decision admissible: identity constrains the paths, not the timing.

**The cost, stated.** The gate decision is no longer reproducible per (corpus, config, budget);
a scan near the trip point may spill on one run and not the next. `memory.rs` previously
declared that determinism a contract ("**must not** feed the gate decision"). That contract was
already false on the shipping path, where the per-wave guard's RSS-driven answer overwrote the
model's. `force_gate` pins the path for anyone who needs one.

## D71 — `reprise:accept-drift` waives the duplication gates too, not only inconsistent-update (2026-09-09)

**The report.** A deliberate duplication could not be landed. The pragma set had two levers and
neither fit: `reprise:ignore` drops the unit from the corpus outright — so those copies can never be
checked against each other again — and `reprise:accept-drift` was scoped to `inconsistent-update`
alone (D41), which does nothing for the `new` and `worsened` findings a fresh duplicate actually
fires. The only way to land intentional duplication was to go blind to it.

**Measured before changed.** The reported cause — "exclusion comments are read from HEAD, not from
the new code" — was false. `check` scans the INDEX (D52), and a pragma introduced in the same change
IS read: `reprise:ignore` written alongside a new duplicate suppresses both `new` and `worsened`
(measured; now pinned by `ignore_in_the_same_change_suppresses_the_finding_entirely`). The existing
`accept_drift_pragma_demotes_iu_to_info` test placed its pragma before the baseline commit, which is
where the HEAD-only impression came from — nothing covered a pragma introduced *with* the
duplication. Two real constraints hid behind that story: the `new`/`worsened` paths consulted **no
pragma at all**, and a pragma left unstaged is invisible — by design, since `check` judges the
prospective commit and not the checkout (`a_pragma_that_is_only_in_the_working_tree_does_not_waive_
the_gate`).

**Decision.** `accept_drift` now gates `new` and `worsened` on the rule IU already used: the finding
is demoted to info when **every touched member** carries the pragma. Requiring every member of the
group was rejected — it forces edits to untouched pre-existing copies merely to add one, and those
edits then make them touched. A separate `reprise:accept-duplicate` marker was rejected as
vocabulary growth for what is one idea: "this divergence is reviewed."

**The trade accepted.** One marker now carries two waivers, so a unit marked to permit a deliberate
copy also stops IU on that unit from failing. That is a genuine loss of precision, taken because the
alternative on offer was `reprise:ignore`, which loses strictly more: an ignored unit is not merely
un-gated, it is un-indexed and cannot be a member of anyone's group. Under `accept-drift` the copies
stay fully covered and every finding still REPORTS as info, so `scan` and `check` both keep showing
them. If field use turns up people who want the duplication waived while IU still gates, that split
is what would justify a second marker.

## D72 — inline-assisted groups score source-present text only (2026-11-28)

**The finding.** Three reviewers hand-labelled 604 findings on two repos (reprise self-scan,
ctxloom). Of the 65 labelled `inline-assisted` groups, 1 was strong, 31 marginal, 33 incidental.
The incidental ones were thin callers matched on a helper body both had spliced: ctxloom g1 was
370 tokens / value 1850, of which 23 tokens were the callers' own (93% the same callee). The text
a shared helper contributes exists **once** in the source, yet it was counted as matched on both
sides — in `token_count`, in `value`, and in the divergence denominator, which it diluted.
`max_callee_tokens` bounds one callee's size, not how much of a match it supplies, so it never
caught this.

**Decision.** Spliced text may help two members *align*, but contributes nothing to a group's
size, value or similarity:
- The inliner tags every spliced callee node with its origin (`tree::SPLICED_BIT` on `span.0`,
  carrying the callee unit; arguments substituted for parameters keep caller spans and stay
  caller-own). No new `NormNode` field, so the 64-byte pin holds; spans never enter the merkle hash.
- `au::anti_unify` splits aligned nodes by origin (`au::OriginCounts`) and reports
  `source_divergence`: caller-own hole mass over a basis without the nodes spliced on both sides.
- An inline pair is accepted only if the larger side's distinct caller-own aligned tokens reach
  `[inline] min_caller_tokens` (default the unit floor) and its `source_divergence` is within
  `max_divergence`. The **larger** side, so detection is kept: a thin caller of a helper still
  matches a copy with the body written out, which is all caller-own
  (`written_out_vs_thin_helper_call_still_groups`). A min-side rule loses exactly that case.
- `token_count` of an inline-assisted group **is** its source-present token count (no parallel
  field); `value` is scaled by the caller-own share (`group::caller_value_tokens`); `divergence`
  is the source-present divergence, so the reported similarity is too.

**Measured** (labels matched by member set, `out-inline-accounting/` phase-1 artifacts, then
reproduced byte-identically by the landed code): 0 strong lost; 32 of 33 labelled incidental and
19 of 31 labelled marginal `inline-assisted` groups no longer reported as such; the surviving
strong g2 (`reassign_stmts`) reports 295 source-present tokens instead of 398. Strong share in
the top 20% by value: reprise 14/24 → 17/22, ctxloom-other 20/52 → 35/43. Inline groups 53 → 7
(ctxloom), 12 → 6 (reprise). bench-mutations unchanged in every class, including
`t4-inline-helper` 2/2 and `t4-mutual-recursion` 2/2.

**Rejected.** Dropping inline groups whose members already group without inlining (yield 1); an
"uninlined base divergence" gate (kills the Type-3-behind-a-helper case the tier exists for);
a min-side caller floor (same).

**Limits.** A caller-own node at a byte offset of 2 GiB or more would read as spliced. The
rendered template still shows the callee's text where both sides spliced it.

## D73 — `internal-repeat` needs a real repetition: a per-rep floor and no single-statement literal tables (2026-11-28)

**The finding.** All 21 labelled `internal-repeat` findings (reprise 8, ctxloom 13) were
incidental — 0 strong, 0 marginal. Their per-rep templates were 8–24 tokens; twelve differed
only in literal values (zip-header `out.extend(N.to_le_bytes())`, `project.write(path, text)`
fixtures). They passed because the extraction floor `template_tokens * count >= min_seq_tokens`
bounds a run's *total* mass, so three 10-token one-liners clear it. Nothing counted the tier's
yield, and bench-mutations has no planted internal-repeat case — the bag-layer pattern.

**Decision.** At report assembly (after the cache; the fold, which canonicalizes unrolled loops
for t3-unroll, is untouched) drop a finding when
`template_tokens < [thresholds] repeat_min_template_tokens` (15), or when
the run is one statement per rep whose reps differ only in literal values
(`litdom::LiteralDominance::literal_only`) and `[report] literal_table_repeats = "drop"` (the
default; `"report"` keeps the literal table as a substantial finding, `"micro"` keeps it at
`Prominence::Micro`). The literal-table clause is limited to
`period == 1` because the tier's canonical true positive — an unrolled loop body — is literal-only
too (`state[0]`/`[1]`/`[2]`); "require non-literal variance" alone loses it. Kept and bucketed
literals are compared together, since `MaskedAll` equates them. Both are counted
(`stats.internal_repeats_below_rep_floor`, `stats.internal_repeats_literal_table`; the latter in
every `literal_table_repeats` mode). The mode is an enum, not a boolean, so that keeping a literal
table at micro weight is expressible. The cached
`InternalRepeat` gains `period` and `dominance`, hence `EXTRACTION_VERSION` 10 — not 7: the
measurement prototype of this change had already written caches at 7, 8 and 9 into both labelled
corpora, and a scan at 7 read those entries (85 of 96 self-scan files hit).

**Measured** (`out-internal-repeat/` phase-1, reproduced exactly by the landed code): 20 of 21
labelled findings dropped, all incidental; survivor reprise g124 (24 tokens/rep, varying locals)
is structurally the w9 true positive. Reference true positives kept: `w9_ripgrep_cpufeatures`,
m4a S44, phase2's unrolled loop. Self-scan drops 7 main + 13 test findings (stats 20 / 0);
ctxloom 13 main + 170 test (162 / 21). No group of any other tier changes. bench-mutations
identical in every class. Floors of 20+ lose w9 and S44 (18 tokens/rep).

**`litdom::group_divergence`.** The same census across a group's members gives a literal
divergence D = varying literals ÷ tokens. Literal *share* is not a signal (match tables sit at
0.00–0.10 like everything else); D is a thin one — `D >= 0.07` on any tier loses strong
ctxloom-other g2, `D >= 0.08` drops 22 groups with 0 strong. It lands as a measure, not a gate:
any group-level use must be measured as a marginal cut behind the other gates, not standalone.

**Not addressed.** A real one-statement logic repeat differing only in a literal
(`retry(op, 3); retry(op, 5); retry(op, 9)`) would be dropped; the labels hold no example.

**Recall gate.** bench-mutations' `ir-unrolled-table` class (`benches/mutations/repeats/`,
`internal_repeat_recall_is_100_percent`) plants three unrolled table loops (Rust, Python, Go;
18, 26 and 21 tokens per repetition, literal-index variance, multi-statement) and requires each
to report. A per-rep floor of 19 loses the Rust case; 27 loses all three. On the historical
normalizer the Go case extracts no repeat at all; that gap is pinned.

## D74 — Rust macro invocations already keep their identity; no frontend change (2026-11-28)

**The claim.** Phase-1 measurement of small near groups concluded that the Rust frontend lowers
every `macro_invocation` to one opaque token, dropping its name and arguments, so `code!(…)`
aligns with `panic!(…)`/`vec![…]` hole-free and ctxloom's `Diagnostic::code` tables (g208, g228,
g426, g496, g561, all incidental) match on macro erasure. A fix — keep the name, give the token
tree a content identity — was planned with an `EXTRACTION_VERSION` bump.

**Measured: false.** The IR (and historical) Rust lowering is `NativeStmt[macro_invocation]
(Var <name>) (NativeStmt[token_tree] <leaves…>)`: the name and every named token-tree leaf
(identifiers, literals, nested token trees) are kept, unexpanded (D44). Anti-unifying the phase-1
experiment's two functions (`code!` ×4 vs `panic!`/`vec!`/`format!`/`todo!`) gives **9 holes,
divergence 0.105** — every hole is macro content, and the pair lands in `weak-similarity` over
the hole budget, not in a group. The misreading came from `au::render_template`: it prints any
labelled node by its label and returns, so a `NativeStmt` renders as its tag (`macro_invocation`,
`match_pattern`, `struct_pattern`) with its whole subtree — holes included — hidden.

**Why the `Diagnostic::code` tables match.** The same macro with differing string arguments:
ctxloom g208 is `code!("approval-expired")` … vs `code!("output")` …. That is literal bucketing
(spec §5.2.5), measured by D73's `litdom::group_divergence`, not macro identity. Hashing argument
text would undo literal normalization for macros alone.

**Decision.** No frontend change and no version bump for macros. `tests/macro_identity.rs` pins the
behaviour (different macros and different non-literal arguments make holes; identical invocations
and literal-only differences align hole-free). C preprocessor macros used as calls parse as
`call_expression` and lower as ordinary calls; Go and Python have no macros. The template
renderer shows `NativeStmt` subtrees (D76), so a macro's name and arguments are visible in a
finding's template.

## D75 — one `Prominence` classification; unreplicated small near groups are micro (2026-11-28)

**The finding.** Of the 264 labelled `near-normalized` groups (39 strong / 205 marginal / 20
incidental), 165 are under 60 tokens: 4 strong / 144 marginal / 17 incidental. No computable signal
separated "small but meaningful" from "small and shrug-worthy" cleanly — callee rarity,
shared-subtree df, hole structure, literal fraction and Seam C boilerplate were all flat or
inverted on these labels (`out-near-small/signal-distributions.txt`). One cheap structural signal
did: **replication**, at least 3 members spanning at least 2 files — the reviewers' own stated
reason ("five places build…"). Deleting small groups instead was measured and rejected: it breaks
the mutation-recall gate (t1-comments rust/seed3 lost, t3-unroll 0/2).

**Decision.** `report::Group` carries `prominence: Prominence { Substantial, Micro }` (serialized
lowercase; an enum, not a flag, so later categories extend it). `group::prominence` is the one
classifier, run once at assembly: an `exact-region` below `[report] micro_region_tokens` (60) — the
existing micro notion, until now only a stats count — and a `near-normalized` group below
`[report] micro_near_tokens` (60) that is not replicated (`micro_near_replicas`, 3, across ≥ 2
files) are micro. Every consumer reads the field: `rank` sorts micro below every substantial group,
`check` skips micro groups (as it already skipped micro regions), SARIF emits them at level `note`,
and the summary prints `tier: N substantial of M` from `stats.micro_by_tier`, which replaces
`stats.regions_substantial`. Micro groups are never dropped.

**Measured on the labels** (landed code, after D72/D73): 151 near groups demoted — 134 marginal,
16 incidental, 1 strong (reprise g127, a trait default method equal to a free fn in the same file,
the one accepted loss: indistinguishable from the 122 small marginal pairs on every signal, so the
rules that keep it are fitted to its own value). The other 3 strong small groups (g77, ctxloom g27,
g85) stay substantial. Strong share in the top 20% of the labelled ctxloom-near slice 22/44 →
25/44; ctxloom main top-200 strong 93 → 100. Folding exact-region micro into the same rank rule
changes no labelled group's prominence (every labelled region is ≥ 60 tokens) and leaves the
ctxloom ranking identical through the top 200; on the self-scan top-100 strong goes 25 → 26 against
near-only demotion. bench-mutations unchanged in every class (demotion keeps groups).

**Policy change accepted.** A new small, unreplicated near clone introduced in a PR no longer fails
`check`, mirroring micro regions. `micro_near_tokens = 0` restores the old order and gate.

**Limits.** The constants come from two Rust corpora; Go, Python and C unit sizes differ and are
unmeasured. `inline-assisted` is never micro: it is scored on source-present tokens (D72), and
extending the line to it needs its own measurement.

## D76 — The template shows every compared position (2026-11-28)

**The defect.** `au::render_template` printed a labelled node by its label and returned, so a
labelled node with a subtree — `NativeStmt[macro_invocation]`, `match_pattern`, `struct_pattern`,
`scoped_identifier`, `generic_function` — rendered as its tag, and every hole inside it vanished
from the template. It misled two reviewers into concluding that macros lose their arguments (D74).
On ctxloom (328f9f3), 441 of 535 templated groups had at least one hole that the template did
not render.

**Decision.** A labelled node with children renders as `label(child, child)`, recursively, so every
compared position, holes included, appears: `macro_invocation(format, token_tree(STR, v0, ⟨h1⟩))`.
A leaf still renders as its label alone. Presentation only. The group fingerprint is the merkle
hash of the template tree, never of this string. A full ctxloom scan before and after differs in
527 `template` strings and nothing else (members, tiers, fingerprints, values, stats).
`tests/template_render.rs` pins it.

## D77 — Caches are bounded: generation directories, and an LRU base-state set (2026-11-28)

**The defect.** Nothing ever deleted a cache file. `.reprise/cache/` entries are named by a hash
that folds `EXTRACTION_VERSION`, so after a bump the old entries can never hit again, but they
stay: 2.6 GB of them had to be deleted by hand. `.reprise/base-state/` gains one snapshot per
(base commit, config) that `check` sees: 707 files, 4.2 GB, in one checkout.

**Per-file cache: generation directories.** Entries live in `.reprise/cache/g<16 hex>/`, where
the generation is the xxh3-64 of the version legs alone (`cache::VersionLegs`: extraction version,
fingerprint scheme, crate version, grammar versions, IR scheme; the same legs `check`'s base-state
key folds, now one struct). At the start of every scan with the cache enabled,
`cache::evict_stale` deletes every other generation directory and every flat
`<32 hex>.bin`/`.tmp` file from the old layout, and nothing else: only names reprise writes,
symlinks never followed, every failure ignored. Counted in `stats.cache_evicted_entries` and
`stats.cache_evicted_bytes`. A file name cannot reveal which version wrote it, so a generation
directory is the only way to know what is stale without reading every entry. Config legs
(normalizer, keep-list, thresholds) stay in the entry key, not the generation, so an `ir` and a
`historical` scan of one repo share the cache and do not evict each other.

**Base state: least recently used, by count.** `check` keeps at most `[cache] base_state_entries`
(default 8) snapshots, by mtime, which a cache hit refreshes; the rest are deleted whenever it
writes a new one. `0` keeps none. A count rather than a size or an age: the working set is a
handful of base commits (the merge-base, a pinned ref, a few PR bases); a snapshot's size scales
with the repository (an estimated 6 MB each in that checkout: 4.2 GB over 707 files), so a count bounds disk at a
predictable multiple of one snapshot; and an age bound lets a burst of checks grow without limit.

**Measured** (`out-polish/item5-eviction-measure.txt`, a copy of `src/` and `crates/` at
327e303, 109 files): the old flat layout holds 109 entries (15.4 MB). A scan by this build
evicts all 109 (15,517,493 bytes) and writes generation `g1935f29f3ee80e69`. A warm rescan hits
109 of 109 and evicts nothing. A build with `EXTRACTION_VERSION` 11 evicts those 109 and writes
`gc34546d2a7cee5ad`; only the live generation is ever on disk.

**Limits.** Two reprise versions scanning one repo alternately evict each other's generation:
every scan is then cold, never wrong. Within one generation, entries for file contents that no
longer exist (edited files) still accumulate until the next version bump. The switch to
generation directories itself costs one cold scan.

## D78 — Test routing by unit role; only all-test-body findings are test-only (2026-11-28)

**The finding** (`out-design-test-routing/design.md`, measured at 327e303). The old rule had one
bit, `is_test`, and two defects. Rust treated any attribute whose text contained `test` as a test
marker, so `#[cfg_attr(test, mutants::skip)]` (73 attributes in ctxloom) and
`#[cfg(feature = "test-support")]` sent production fns to the test section. And a testy path made
every unit in it a test, so reprise's `tests/` helpers (`scan_with`, `family_member`, `git`) were
filed with arrange-act-assert repetition. A duplicated test body is expected; a duplicated helper
or fixture is the same missing-helper refactor a production clone asks for.

**Decision.** `testrole::UnitRole { Production, TestSupport, TestBody }` (serialized kebab-case)
replaces `is_test` on `Unit`, `RawUnit`, `IrUnit` and `UnitWire`, and is reported as
`members[].role`. A finding is test-only (`testrole::is_test_finding`) when **every** member is a
`TestBody`; there is no config key for the rule. Rust (`frontend/rust.rs::unit_role`): a body is a
fn with an outer attribute whose path ends in `test`, `bench`, `rstest` or `test_case`; support is
any other fn in a testy directory, a `*.test.rs`/`tests.rs` file, or under an enclosing
`cfg(..test..)` (outside `not(..)`) or a file-level `#![cfg(test)]`. The name plays no part. The
Rust/Python/Go historical profiles delegate to the frontends, deleting three duplicated
classifiers. Other languages map their existing predicate to `TestBody`, so their routing is
unchanged; their body/support split is per-language follow-up work with no labels to measure it.
`check` rebuilds an inconsistent-update member with the role the base scan stored in the
base-state snapshot (`BaselineMember::role`), not a guessed `Production`.
`stats.unit_roles { production, test_support, test_body }` replaces `stats.test_units`.
`EXTRACTION_VERSION` 10 → 11 (the role is cached).

**Measured** (`out-precision-2/u1-eval.txt`, capped scans of the baseline tree and ctxloom
328f9f3 against release/0.8 at 58fc4b4): **0 of 604 labelled groups change** section, tier or
prominence. Unlabelled: self-scan main 293 → 323 (the `tests/` helpers), test section 160 → 130,
api 15 → 18; ctxloom main 1577 → 1592 (5 of them production fns rescued from the `cfg_attr`
misfire), test 2011 → 1996, api 566 → 569. Roles: reprise 1057 / 154 / 504, ctxloom
6458 / 5526 / 6609 (production / support / body). The routing rule was chosen over routing all
test code (`context`), which would move 54 labelled strong helper groups out of main.
bench-mutations unchanged in every class.

**Limits.** A `#[cfg(test)] mod fakes;` declared in another file under no naming convention is
classified `Production` (about 15 such mods in ctxloom, estimate by grep). Its routing is
unaffected (support and production both stay in main); only the label is wrong. Fixing it needs a
cross-file pass, which per-file extraction caching rules out.

## D79 — Config modes are enums; `[cache] mode` replaces a bool (2026-11-28)

**The rule.** A concept that may grow beyond two values (a mode, a policy, a classification) is
an enum, never a bool chosen because two values exist today, and never a string checked against a
hand-kept list. Four keys were strings validated by `config::validate_enum` or
`matchtree::validate_retriever`, and one was a bool.

**Decision.** Serde enums, rejected at parse with the bad value named:
`[tests] mode: TestsMode { Normal, Separate (default), Exclude }`,
`[report] sarif_fingerprint: SarifFingerprint { Structural (default), Line }`,
`[memory] force_gate: ForceGate { Auto (default), Always, Never }` (the
`REPRISE_MEMORY_FORCE_GATE` env var parses to the same enum), and
`[retrieval] retriever: RetrieverKind { Landmark }` — the accepted set was the static
`KNOWN_RETRIEVERS = ["landmark"]`, so the enum is exactly it; a retriever that ships becomes a
variant. `[cache] enabled: bool` becomes `[cache] mode: CacheMode { PerFile (default), Off }`
(kebab-case: `per-file`, `off`), because other caching methods are plausible. `off` disables
the per-file cache and `check`'s base-state snapshots, as `enabled = false` did.
`validate_enum`, `validate_retriever` and `KNOWN_RETRIEVERS` are deleted. Lowercase or
kebab-case strings in `reprise.toml` are unchanged, so no shipped config changes (this repo's
`reprise.toml` sets none of these keys). `[report] fail_on` stays a string: its values are the
tier names plus `none`, parsed by `Tier::parse_fail_on`, not a hand-kept list.

**Measured.** Behavior-neutral by construction (same accepted sets, same defaults):
`out-precision-2/u2-bench-mutations.txt` matches unit 1's run in every class. Unknown keys are
still ignored, so a leftover `[cache] enabled = false` is silently a no-op (pre-release: no
migration).

## D80 — Operator tokens inside a Rust macro's token tree are kept (2026-11-28)

**The defect.** Reproduced on release/0.8 (58fc4b4): two fns identical except
`assert!(entry.is_registered(name, cfg.scope()))` vs `assert!(!entry.is_registered(..))` grouped
as `exact-normalized`, divergence 0.0. D74 showed a macro keeps its name and its token tree's
*named* leaves. The cause is the unnamed ones: both normalizers walk a token tree's named children
only (the IR's `native()` via `lower_stmts`; the historical `convert` keeps anonymous tokens only
under `keep_anon_parent` kinds, which did not include `token_tree`). Every operator in a macro
argument is anonymous, so all were lost. `tests/macro_identity.rs::macro_operators_reach_the_fingerprint`
was red for all ten pairs on both normalizers: `!`, `+`/`-`, `==`/`!=`, `<`/`>`, `<=`/`>=`,
`&&`/`||`, `&`, `*`, `?`, `&`/`|`.

**Decision.** `frontend::rust::token_tree_keeps` is the one allowlist of Rust operator tokens
(unary, arithmetic, bitwise, logical, comparison, assignment and compound assignment, `..`/`..=`).
The IR lowers `token_tree` in a Rust residue arm (`lower_token_tree`): named children as before,
then each allowlisted token as a leaf whose kind is its text, in source order, under the same
`NativeStmt[token_tree]` node. The historical path reaches the same predicate through
`LanguageProfile::keep_anon(parent_kind, token)`, which replaces `keep_anon_parent`. Macros stay
unexpanded (D44). `EXTRACTION_VERSION` stays at this branch's 11.

**Why an allowlist, not "every token but delimiters".** Measured both (`out-precision-2`,
cold capped scans against unit 1's build). Keeping every token but delimiters, `,` and `;` also kept `.`,
`::` and `:`, which inflated ctxloom's token total 5.2% (1,356,323 → 1,426,443), lifted 231 units
over the size floor and added 331 test-section groups (1996 → 2327), mostly micro
`exact-region` runs in assertion-heavy tests: a token-count shift, not a precision fix
(`u3a-denylist-stats.txt`; dropping `.` and `::` too, `u3a-nodot-eval-vs-u1.txt`, already cut
it to +65). The operator allowlist moves the total 1.2% (→ 1,372,685) and the test section
1996 → 2046, main 1592 → 1603 (`u3a-eval-vs-u1.txt`).

**Measured on the labels** (`u3a-eval-vs-u1.txt`): **no strong group changes**; 6 of 604 move.
ctxloom-other g363 (`output_reports_containing`/`_not_containing`) and g776
(`recorded_input`/`recorded_input_lacks`), both marginal and labelled "deliberate
positive/negative twins", leave `exact-normalized` for micro `near-normalized`: the defect itself.
ctxloom-near g52 (incidental, fp) drops out. Marginal ctxloom-near g334 micro → substantial, g424
near → micro exact-region, ctxloom-other g124 dropped → micro near. The reprise slice is
unchanged. bench-mutations unchanged in every class. The pinned characterization fixtures move
only where `=` appears in a named macro argument (`format!("{sign}", sign = sign(x))`), and
`tests/fixtures/cache_compat/fileunits_v11.bin` is the recaptured cache blob for this branch's
version.

**Limits.** Keywords inside a token tree (`as`, `if`, `mut`, `move`) are still dropped: a macro
argument `x as u8` matches `x`. Unmeasured; extend the allowlist with labels if it bites.

## D81 — An inconsistent-update finding carries its group's prominence (2026-11-28)

**The defect.** `check` built every inconsistent-update finding as `Prominence::Substantial` and
gated it on tier alone, so a drifted micro group failed `check`, contradicting D75 ("micro never
gates"). `tests/check_baseline.rs::inconsistent_update_on_a_micro_group_is_micro_and_does_not_fail`
was red on this branch before the fix (a micro `near-normalized` pair, one member edited: the IU
finding came back `Substantial` and failing; `out-precision-2/u3b-red.txt`).

**Decision.** The base-state snapshot stores each group's prominence (`BaselineEntry::prominence`,
from the base scan). The IU finding takes it, and a micro one does not fail. The base group, not
the current one, is the IU's subject: the current group may have dissolved, which is often the
point of the drift. Region IU still never gates (D39). The snapshot key folds the extraction
version, so snapshots from before this field are never read.

**Measured.** No scan output changes (check-only). bench-mutations unchanged
(`u3b-bench-mutations.txt`). This matters more after D82, which adds micro `exact-normalized`
groups to the IU-tracked tiers.

## D82 — Micro-exact: below-floor exact duplicates are micro `exact-normalized` groups (2026-11-28)

**The finding** (`out-micro-exact-eval/verdict.md`, 90 labels on ctxloom 328f9f3 and the
reprise baseline tree). Units below the unit floor (33 on the IR path) enter no tier, so a small
helper copied across a module or crate boundary, often while a shareable original exists, is
never reported. D75's micro prominence only re-ranks groups that already exist. An earlier
prototype (75d3edb) reported them in their own tier and section; no token floor alone reached
0.70 strong-or-marginal. A feature gate did, on held-out data: G1 ∨ G2 below, 0.75 on a
24-group holdout, no labelled strong group lost. External-name and subtree IDF ranking did not
beat the existing `value` and is not used.

**Decision.** `group::build_exact_groups` runs a second `(lang, fingerprint)` bucket pass over
plain units with `micro_exact_min_tokens <= tokens < floor` and emits the admitted groups as
`exact-normalized`. `group::prominence` (now given the whole `Config`) classifies an
`exact-normalized` group below the floor as micro, so they rank last, never gate `check`
(including inconsistent updates of them, D81), and are SARIF `note`. No new tier, section or
report field. Admission (`micro_exact_admits`): distinct node kinds ≥ `micro_exact_min_kinds`
(8; a native node's tag counts as a kind) AND (copies in ≥ 2 files with ≥ 2 distinct external
names, OR bucketed literals ≤ `micro_exact_max_literal_buckets` (0)). `micro_exact_min_tokens`
(15) bounds the bucket pass; `0` disables it. Containment suppression is the same mechanism:
main groups are checked against main groups only (unchanged), micro groups against main and
micro together, so a micro copy nested in a reported unit is not reported and can never
suppress a main group. The features (`group::ExactFeatures`) come from one tree walk, carried by
the fused digest over the memory gate (`UnitDigest::exact_features`, pinned by
`tests/digest_oracle.rs`). Digests are per-scan and never cached, so this needs no
`EXTRACTION_VERSION` bump. Micro-exact groups count in the duplication ratios like every other
micro group. Rejected buckets: `stats.micro_exact_rejected`.

**Measured** (cold capped scans, against D80's build; `out-precision-2/u4-eval-vs-u3a.txt`,
`u4-tier-diff.txt`, `u4-micro-eval.txt`):
- **0 of 604 dogfood labels change.** Substantial counts are identical in every section. No group
  is removed except 12 ctxloom micro `exact-region` runs between the same units, now subsumed by
  the micro-exact group over them (`sequence_regions_subsumed` 597 → 609).
- Added: reprise 11 (8 main, 3 test section), ctxloom 130 (128 main, 2 test). Rejected
  buckets: 24 and 81. Duplicated-token share 13.14% → 13.39% (reprise), 5.73% → 6.06% (ctxloom).
- On the evaluator's 90 labels, matched by member set: 42 land, 0.81 strong-or-marginal,
  0.17 strong. Holdout: 24 of 24 land, 0.75 / 0.12; stratified: 18 of 66 land, 0.89 / 0.22. All
  7 labelled strong groups land. The landed gate differs from the evaluator's feature gate on 2
  labels: ctxloom m103 (marginal) lands with 8 kinds where the evaluator counted 7 (D80's kept
  operator), and reprise m15 (incidental) lands with 3 of its 4 members (the fourth's
  fingerprint moved with D80).
- bench-mutations unchanged in every class (`u4-bench-mutations.txt`).

**Limits.** The gate was fitted on one reviewer's labels from two Rust corpora; the holdout is
24 groups. Go, Python and C unit sizes differ and are unmeasured, and the pass is on for every
language. Strong-only precision is low (about 1 in 8): this surfaces candidates at micro
weight, it does not assert them.

## D83 — IR's near-tier divergence runs ≈7% above historical's; contracts are re-pinned, the gate is not (2026-11-28)

**The finding** (the 2026-11-28 parity-gap investigation; session scratch `out-parity-gap/`,
`probe1.txt`, `probe-tree*.txt`, `eval-base.txt`, `eval-d21.txt`). Three `tests/phase2.rs`
contracts passed only on the historical normalizer. The near-normalized gate
(`thresholds.max_divergence` 0.18) measures hole mass against the template size, and the IR
template is smaller, because IR drops function headers and loop scaffolding. On the
`single_subtree_substitution_converges_near` fixture the same edit, one 8-vs-16-token hole,
scores 0.2069 on IR (template 58 tokens) against 0.1739 on historical (69 tokens). Historical
passed by 0.006. Over the self-scan's matched near pairs, the median IR/historical divergence
ratio is ≈1.07, with a range of 0.18 to 2.6. A separate IR gate of 0.21 was measured and
rejected: it loses 3 strong ctxloom-near groups (`eval-d21.txt`).

**Decision.** `max_divergence` is unchanged, and there is still one gate for both paths. The two
substitution contracts run on the IR default, on a fixture whose shared body puts the IR template
at 69 tokens, so the unchanged edit is again 12/69 = 0.174 of the template. They also assert that
the near group is a full finding, because a 58-token near group is under `micro_near_tokens`
(60). `tree_recursion_control_does_not_converge` asserts no non-micro group joins the pair (D75).
IR finds one genuinely shared region there, the `b == 0` guard plus the `log.append` call
(~30 tokens), and reports it as a micro exact-region. That is not a precision bug.

**Limits.** The ≈7% tilt means IR rejects some near pairs that historical accepted at the
margin, and the reverse also happens. The tilt is measured on one corpus, and the gate is not
recalibrated for IR.

## D84 — Rust, Python and Go have one normalizer; the setting is gone; the TS/Kotlin inliner works (2026-11-28)

**The finding** (the 2026-11-28 session scratch `out-retire-historical/`). The used-cloak parity
gate held: recall per language cell is identical under both normalizers, and the phase-2 gap is
closed by D83. Two facts surfaced on the way to deleting the Rust/Python/Go historical profiles:
- **The historical inliner never fired for TypeScript or Kotlin.** `calls_inlined` was 0 on every
  fixture, so their `t4-inline-helper` cells converged only on the near tier, and
  `t4-mutual-recursion` could not be reached. TS: `Shapes::block_kind` was `block` for every
  historical language, but a TS body is a `statement_block`, so no statement-site splice was
  ever found. TS has no expression block either. Kotlin: a call's callee is its first child (no
  `function` field), its arguments are wrapped in `value_argument`, a statement-site call is the
  bare call, a function's body is an unfielded `block` child (no `body` field), and `return` /
  `=` are expression-kinded. The Kotlin api-profile tier read the same callee lookup and formed no
  signatures either (0 on a Kotlin twin of the api fixture; 2 after).
- **`min_unit_floor()` and `histogram_min_votes()` selected by the global normalizer**, so under
  the default config TypeScript and Kotlin already ran on the IR floors (33 tokens, 4 votes).

**Rulings (the Captain).**
1. *Fix the TS/Kotlin inliner, then delete.* The quirks are per-language arms inside
   `inline::Shapes`: `Shapes::Historical` carries its `Lang`; `Shapes::unit_body` is the one
   body lookup (the call-site projection and `splice_body` read it). TDD, red first:
   `tests/phase3.rs` `inline_variant_converges_with_hand_inlined_copy_{ts,kt}`,
   `mutual_recursion_pair_is_tagged_and_merged_ts_kt`. D72 holds: `tests/inline_accounting.rs`
   has TS/Kotlin twins of the thin-caller and written-out contracts (the TS thin pair is rejected
   by `inline_caller_floor`).
2. *Keep today's IR floors.* With the setting gone, `min_unit_tokens` (33) and
   `histogram_min_votes` (4) are the only values, for every language; the `_ir` twins are deleted.
   No historical floors are reintroduced for TypeScript/Kotlin, so their output does not move.

**Decision.** `src/lang/{rust,python,go}.rs`, `Normalizer` and the `[normalize] normalizer` key are
deleted. Which normalizer a file takes is a fact of its language: an IR frontend (Rust, Python,
Go, C) or a `LanguageProfile` (TypeScript, TSX, Kotlin). `unit::is_ir(lang)` is
`frontend::has_ir_frontend(lang)`; `Lang::profile()` panics for an IR language. The cache key
drops the normalizer bytes: `EXTRACTION_VERSION` 12. `just bench-mutations-ir` and
`bench-mutations-historical` are removed; `bench-mutations` prints per-language cells and, for
phase 3, the tier each variant converged through. Historical-pinned Rust/Python/Go tests are
re-pointed to the default config (the IR) or deleted where they only exercised the removed
profiles (`c_historical_policy.rs`, the historical wild snapshot and fingerprint digest).

**Measured** (`out-retire-historical/`):
- Self-scan of the labelled tree (28dc650): findings byte-identical to 21c8614
  (`self-s8.json`). ctxloom (328f9f3): identical (`ctx-s8.json`).
- The same tree with `src/lang/{rust,python,go}.rs` removed (`self-s8-del.json`,
  `s8-lost-labels.txt`): exactly 42 labelled groups stop matching, all of them design §1a copies,
  0 outside them. 9 strong: the 8 copy and ir-vs-historical groups, plus g3 whose
  kotlin+typescript `rewrite_tail_sites` residue is still reported (its member set shrank).
  31 marginal, 2 incidental.
- bench-mutations: every pre-existing cell unchanged. New TS/Kotlin cells (`t2r`, `ctl`,
  `t4-inline-helper`, `t4-mutual-recursion`) pass, and every TS/Kotlin t4 cell converges
  through `inline-assisted`. On the historical floors (40/5, now retired) TS
  `t4-mutual-recursion` was 0/1.
- benches/wild + mutations fixtures: the only change from the inliner fix is 4 new TS/Kotlin
  `inline-assisted` groups.

**Limits.** No TS/Kotlin label set exists, so their gates are recall only. The Kotlin api-tier
change is unmeasured on a real Kotlin corpus.

## D85 — Mutation testing runs on cherenkov; kill rates are over the mutants it can judge (2026-11-28)

**Decision.** reprise mutation-tests its own test suite with cherenkov (`just mutants GLOB`, which
runs `cherenkov run . -f GLOB --jobs ${MUTANTS_JOBS:-2} --store .cherenkov/store/runs.sqlite
--verdicts .cherenkov/verdicts/<glob>.jsonl`). cherenkov builds the test binaries once and applies
each mutant under gdb, writing no source file. So the recipe runs in the checkout itself, and
uncommitted tests count. `.cargo/mutants.toml` (cherenkov reads cargo-mutants' file and keys) holds
the scope: `test_workspace = true`, so a mutant is judged by every test of the workspace — the
library's unit tests (inline `#[cfg(test)]` modules and the sibling `*.test.rs` files), the
integration tests in `tests/`, and the `crates/` packages' tests. `exclude_globs` keeps cherenkov's
Python and Go discovery off `benches/`, `examples/`, `tests/` and `target/`. Unscoped, it plans
`breadth` mutants on fixture scripts and on a jemalloc build script inside `target/`.

**Why the whole workspace (measured on `src/cache.rs`, 38 mutants, at `6a45f87`).** Judged by the
library's unit tests alone (`--lib`), the module read 18 killed, 2 survived, 16 not-called and
2 unviable: `evict_stale` is called only from `tests/cache_eviction.rs`, so all 16 of its mutants
went unjudged, and the two survivors (`cache_dir → Default`, `store`'s `ignore.exists()` negated)
are killed by `tests/cache_eviction.rs` and `tests/phase2.rs`. Judged by the workspace: 32 killed,
0 survived, 0 not-called, 2 unviable, 4 unsupported. The cost is memory and the recording phase:
the workspace run's cgroup peaked at 14.97 and 15.41 GB in two runs (anon 14.7 GB) against the
library-only run's 1.40 GB, all at `--jobs 2`, and took 996 and 1222 s against 424 s (interleaved
workspace/library/workspace, at 1-minute load 101→45, 40→41 and 27→12 on 20 cores). The two
workspace runs' verdicts are identical. Recording the workspace's test programs is 587 to 697 s of
that, against 266 s for the library's. During recording cherenkov held 36 gdb sessions (6.7 GB
resident) and 5.9 GB itself; while mutants ran, cherenkov held 7.6 GB. `--jobs` does not bound
those sessions, so a one-module run already sits within 0.6 GB of a 16 GB cap. A whole-crate pass
(5061 mutants) at `--jobs 2` is estimated, not measured, at 14 to 18 hours on this machine under
load (10 to 13 s a mutant here), and is not expected to fit in 16 GB if cherenkov's own memory
grows with the plan.

**Writes into the checkout.** A mutant of path-building code makes tests write relative to the
checkout: `cache_dir → Default` puts cache entries and a generation directory at the repository
root, and a reprise-mcp test under a mutated path wrote cache files into `crates/reprise-mcp/`.
cherenkov names every path a run wrote (`the run wrote to the checkout`) and removes nothing, so
`git status` after a run, and delete what is not a verdict file.

**`--jobs` is bounded.** A whole-crate run at `--jobs 4` was OOM-killed inside a 16 GB cap.
`MUTANTS_JOBS` defaults to 2. It bounds the workers, not the per-program gdb sessions above.

**No `skip_test`.** The workspace's unmutated tests all pass under the debugger, wall-clock
assertions included. The only baseline failures are the two wave-1 corpus tests
(`wave1_corpus_extracts_without_panicking_and_finds_{cohesion,import}_data`), which fail in a
checkout without the `benches/corpus` submodules under plain `cargo test` too. They are not
committed as skips; in such a checkout pass `--skip-test NAME` for each.

**Verdicts are committed, one file per glob.** A verdict file holds one line per mutant, sorted by
id, with no time or run id, so a test change that kills or loses a mutant is one line of diff. That
makes it the durable record that the July logs under `~/.cache` never were. The file is per glob
because each run rewrites its file whole, and reprise measures module by module. The run store
(`.cherenkov/store/runs.sqlite`) is cherenkov's resume state: a killed run is carried on by the next
`just mutants` of the same GLOB, which does not rerun the mutants already decided. cherenkov writes a
`.gitignore` into the store only when it picks the path itself, and the recipe names it, so
reprise's `.gitignore` lists `/.cherenkov/store/`.

**`mutants::skip` (verified, not assumed).** reprise has no skip attribute. Every `mutants::skip`
in the tree is a string inside a clone-detection test fixture. cherenkov's planner honours
`#[mutants::skip]` and a `cfg_attr` naming it. Without the `mutants` crate,
`#[cfg_attr(test, mutants::skip)]` does not compile under `cargo test` (E0433). Checked on a
scratch crate: `#[cfg_attr(mutants, mutants::skip)]` with
`[lints.rust] unexpected_cfgs = { check-cfg = ['cfg(mutants)'] }` compiles and is skipped. That is
the spelling to use when the first exemption is wanted; it needs no dependency.

**The dogfood comparison** (`21c8614`, the D55 and D62 modules, judged by the library's unit tests
alone, as both tools were configured then; record and raw events in the
batch's `out-cherenkov/`, `2026-11-28-reprise-metrics.md`):
- Same mutants: cherenkov's plan and `cargo mutants --list` match **422 of 422** across the
  eleven files, none on one side only.
- Same verdicts where both ran: on `cohesion.rs`, cargo-mutants at this commit gave 12 caught,
  1 missed and 1 unviable (as in D55). cherenkov killed the same 11 of them and gave the same
  unviable. **No mutant that cargo-mutants caught does cherenkov report survived, and none the
  other way round.** cherenkov's five survivors over all eleven files are exactly D55's and D62's
  recorded ones: the `graph.rs:275`/`:286` pair, the `cochange.rs:211` `hops > 64` pair, and
  `layers_report.rs:168`'s constant. cherenkov reports no new survivor.
- **What changes in a kill rate.** cherenkov judged 310 of the 422 mutants. Another 28 are
  unviable, and **84 (20%) are `unsupported`**: no patch rule, the debugger cannot apply the
  operator, or no breakpoint site. Those are mostly arithmetic, logical and struct-field operators.
  An unsupported mutant has no verdict, so a cherenkov kill rate is over fewer mutants than D55's
  and D62's. `cohesion.rs` reads 100% where D55 read 92.3%. Its one survivor, the equivalent
  `(i + 1)..n → (i * 1)..n`, is unsupported, and so is the same site's `+ → -`, which
  cargo-mutants catches. A cherenkov kill rate is therefore stated with its unsupported count,
  never alone. Per-module figures: killed+timeout/judged is 305/310 (98.4%).
- Determinism: `cohesion.rs`'s verdict lines from a 17-worker run over all eleven files and from a
  separate 4-worker `just mutants` run are byte-identical.
- Time is **not** measured cleanly. The machine's load average was 59 to about 300 on 20 cores,
  most of it other sessions. On `cohesion.rs` the warm recipe run took 292 s against
  cargo-mutants' 650 s, or 483 s without cargo-mutants' cold baseline build. cherenkov's cost is
  dominated by a fixed 186 to 496 s for recording the 550 unit tests under gdb, so a small module
  gains little. The whole metrics set (422 mutants) ran in one 2867 s cherenkov run at peak load.
  A like-for-like timing needs a quiet machine.

**Limits.** The agreement is per mutant on one file (14 mutants). The other ten are compared with
D55's and D62's written survivor lists, which are from older code. cargo-mutants' verdicts on the
84 unsupported mutants at this commit are unknown outside `cohesion.rs`.

## D86 — A Rust mutable borrow is its own operator (2026-11-29)

**Decision.** `&mut x` lowers to `Unop{&mut, x}` and `&x` to `Unop{&, x}`
(`src/frontend/rust.rs::lower_reference`), so a shared-vs-mutable borrow costs one hole. Every other
`mut` (`let mut`, `mut` patterns and parameters, `&mut self`) is still dropped by the `MAP`'s
`mutable_specifier` → `Drop`: those mark a binding, which the canonical form does not carry, while a
borrow expression's `mut` is part of the operator and selects different code (`get` vs `get_mut`,
`&T` vs `&mut T` trait dispatch). Inside a macro's token tree `mut` is a keyword and stays out (D80).
`EXTRACTION_VERSION` 13.

**Measured** (capped scans of the 2026-11-28 dogfood trees, `out-binding-locals/eval-u1.txt`,
`diff-u1-{self,ctxloom}.txt`): no labelled group of the 604 changes, at any strength. The reprise
self-scan is byte-identical in groups; on ctxloom four unlabelled micro `exact-region` groups move
(one dropped: a `for … in &request.files` region matched against `for … in &mut record.files`; three
lose 1–2 tokens of value). `just bench-mutations` unchanged. `tests/au.rs`
`rust_shared_vs_mutable_borrow_is_a_counted_hole` is un-ignored and green.

## D87 — IR locals are numbered per binding, not per name (2026-11-29)

**Decision.** `ir::pass::relabel_bindings` numbers each BINDING of a declared local, not each
name. One shared pre-order walk over the binding fields every IR frontend already emits
(`@param`, `@target`; Rust `let`/patterns, Python non-self-referential `=`, Go `:=`/`var`, C
declarators): a binder starts a fresh index; an `Assign`'s targets bind after its value, so
`let text = text.join(..)` reads the old `text`; a `Lambda` is a scope; a use reads the binding
in force, or, before any binding, the name's first index. A name bound once is numbered exactly
as before. `Edit::AbstractIdents { map }` keeps its shape; a rebound name appears once per
binding, and the applier re-runs the walk over the map's names. Syntactic and local: no scope or
type analysis. Lexical block scope is not modelled (Python has none, so it would be a
per-language rule): after `{ let x = ..; }` a later `x` reads the inner binding. Python's
`x = f(x)` is a mutation under the self-reference rule, so it is not a new binding.
TypeScript and Kotlin keep per-name numbering: their `let`/`const`/`val`/`var` cannot be
redeclared in one scope, so per name equals per binding there except for nested shadowing and
lambda-parameter reuse. Design note: `out-binding-locals/design.md`.

**Why.** Per-name numbering gave a shadowing rebinding the original's index, so
`let text = ..; let text = text.join(..)` and `let block = ..; let text = block.join(..)`,
which are alpha-equivalent, had different canonical forms, and D88's consistency check saw one
local mapped to two (ctxloom `message_vars`, dogfood g31). Any name bijection preserves binding
structure, so every pair of trees equal before stays equal; alpha-equivalent trees that differ
only in name reuse now also converge. Fingerprints move for units that rebind a name
(`EXTRACTION_VERSION` 13; the wild fingerprint digest and the `wild_ir` characterization
snapshot are repinned, fingerprints only).

**Measured** (capped scans, `out-binding-locals/strong-b.txt`, `eval-b.txt` against D86's scans):
ctxloom's five `message_vars` copies, previously a 4-member exact group (other g4, strong), a
near pair (near g31, strong) and an exact-region pair (other g55, strong), become ONE 5-member
`exact-normalized` group, value 1056 (was 792 for the largest). The eval counts the three labels
"dropped" because it matches by exact member set; each is a subset of the new group. Rescored:
near g47 (strong) divergence 0.0328 → 0.0437, still substantial; marginal near g10 value
438 → 312; marginal reprise g15/g56 and incidental g175 move slightly.

## D88 — A rename hole is free only if the use-site locals form a bijection (2026-11-29)

**Decision.** `au::count_inconsistent_renames` runs after the alignment. Every use-site `Local`
leaf the template pairs is an edge `i ↔ j`: an exact match outside a hole (`i ↔ i`) or a rename
hole. A use-site rename hole is counted when its `i` or its `j` has another partner. Binding
sites (`@param`/`@target`) are left out on both counts and their rename holes stay free: binder
lists align by tie-break (every local leaf is equally similar under masking), so a parameter list
of another length pairs its binders arbitrarily, and a binder pairing says nothing a use does
not. IR path only; it needs D87's numbering and the IR's binder fields, which TypeScript and
Kotlin trees lack, so they keep D14's unchecked exemption.

**Why.** `au::hole` marked every Local↔Local leaf hole `rename_only`, so swapped or opposite
comparisons (`total < count` vs `count < total`, and A1 orientation makes `total > count` the
same swap) anti-unified as identical: divergence 0, no counted hole (`tests/au.rs`, red tests
from the relational batch, now un-ignored and green). The trial fix, counting a rename hole when
either local is also matched exactly ("anchored"), moved five strong ctxloom groups. Two causes:
per-name numbering (fixed by D87) and binder-list alignment, which dropped keyed_book from near
g27. A full bijection over uses is stricter than the anchored rule: it also catches a swap under a
positional cascade, where no local matches itself (`python_swap_under_a_positional_cascade_is_counted`).

**Measured** (capped scans, `out-binding-locals/`): anchored + D87 still dropped g27 (strong,
`strong-anch.txt`). A tie-break that preferred equal local indices in the alignment recovered g27
but demoted reprise g127 (strong) from near to weak and moved five others (`strong-tie.txt`):
under the D2 cascade an equal index is not evidence of identity, so it was dropped. Leaving
binders out recovered g27 with both the anchored and the bijection rule; the two gave identical
scans on both corpora (`usea-*`/`useb-*`). Against the 6a45f87 baseline (`moves-final-vs-base.txt`,
`eval-final.txt`): no strong group is lost or demoted beyond D87's three-into-one merge and g47's
rescore. Marginal and incidental: near g281 (marginal, fix) and g959 (marginal, ok) and g760
(incidental, fp) drop; near g500 (marginal) re-tiers near → exact-region micro; reprise g25, g27,
g210 and near g334 rescore. `just bench-mutations` unchanged; the positional-cascade and
two-spellings guards stay green.

## D89 — `reprise.toml` rejects unknown keys (2026-11-29)

**Problem.** Every config table was `#[serde(default)]` without `deny_unknown_fields`, so a key
reprise does not have was silently ignored: a typo (`max_divergnce`, `min_unit_token`) or a
removed key (`[thresholds] candidate_sim`, `[cache] enabled`, `[normalize] normalizer`) left
the setting at its default, and the scan ran on settings the user did not choose. D79 made
unknown *values* errors; unknown *keys* were the remaining silent path (D79 noted it).

**Decision.** `Config` and all twelve section structs are `#[serde(default,
deny_unknown_fields)]`. An unknown key, or an unknown top-level table, fails at parse with
toml's "unknown field `k`, expected one of …" error; `Config::load` adds the file path as
context. It goes out through the same path as D79's bad enum values (`main` prints the chain,
exits 2), so `scan`, `check` and `metrics` exit 2 naming key and file. `[cache] shared_root` is
`serde(skip)` and therefore not a key (setting it is rejected); `[baseline] pinned` stays an
alias of `ref`. Pre-release: no compatibility shim, no table of retired keys with hints; a
removed key is an unknown key. An older binary reading a newer config errors, which is the
intended behavior for a local tool.

**Measured.** Config sweep: the repo's only `reprise.toml` (`[scan] exclude`) and every TOML
string a test or crate loads use real keys only, so none changed. Tests:
`config::tests::{unknown_key_in_every_section_is_rejected_naming_it, typo_near_a_real_key_is_rejected,
removed_keys_are_rejected, skipped_fields_are_not_keys_and_aliases_are, load_error_names_file_and_key}`
and `tests/config_cli.rs` (exit 2 from all three subcommands).

## D90 — Go `if` and `switch` initializers are lowered, scoped to the statement (2026-11-29)

**Decision.** A Go `if init; cond {…}`, `switch init; tag {…}` or `switch init; v := x.(type) {…}`
lowers to `Block{ init; Branch }`, which is the explicit scope block Go gives the initializer.
It therefore converges with a hand-written `{ x := f(); if … }` and stays distinct from the
unscoped `x := f(); if …`. Without an initializer the statement lowers as before. This is a Go
quirk (`go::scope_initializer`) and is not in the shared `lower_if`: no other IR language's `if`
or `switch` has an initializer. It needs no new kind. `ir::kind::SCHEME_VERSION` still goes 7 → 8,
because that constant bumps on any lowering change and every Go unit with an initializer moves
its canonical output. `EXTRACTION_VERSION` goes 13 → 14.

**Why.** It was reproduced. `lower_if` read only `condition`/`consequence`/`alternative`, and
`lower_switch` read only `value` and the cases. Two functions that differed only in their
initializers (`req.ParseForm()` vs `os.RemoveAll(req.Root())`) were exact-normalized with
divergence 0. Because the `err` binding was dropped too, the `err` read in the guard was an
unbound, name-sensitive external: renaming it split two otherwise identical functions. The
"closure carved out of the fingerprint" in crypto's `TestAllocations` is the same bug, not a
separate one: that closure is the argument of a call inside an `if n := testing.AllocsPerRun(…,
func() {…}); n > 0` initializer. Closures elsewhere (as call arguments) are already in the tree
as `NativeStmt func_literal`.

**Measured** (capped scans, `out-for-continue/go-if-init/`, base = release/0.8 `75a601e`): the
604 labels are unchanged (`eval-ii.txt`), and the self-scan and ctxloom group sets are identical.
Against the micro-exact evaluator's Go/C labels (`eval-langs-ii.txt`), no labelled group above
incidental is lost. Its labelled false positives move: gin g18 (fp) and crypto t440 (fp) drop;
gin g17 (fp) goes from exact-normalized to near-normalized; crypto t441 (fp) becomes an
exact-region over the closures' genuinely shared blocks; marginal t154 grows from micro to
substantial. Group counts, base → after: gin 403 → 401 (4 removed, 2 added); go/net/http
701 → 739; crypto 1361 → 1379; encoding 364 → 382; cmd/go 334 → 356; go/types 101 → 105; redis
unchanged (`cmp-ii.txt`). Most of the change is exact-region and api-profile regions re-forming
around the now-present initializer statements. cobra was not measured, because its source is not
on disk. `just bench-mutations` keeps every recall; one internal-repeat report (go
`unrolled_table.go`) grows from 21 to 30 tokens/rep (`bench-ii.txt` vs `bench-base.txt`).

## D91 — The extraction cache is keyed on a hash of the sources, not a version number (2026-11-29)

**Decision.** `build.rs` hashes the inputs that decide extraction output and bakes the digest
into the binary as `REPRISE_EXTRACTION_HASH` (`cache::EXTRACTION_HASH`, 32 hex digits). The
inputs (`build/source_hash.rs`): every file under `src/`, by `/`-separated relative path and
bytes, in sorted order; and the `name/version` of every `tree-sitter` and `tree-sitter-*` package
in `Cargo.lock`. Every field is length-prefixed; no absolute path, timestamp or environment
enters it. The hasher is xxh3-128 (`xxhash-rust`, already a dependency, now also a
build-dependency). `build.rs` emits `rerun-if-changed` for `src/` (watched recursively, so added
and deleted files count), `Cargo.lock` and `build/source_hash.rs`, so an unchanged tree rebuilds
in 0.05 s. `cache::VersionLegs` is that one leg. It keys the per-file entry (`cache::key`, which
now folds `VersionLegs::write` instead of repeating the legs inline), names the generation
directory (D77), and keys `check`'s base-state snapshot.

**Deleted.** `cache::EXTRACTION_VERSION` and its bump ritual. `cache::GRAMMAR_VERSIONS`, the
hand-kept copy of the grammar pins: the lockfile is now read directly. `ir::kind::SCHEME_VERSION`,
whose only use was the cache key; `src/ir/kind.rs` is under `src/`, so the hash moves with the
vocabulary. `FINGERPRINT_SCHEME` and the crate version left the key: the first is defined under
`src/`, and the second does not decide extraction. `FINGERPRINT_SCHEME` stays, for the baseline
file's compatibility check, which is its other use.

**Why.** The key depended on file content, config and a manually bumped number, not on the code
that built the entry. Any two builds sharing a number served each other's extraction, so a scan
could report results computed by different code. It happened three times in two days: a
prototype at 7–9, two branches both at 13, and a reverted branch and a landed one both at 14. A
release that forgot the bump would have served stale results to every user, and no test could
catch a missed bump.

**Tests.** `tests/source_hash.rs` compiles `build/source_hash.rs` and checks that equal trees at
different absolute paths hash equal; an edit, an added non-`.rs` file and a rename each change
the hash; a tree-sitter runtime or grammar bump in `Cargo.lock` changes it and a `serde` bump does
not; the real lockfile yields every tree-sitter crate `Cargo.toml` names; and the baked constant
equals a recomputation over the checkout, which fails if `rerun-if-changed` misses an input.
`cache_compat` keeps its captured blob (renamed `fileunits_wire.bin`), because the key does not
cover `bincode`/`serde`: loading and re-serializing it must reproduce its bytes. Its second test is
now the hit-≡-cold contract through `cache::store`/`cache::load`, not a comparison of an old blob
with today's extraction: no binary built from other sources can read that blob now.

**Measured** (`out-cache-source-hash/measure.txt`, a copy of this branch's `src/`, 103 entries):
cold scan, 103 misses, generation `gfca9b4a5c02e94f3`; warm rescan, 103 of 103 hits, nothing
evicted. After one comment is appended to `src/lib.rs` and the binary rebuilt: 0 hits, 103
misses, 103 entries (14,600,873 bytes) evicted, generation `g6823f7b36eb7ac55`; warm again, 103
hits. After the edit is reverted and the binary rebuilt, the generation is `gfca9b4a5c02e94f3`
again: equal sources give an equal key.

**Limits.** Every rebuild from different sources now starts cold, including changes that cannot
affect extraction (a test file under `src/`, a doc comment). That is the price of never serving
another build's results. Two builds scanning one corpus alternately evict each other (D77), so
comparing branches on a shared corpus costs a cold scan per switch. Not hashed: dependencies
other than tree-sitter, the Rust toolchain, and `Cargo.toml` features (`hash-counter` only adds a
counter).

## D92 — The memory gate reads again after inline and before the join, and a spill returns its pages (2026-11-29)

**Problem.** The gate read RSS at one boundary, extraction, and the extraction boundary sees well
under half the peak: redis 259 of 681 MB (38%), fs 903 of 1732 MB (52%). The rest lands later,
measured with a per-segment high-water trace: inline expand +200 MB at redis (every spliced tree
resident at once in a corpus-wide `Vec<Expansion>`), and the near-tier join's hash-partition
buffers +164 MB (`buf` 2.91M × 32 B, `events` 5.41M × 8 B). The join output (13 MB) is not the
mass, and its owner-partition spill never engages at redis (`owner_parts` = 1). Forcing the
gate to spill did not lower the peak either. The spill freed live bytes, but jemalloc keeps
freed pages resident for its 10 s decay, so RSS, which the cgroup kills on, did not fall:
extraction read 259 MB RSS against 152 MB live. Inside a 512 MiB cgroup, redis was OOM-killed
(exit 137) under `auto` and under `always`. The user got no report.

**Decision.** Three changes. All of them leave the output unchanged.
- **Fused inline.** Expand and finish run in one parallel map (`inline_outcomes`), so each
  spliced tree lives only from its own `expand_unit` to its own `finish_variant`.
- **`memory::release_freed()`.** It sets every jemalloc arena's dirty and muzzy decay to 0
  (`tikv-jemalloc-ctl` 0.7.0, gated to the same targets as the allocator). That purges what is
  dirty now, and later frees then return their pages as they happen. The `arena.<i>.purge`
  mallctl takes no value, and `tikv_jemalloc_ctl::raw` cannot express that: jemalloc rejects
  its zero-length write with EPERM. It is called after every per-wave spill, after a re-read
  spill, and at phase boundaries, **only while the gate is over**. A scan under budget keeps the
  default decay and pays nothing.
- **Re-reads.** `ScanSpill::reread` reads the gate again at `post-inline` and `pre-join`. If a
  reading trips a gate that is still under, it creates the pack, spills every tree (plain and
  variant) with index-aligned digests, and sets `gate.over`. The exact, near, sequence and api
  tiers then run the over-gate path. `corpus_units_streaming` returns the live `ScanSpill`.
- **Stats.** `stats.memory_gate_rss_bytes` is replaced by
  `stats.memory_gate_reads: [{boundary: extraction|post-inline|pre-join, rss_bytes, tripped}]`.
- **Deferred.** A budget-derived join partition target. It was not needed for a 512 MiB redis
  scan to complete.

**Measured** (release binary, redis, warm cache, each run in its own cgroup; artifacts in the
`out-memory-gate-near` batch dir):

| cap | 75a601e | fused inline only | D92 |
|---|---|---|---|
| 512M | OOM-killed 3/3 | OOM-killed 3/3 | completes 3/3, peak 374–376 MB |
| 620M | OOM-killed 1/2 (peak 577 when it survives) | completes 2/2, peak 582–613 | completes 2/2, peak 435–451; extraction 245–256 MB (under), post-inline 437–453 (trips), pre-join 175–183 |
| 1G / 4G | peak 655–666 MB | peak 614–671, median 631 | peak 623–635, gate never over (same as fused only) |

Output is byte-identical to an uncapped scan in every completed run (md5 of the report without
`stats`).

**Tests.**
- `fused_inline_tests::fused_inline_equals_expand_all_then_finish`: fused equals the two-phase
  form, on reprise's own `src/`, because `benches/wild` inlines nothing.
- `gate_reread_tests::a_late_reread_that_trips_spills_every_tree_with_aligned_digests`.
- `tests/memory_release.rs`: red with a no-op body, 295 → 295 MB.
- `tests/memory_gate.rs::forced_gate_scan_spills_and_reports_it` asserts all three readings.
- `tests/memory_gate.rs::a_capped_redis_scan_completes_with_the_uncapped_report` is `#[ignore]`.
  It needs systemd `--user`, the redis corpus and `--release`. It scans inside 512M and inside
  4G, and asserts exit 0 and an identical report.

The harness is `benches/memory-gate/capped-scan.sh` and `summ.sh`.

## D93 — `reprise.toml` is versioned through tidemark; `version = 1` is required (2026-11-29)

**Problem.** `reprise.toml` carried no version. D89 made an unknown key an error, so an older
binary reading a newer file already fails, but it fails on whichever key it happens not to
know, with no word that the file is from a newer reprise; and a newer binary has no way to
tell an old file's shape from a mistyped current one, so it can only refuse it. The pre-release
rule (0.x: break config shapes freely, no compatibility shims, no migrations; D89 applied it)
deferred migrations, so there was nothing to tell apart. The Captain's ruling (2026-11-29)
adopts the registry now, so the first shape change has the mechanism waiting for it, with
version 1 only.

**Decision.** `Config::load` reads `reprise.toml` through rust-support's migration registry, at
the pin cherenkov uses (`tidemark`, `tidemark-files`, `tidemark-toml`, rev `a23f001`), and
mirrors cherenkov's `project_config.rs`, so the suite reads its config files one way.
- **`version` is required.** It is detected at the root key `version`
  (`Layout::new(Toml).root_key("version")`), never assumed: the layout keeps tidemark's default
  `Unstamped::Refuse`, not `Unstamped::As(1)`. A file without it is refused with
  `loading <path>: it has no `version` key; add `version = 1` as its first line`.
- **A newer version is refused**, naming both: `it is version 2, newer than version 1, the
  newest this build of reprise reads; upgrade reprise`. A non-integer `version` is refused too.
- **Unknown keys stay an error** (D89): `ConfigV1` and every table keep
  `deny_unknown_fields`, and tidemark's TOML form reads the type with `toml_edit`'s serde, so
  the error names the key and lists the valid ones, as before.
- **A missing file is the defaults.** `Config::load` checks for the file before it calls
  tidemark (tidemark loads a file; whether there is one is the caller's), as cherenkov does.
- **Version 1 is current, with no step.** `ConfigV1` is the shape, `Config` an alias of it,
  `registry()` is `builder(1, 1)`. Adding version 2 is: a `ConfigV2` type, `Config` pointed at
  it, `impl TryFrom<ConfigV1> for ConfigV2`, `.forward::<ConfigV1, ConfigV2>(1)` in `registry`,
  `.at::<ConfigV2>(2)` in `layout`, and `CURRENT_VERSION = 2` (the module doc of
  `src/config.rs` says this). Migration is in memory; nothing is written back to a user's file.
- **Errors are English.** tidemark's errors `Display` as code and args (`coded-diagnostic`);
  the two a user meets on an upgrade are reprise's own words, the rest are rendered from
  tidemark's and tidemark-files' en-US catalogs (`coded_diagnostic::catalog::render`). Every
  refusal names the file and exits 2, as D89's did.
- **Dependencies.** Direct: `tidemark`, `tidemark-files`, `tidemark-toml`, plus `file-system`,
  `os` (the `Fs` seam `tidemark_files::load` reads through) and `coded-diagnostic` (the
  renderer), all three already in `tidemark-files`' own graph. New to reprise's normal graph:
  those six, `doc-path`, `toml_edit` 0.25.21, `tokio` (with `mio`, `signal-hook-registry`,
  `pin-project-lite`; `os` uses it for signals), `process-wrap`, `nix`, `fs4`, `typed-path`,
  `errno`, `cfg_aliases`. `toml` moves 1.1.2 → 1.2.3 (with `toml_datetime`, `toml_parser`,
  `toml_writer`, `serde_spanned`) because `toml_edit` 0.25.21 needs `serde_spanned` ≥ 1.1.3.

**Not taken.** `Unstamped::As(1)`, which would read today's unversioned files as version 1: the
ruling is a required key. Every existing `reprise.toml` must add `version = 1`.

**Tests.** `config::tests::{load_refuses_a_file_without_version_naming_it,
load_reads_version_1, load_refuses_a_newer_version_naming_both,
load_refuses_a_version_that_is_not_an_integer, load_refuses_unknown_keys_at_version_1,
load_without_a_file_is_the_default, registry_builds}`, and in `tests/config_cli.rs`
`config_without_version_exits_2_naming_file_and_fix`,
`config_newer_than_the_build_exits_2_naming_both_versions` (`scan`, `check` and `metrics`,
exit 2, nothing on stdout) and `config_at_version_1_runs`. The repo's own `reprise.toml` and
every TOML string written as a `reprise.toml` by a test (`tests/m4a.rs`, `tests/config_cli.rs`,
`crates/reprise-mcp`) carry `version = 1`. Strings parsed straight into `Config` with
`toml::from_str` (one table's serde shape, never a file) do not go through the registry and
are unchanged.
