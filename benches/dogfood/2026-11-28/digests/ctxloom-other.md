# ctxloom: exact-normalized / exact-region / inline-assisted / internal-repeat (260 groups)

Verdicts: `scratch:review/agents/ctxloom-other.verdicts.jsonl`. I judged every group by reading member source; the template alone was not enough.

## Counts

| verdict | n | | strength | n |
|---|---|---|---|---|
| fix | 155 | | strong | 88 |
| ok | 52 | | marginal | 124 |
| fp | 53 | | incidental | 48 |

**Tier × verdict / strength**

| tier | n | fix | ok | fp | strong | marginal | incidental |
|---|---|---|---|---|---|---|---|
| exact-normalized | 98 | 82 | 11 | 5 | 64 | 32 | 2 |
| exact-region | 96 | 67 | 28 | 1 | 24 | 71 | 1 |
| inline-assisted | 53 | 6 | 13 | 34 | **0** | 21 | 32 |
| internal-repeat | 13 | 0 | 0 | 13 | 0 | 0 | 13 |

**Category × verdict**

| category | fix | ok | fp |
|---|---|---|---|
| copy-paste-logic | 78 | | |
| test-fixture-dup | 43 | 15 | 6 |
| shared-callee-mass | 1 | 1 | 32 |
| tiny-idiom | | 9 | 9 |
| trait-impl-boilerplate | 2 | 10 | |
| per-language-copy (claude vs opencode engine) | 10 | 2 | |
| missing-helper | 10 | | |
| test-setup-boilerplate | 5 | 4 | |
| error-mapping-boilerplate | 6 | | |
| same-shape-different-meaning | | 6 | 2 |
| match-arm-table | | 3 | 3 |
| clap-or-builder-chain | | 2 | 1 |

## Incidental patterns (what reprise keys on → detector change, all hypotheses)

1. **shared-callee-mass in inline-assisted (32 fp; the tier has 0 strong).**
   - *What it keys on:* gherkin step functions of 2–4 lines that each call the same helper (`settle_mark`/`next_line`, `first`/`screen`, `engine_calls`, `run_now`/`env_of`, `in_home`, `launched_idle`). Once the helper is inlined, its body is ~80–95% of the aligned tokens. The callers' own differing lines become a few holes, and sim lands around 0.83–0.99.
   - *Examples:* g6, g14, g17, g43 (sim 0.987 for two 2-line steps), g8, g35, g94.
   - *Change:* compute sim and value on **caller-own tokens only**: discount inlined spans, or require the caller-own residue to align at ≥ X tokens. Alternatively, drop an inline-assisted group when every member inlined the same callee set, since that is the case where the shared code has already been factored out. Even g1, whose real duplication is the 3-line add/commit/push trio of `git_in` calls, gets value 1850 from `git_in`'s env-scrubbing body inlined three times.
2. **internal-repeat on literal tables (13/13 fp).**
   - *What it keys on:* consecutive `out.extend(N.to_le_bytes())` zip-header writes (g780, g781, g1364, g1630) and consecutive `project.write(path, literal)` fixture writes (g1362, g1363, g1627, g1631, g1632). Literal erasure makes every line identical. Also 3× `let x = Mutex::new(Vec::new())` (g1633) and 3× `os.path.join` (g1628).
   - *Change:* don't count a repeat whose per-repetition template is ≤ ~12 tokens and differs only in erased literals. Or keep literal-class identity (int vs str) plus a literal-diversity check.
3. **Literal/identifier erasure hiding the decisive difference.**
   - g1128: `trusted: true` vs `trusted: false` is the whole meaning of grant vs revoke.
   - g664: two `Report`→string matches returning different strings.
   - g277: two different clap `Arg` chains.
   - g1634, g939: fixtures that differ only in data.
   - *Change:* for exact-normalized groups of ≤ ~40 tokens, require that some literal be shared, or keep bool literals unerased.
4. **Variant-extractor / dispatch shapes (match-arm-table).**
   - *What it keys on:* "match X { Variant(v) => v, other => panic! }" for different variants (g667, g1176), and per-RPC `setup_read`/`deps_write`/`foreign_write` dispatchers (g72, g278, g309).
   - These are real but idiomatic. They need a small floor or a down-weight, not removal.

## Legitimate duplication worth acting on (ranked by my judgment of payoff)

1. **Engine copies (claude vs opencode), prod, ~12 groups:** g76 `compact`, g115/g318 `TurnRequest` from `ChildSpec`, g133 `signal_of` (×3), g136 `watch`, g155/g214 child start/teardown, g255 `not_started`, g375 `bounded`, g406 `hold_steer`, g306 status classification, g232 summary table.
   - Fix: a shared engine child/codec crate.
2. **surface-cli test world duplicating setup-application fakes:** g20 `deliver` (45 lines), g102 `release`, g200 `bundles`, g243 `world_of`, g469 `claimed`.
   - Fix: reuse the setup-application fakes behind a test-support feature.
3. **`message_vars` ×6 across error tests:** g4, g55, g260.
   - Fix: one shared i18n test helper.
4. **The angzarr test-support crate that doesn't exist:**
   - `fact_book` (g16, g99, g307, g312), `event_any` ×5 (g29), `command_book` (g165), `book` (g13, g176), fake `events`/`pages` stores (g103, g135), `said` (g25), `purge` (g110), noop-waker `now`/`ready` (g32, g247), `root_of` prod ×3 (g117), `steps` (g153), `bug` ×3 prod (g54).
5. **Skip guard ×22** (g2) plus `fs()` ×5 (g36): add `skip_unless_unix(reason)` to a test-support crate.
6. **Prod logic copies inside one crate:**
   - g122 `foreign_site`==`write_site`
   - g112 / g235 `forget_ended` and the event cursor shared by one_shot/terminal
   - g242 `prune` vs `prunable`
   - g217 percent-decode
   - g216 LCS diff in two crates
   - g82 map diff
   - g252 item body lookup
   - g419 / g414 name parsers
   - g437 record name sanitizer
3. **Safety-relevant prod copies:** g197 `climbs` (path-escape check, two crates), g229 env-name validator, g303 `runnable`.
   - Fix: one path-safety module and one validator.
8. **Wiring client prologue:** g90, g164, g302 (runtime, `Reach`, and `Asked` built identically in frontend.rs and oneshot.rs).
9. **ctxloom bin test harness:**
   - scrubbed child `Command` ×4 (g74, g92, g282)
   - `binary()` locator (g137)
   - `run_now` ×3 (g167)
   - env-pairs conversion everywhere (g106, g138, g205)
   - `git()` runners in 4+ files (g146, g213)
10. **Tests re-implementing prod mappings instead of calling them:** g159, g179, g215. Each test is an oracle that drifts silently.

## Sensitivity

- 172 of 260 groups (66%) are marginal or incidental: 124 marginal and 48 incidental.
- **Incidental groups come almost entirely from two tiers:** inline-assisted (32) and internal-repeat (13). Only 3 are exact. Median sim for incidental groups is 0.91, against 1.0 for the others.
- **Size does not separate the classes.** Median tokens is 66 for strong, 66 for marginal and 64 for incidental. A token floor alone won't fix this.
- **Strong groups:** exact-normalized whole units (64 of 98) or exact-region of ≥ ~90 tokens; usually across two crates or files; helper or fixture functions rather than step or test bodies.
- **Marginal groups:** mostly exact-region at 60–75 tokens (71 of 96 regions are marginal). They are struct-literal fixtures, `Ports{..}`/`UseCases{..}` arrange blocks, builder chains, loop headers, and per-handler aggregate boilerplate (`record(live(..).map(Event{..}))`).
- **Hypothesis 1:** a region floor near 85–90 tokens would turn many marginal regions into drops while keeping most strong ones (several strong regions are 60–75 tokens, e.g. g145, g196, g216).
- **Hypothesis 2:** a stronger lever is to exclude inline-assisted groups whose caller-own residue is under ~30 tokens.

## Ranking quality

- **Value order is poor at the top.**
  - Of the top 10 by value, 7 are inline-assisted, and 5 of those are fp/incidental (g6, g8, g14, g17, plus g1 inflated to 1850 by `git_in`).
  - The clearly best findings sit below them: g4 `message_vars` (792), g2 ×22 skip guard (1291), g16, g20, g25.
- **Named inversions:**
  - g1 (1850, marginal) > g2 (1291, strong)
  - g3 (965, ok/marginal aggregate boilerplate) > g4 (792, strong)
  - g6 / g8 (~555, incidental) > g16 (337, strong) and g20 (324, strong)
  - g14 / g17 (~350, incidental) > g20
  - **g43 (189, incidental) > g77 / g82 / g90 (prod copies, 124–141)**
- **Cause:** inline-assisted value counts inlined callee tokens × members. It should count caller-own tokens.
- From rank ~50 down, order is reasonable. The tail (internal-repeat at 20–42) is correctly low but shouldn't appear at all.

## Tier assignment / surprises

- **Test code in the main report.** 153 of my 260 groups are all-`*.test.rs` (path-based `kind=test`). Reprise sent them to main, not to `test_groups`. See the next section.
- **Duplicate reports of one duplication:**
  - g128/g129: the same nested `walk`, reported once as a unit and again as a region of its enclosing `files_at`.
  - g139/g271: one pair split into two regions.
  - g74/g92/g282: one copied block reported pairwise across three files.
  - g172/g188: one prologue.
  - Region dedup is per file pair and per covering span (`lib.rs` around `regions_by_pair`), so an N-way copy becomes N·(N−1)/2 groups. There is also no exact-vs-region cross-check for nested fns.
- **Mixed test/prod groups** (g159, g179, g215, g181, g739) are reported as main. That is correct by spec (PLAN.md:121), and these were among the more useful findings.

## Test classification: deliberate policy or gap? → a classification gap

- **Routing (`src/lib.rs` ~1186–1298).**
  - `push_policied(g, is_test_group, ..)` sends a group to `test_groups` only when `config.tests.mode == "separate"` (the default, `src/config.rs:197`) and `is_test_group` is true.
  - `is_test_group` is `all_test(members)`: every member unit has `Unit::is_test`.
  - Regions use `units[ua].is_test && units[ub].is_test`, and internal repeats use `test_unit_key_index`.
- **Classification for Rust** (`frontend/rust.rs::unit_is_test`, mirrored in `lang/rust.rs::unit_is_test`): a unit is a test only if one of these holds:
  - its name starts with `test_`;
  - `lang::path_is_testy(path)`, i.e. some path component is exactly `tests`, `test` or `testing`;
  - an `attribute_item` directly before the fn contains "test" or "bench" (`#[test]`, `#[tokio::test]`, `#[cfg(test)]`).
- **Why ctxloom's helpers miss all three:**
  - The **file name is never checked for Rust.** TypeScript checks `.test.`/`.spec.` (`lang/typescript.rs:299`) and Go checks `_test.go`, but Rust has no `.test.rs` or `_test.rs` rule.
  - The **enclosing module's `#[cfg(test)]` is never considered.** ctxloom's `#[cfg(test)] #[path = "foo.test.rs"] mod tests;` puts the attribute on the `mod` declaration in another file. Even an inline `#[cfg(test)] mod tests { fn helper() {} }` doesn't count, because the sibling-attribute walk only looks at attributes directly on the fn.
- **Result:** helper and fixture fns (`runs_scripts`, `message_vars`, `fact_book`, gherkin step fns, which use cucumber attributes like `#[given]`/`#[then]` without "test") are `is_test = false`. Their groups fail `all_test` and land in main.
- **Which `.test.rs` groups do reach the test section:** only those whose members all carry `#[test]` or a `test_` name. That explains the split the human saw: real `#[test]` bodies go to the test section, while their helpers stay in main.
- **Policy says otherwise.**
  - PLAN.md:121 defines test policy over "units recognized as tests (`#[test]`… `tests/` paths)". It deliberately keeps *test-vs-prod* findings in main.
  - It says nothing about wanting test *helpers* in main. Its rationale ("legitimately repetitive… would otherwise dominate the report") applies to them most of all: 153 of my groups.
  - So this is a recognition gap in the Rust frontend, not policy. It is also a cross-language inconsistency: TypeScript and Go classify by test-file naming, Rust doesn't.
- **Candidate fix (hypothesis, unmeasured):** mark a Rust unit as a test when it sits inside a `#[cfg(test)]` module, or in a file whose stem ends in `.test`/`_test`/`_tests`. The second check is cheap and syntactic, and would also catch ctxloom's `#[path]` layout.
- **Caveat:** many of the best findings here are test-helper duplication across crates (fact_book, event_any, the skip guard). Moving them to the separate test section hides them from main, which is the intended policy. Whether helper duplication deserves main-report visibility is a policy call for the owner.
