---
tags:
  - domain
  - architecture
---
# reprise: architecture and vocabulary

reprise is a buildless, tree-sitter-based code-clone detector aimed at
LLM-generated duplication. It never runs a toolchain: no preprocessor, no macro
expansion, no build. The design corpus is `docs/PLAN.md` (the spec),
`docs/SIMILARITY-IR.md`, `DECISIONS.md` (the decision log, cited as `D<n>`) and
`docs/universal-ir-trap.md`. This fragment gives the terms those documents use.

## The pipeline (P1–P8)

1. **P1 parse:** tree-sitter, error-tolerant.
2. **P2 unit extraction:** function-like units plus a normalized token stream.
3. **P3 normalization:** a per-unit canonical tree. Every node keeps a byte-span
   back-pointer to source. Losing source mapping is never acceptable.
4. **P4 sibling-run folding (re-roll):** repeated sibling runs fold into a
   REPEAT.
5. **P5 best-effort inliner:** builds expanded variants of a unit.
   - The depth cap and the size cap bound expansion.
   - The size cap is also a **precision** guard: shared-helper mass must not
     manufacture clones.
   - Mutual recursion is found as an **SCC** (strongly connected component,
     via Tarjan) and is rationed by `max_scc_depth` and `max_expansion_nodes`
     (D50).
6. **P6 fingerprinting:** a whole-unit Merkle hash (xxh3-128), a subtree hash
   set (now only a persisted digest), **landmark-pair hashes**, and a
   characteristic vector.
7. **P7 matching:** the sequence tier and the tree tier, described below.
8. **P8 reporting:** grouping, ranking, baseline and drift comparison, then
   SARIF / CPD-XML / jscpd-JSON output.

## Matching terms

- **Sequence tier:** maximal repeats from a generalized suffix array over the
  normalized token stream.
- **Tree tier / near tier:** the near-miss path. A pair moves through these
  steps in order:
  1. **Landmark retrieval:** the single candidate source. Pairs of distinctive
     subtrees at bucketed offsets (a "constellation", a Shazam transfer),
     gated by shared-landmark count and coverage. The **landmark index** is its
     on-disk/in-memory structure.
  2. **Offset-histogram verification:** shared fingerprints vote on an
     alignment offset. A dominant bin (the "diagonal") confirms the pair and
     localizes the region.
  3. **h-tree:** a further filter, stacked behind the histogram. Its marginal
     cut is small (about 2%).
  4. **AU (anti-unification):** the final verifier. It yields a shared
     template plus substitutions, called **holes**. Holes are *factorable*
     (expression or statement) or *non-factorable*. Lists align by
     Smith-Waterman with graded costs.
- **Bag layer:** bag-Jaccard retrieval. It has been **deleted** (D48, zero
  unique yield). It is not part of the system.
- **Tiers reported:**
  - `exact-normalized`
  - `near-normalized`: holes all factorable, within `max_holes`, divergence
    ≤ `max_divergence`.
  - `weak-similarity`: verbose only.
  - `api-profile`: suspicion-only, from IDF-weighted (callee, control-context)
    multisets. Never fails CI.
  - `inconsistent-update`: some, but not all, members of a known group changed
    in a diff.
- **Baseline / suppression:** `reprise baseline` and the `reprise:ignore`
  pragma, keyed on structural fingerprints.

## The similarity IR

Frontends lower each language to a neutral IR so that algorithms are written
once: loop and recursion lowering to the **loop core**, canonicalization
passes, the inliner, and the api-profile signature builder. **`Shapes`** is the
shared shim pattern. Matching stays **same-language**. The shared IR is for
reusing algorithms, not a claim that constructs from two languages are
comparable. **Native** means a construct kept per-language, unlowered. A
construct is **promoted** into the shared IR only by passing the
cross-language recurrence × exact-equality gate, proven by a test corpus.
"SP2"/"SP3" name the universal-IR failure modes: vocabulary growth, and
surface-alike-but-meaning-different constructs. **D44** is the buildless rule
and its opt-in requires-build escape hatch.

## Operating facts that shape every judgment

- **Measure first.** No change to a mechanism lands on argument alone. A
  number is either measured or labelled an estimate.
- Wall time drifts by ±50%, so wall comparisons are interleaved A/B/A/B.
  Peak RSS is stable.
- `fs` and `drivers/` (Linux-tree corpora) are different memory regimes. Do
  not extrapolate from one to the other.
- One allocator, jemalloc, on every target that builds it.
- `reprise check` creates a git worktree inside the scanned repo, and SIGKILL
  can leak it.
- Build, test and lint go through `just`.
