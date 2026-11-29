# reprise self-scan: review of 120 main-report groups

Verdicts: `reprise.verdicts.jsonl` (one line per group, in input order). I read the source of every
group's members. These are judgements, not measurements. Every detector change proposed below is a
**hypothesis**.

## Counts

| verdict | n | | strength | n |
|---|---|---|---|---|
| fix | 65 | | strong | 27 |
| ok | 34 | | marginal | 72 |
| fp | 21 | | incidental | 21 |

Category × verdict:

| category | fix | ok | fp |
|---|---|---|---|
| per-language-copy (src/lang/*, src/frontend/*) | 38 | | |
| tiny-idiom | | 7 | 9 |
| per-language-quirk | | 9 | |
| bench-reimplements-prod (examples/ copying src/matchtree, lib.rs) | 7 | 1 | |
| test-oracle-copy | | 7 | |
| copy-paste-logic | 6 | | |
| data-table-repeat (probe scripts) | | | 6 |
| test-fixture-dup | 2 | 3 | |
| bench-test-shared-helper (bakeoff.rs vs tests/mutation_recall.rs) | 4 | | |
| shared-callee-mass | | 3 | 1 |
| ir-vs-historical-copy (frontend/X vs lang/X, the same quirk written twice) | 3 | | |
| missing-helper | 3 | | |
| match-arm-table | | | 3 |
| test-setup-boilerplate | | 2 | |
| same-shape-different-meaning | | | 2 |
| error-mapping-boilerplate, duplicate-shim | 1 each | | |
| scratch-example-dup, documented-variant | | 1 each | |

The 65 `fix` count overstates how many separate refactors there are. Most `fix` groups are **pairwise
views of the same family**:
- `index_uses_only`: g13, g24, g168, g169, g170
- `replace_index`/`replace_subscripts`: g10, g26, g82, g83, g84
- `reassign_stmts`: g2, g9, g35
- `break_unless`: g25, g51
- counter-loop recognizer: g46, g48, g54
- `lower_if`: g15, g56
- `normalize_loop_exit`: g6, g20, g58
- `lower_node_inner` Index arm: g34, g38, g78

These collapse to about **25 distinct refactors**.

## Incidental patterns (fp-heavy categories)

1. **All-pairs nested-loop idiom** (`tiny-idiom`, exact-region): g42, g44, g63, g66, g69, g79, g80.
   - **What it keys on:** `for x in 0..n { for y in x+1..n { push/insert/count (x,y) } }`, often with an
     `if len < 2 || len > cap { continue }` guard. That is 60–90 tokens, which clears the region floor.
     It recurs across unrelated callers (api.rs, lib.rs, matchtree, bakeoff).
   - **Hypothesis:** require exact-region matches to cover a meaningful fraction of at least one
     enclosing unit, or to span at least 2 statements beyond a single loop nest. Or down-weight regions
     whose normalized token sequence has very high corpus frequency (an IDF on the region hash, which is
     the same df idea the landmark layer already uses).
2. **probe-script internal-repeats** (`data-table-repeat`): g116, g124, g300–g303.
   - **What it keys on:** a 10-token `println!(..); dump(&lang, r#"…"#)` pair repeated with different
     raw-string programs. Literal abstraction erases the only thing that differs.
   - **Hypothesis:** treat a call whose arguments are dominated by a long string literal as data.
     Alternatively, raise the internal-repeat token floor above 10, or keep internal-repeat out of the
     main report when the repeated run is a single call statement.
3. **`it.next().expect(..)` ×3** (g304, g305): a 10-token internal-repeat of three sequential
   destructuring calls. The same 10-token floor issue as #2.
4. **kind→value match tables** (`match-arm-table`): g74 and g107 (`literal_bucket`), plus g53 and g158
   (Shapes delegates, LazyLock HashSet membership).
   - **What it keys on:** near-normalized whole units where the arm structure matches and the differing
     string literals are holes.
   - **Hypothesis:** if almost all of a unit's leaves are holes or literals (a "pure table"), require
     literal agreement, or score holes in literal-only positions as full divergence.
5. **Shared-callee mass** (`inline-assisted`): g1, g5, g17, g154.
   - Three-line wrappers are reported with 57–261 tokens because the inlined callee bodies count. g1 is
     ranked **#1 overall (value 1566)**, yet it is five 3-line `#[cfg(test)]` helpers.
   - **Hypothesis:** compute inline-assisted value from caller-own tokens only (or cap the inlined
     share). Or drop a group when the callers' own residual is below the near floor, since a shared
     callee is already its own unit.
6. **Same shape, different predicate** (g72, g158, g167): short boolean conjunctions or recursive `any`
   walks with a different leaf test. These sit at near-normalized sim 0.83–0.84, at the bottom of the
   accepted range.

## Legitimate duplication to act on (ranked)

1. **Historical `src/lang/*` tail-recursion and loop lowering is one algorithm copied 3–5 times.**
   - Copied functions: `lower_recursion` (g4), `rewrite_tail_sites` (g3), `reassign_stmts` (g2/g9/g35),
     `normalize_loop_exit` + `replace_breaks` (g6/g20/g27/g58), `index_uses_only` + `replace_index` +
     `is_target_*`, `rewrite_iteration`, `break_unless`, `lower_three_clause`.
   - These are the same algorithm with per-grammar kind strings. `ir/pass.rs` already implements each
     of them once.
   - **Fix:** finish D45 P3 (retire the `LanguageProfile` normalization hooks). Until then, move the
     walkers into `lang/mod.rs`, parameterized by a small per-language kind/field table.
2. **g77: two `Shapes` enums.** `api.rs` has a private `enum Shapes {Historical, Ir}`. `inline.rs` has
   the pub one, which CLAUDE.md describes as "one canonical shim reused by the inline and api-profile
   tiers". The inline.rs comment admits the two drifted once.
   - **Fix:** delete `api::Shapes` and use `inline::Shapes`.
3. **g8, g12, g22, g39:** the mutation helpers (`replace_words`, `mutate_whitespace`, `mutate_comments`,
   `replace_literals`) are byte-identical in `examples/bakeoff.rs` and `tests/mutation_recall.rs`.
   - **Fix:** one shared module.
4. **g14, g21, g31, g67, g68, g29/g81:** the examples (`bakeoff`, `lm_validate`) re-implement production
   code from `matchtree.rs`: `size_gate_passes`, `offset_histogram`/`diagonal_passes`, `verify`, and
   corpus collection. This is the CLAUDE.md "bench reimplements production" hazard.
   - **Fix:** expose the production functions (doc-hidden) and call them.
5. **g23, g28, g99:** `unit_is_test` is written twice per language, once in `frontend/X.rs` and once in
   `lang/X.rs`.
   - **Fix:** the IR frontend delegates to the historical function.
6. **g32:** python `lower_lambda` and rust `lower_closure` are identical.
   - **Fix:** one `lower_simple_lambda` in `frontend/mod.rs`.
7. **g16:** c `desugar_update` and go `lower_inc_dec` build the identical `x = x ± 1`.
   - **Fix:** a shared core function.
8. **g34, g38, g78:** each frontend's "irreducible" `Index` residue arm is really table data (kind +
   two field names).
   - **Fix:** add a `Lowering::Index{base,idx}` MAP variant.
9. **g127:** `Frontend::lower_fn_body` duplicates the free function `lower_body` in the same file.
   **g200:** `drop_parens` is `unwrap_stmt` plus a log line.
10. **g15/g56:** `lower_if_go` is `lower_if` without the `else_clause` unwrap.
    **g73:** the tail-recursion param-collection block is copied into `lower_function_c`.
    **g45:** `lower_while_c` and `lower_do_c` differ only in push vs insert.

## Sensitivity

- **Overall:** 93 of 120 groups (78%) are marginal or incidental. Only 27 are strong.
- **Size:** median tokens are 114 for strong, 67 for marginal and 43 for incidental. Median value is
  156, 71.5 and 51.
- **Similarity does not separate them.** Median sim is 1.0 for both strong and incidental, because
  exact-region and internal-repeat are always 1.0.
- **By tier:**
  - all 8 internal-repeat groups are incidental
  - exact-region: 7 of 39 incidental, 24 marginal
  - near-normalized: 5 of 40 incidental
  - exact-normalized: 0 incidental
- **What strong groups have that the others lack:** whole-unit matches (exact-normalized or
  near-normalized with at least 100 tokens) of functions with real control flow.
- **What marginal and incidental groups share:**
  - 3–10 line units (wrappers, trait-hook impls, test builders)
  - exact-region fragments under about 70 tokens drawn from a high-frequency idiom
  - kind→literal tables
- **Hypothesis:** a region floor of about 90 tokens combined with an idiom-frequency penalty, plus an
  internal-repeat floor above 10 tokens, would remove most of the 21 incidental groups. It would lose
  only g127 and g77 (value 47 and 64), which are strong-but-small. The coordinator should test this
  against the labels.

## Ranking quality

- **Mostly sensible.** 18 of the top 39 by value are strong fixes.
- **Inversions:**
  - **g1 at #1 (value 1566)** is five trivial test helpers, inflated by inlined callee mass. **g5** (#5,
    value 462) and **g17** are 3-line wrappers, also inflated by inlining. g2 and g4 (the real top
    findings) should lead.
  - **g77 (#77, value 64)** is the most design-relevant finding (a duplicated shim that contradicts
    CLAUDE.md), but its matched code is tiny. Value cannot see that the whole enum is duplicated.
  - **g7, g33, g36, g76, g86, g183** are test-oracle copies ranked 7–110, and g7 is at value 305.
  - Redundant sub-views are not folded into their parent group, so one family fills many slots:
    - g9 ⊂ g2
    - g56 = g15
    - g58 ⊂ g6
    - g81 ≈ g29
    - five `index_uses_only` pairs reported separately instead of one 5-member family

## Tier and classification surprises

- **`#[cfg(test)] mod tests` code inside `src/` is labelled `kind: prod`.** Examples: g1, g7, g33, g36,
  g49, g59 (inline.rs half), g65, g76, g86, g183, g244, and the server-core fixtures g148 and g210.
  The test-unit classifier evidently works per function (by name or attribute), not by enclosing
  `#[cfg(test)]` module. **This is the largest single policy leak.**
- **`examples/` is reported as prod** (26 groups touch examples/). Some are real findings (bench drift),
  but the probe scripts are pure noise.
- **Exact-region groups overlap whole-unit groups on the same pair** instead of being suppressed by
  them (g9 inside g2, g56 = g15).
- **g81 reports member spans as the entire `main` (264 and 444 lines)** for a 62-token region. Spans
  should be the region's own lines.
- **Inline-assisted `tokens`/`value` include the callee bodies,** so tiny wrappers outrank real clones
  (g1, g5, g17, g154).
