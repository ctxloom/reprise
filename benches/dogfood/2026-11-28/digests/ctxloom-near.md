# ctxloom — near-normalized slice (224 groups): review digest

Labels are in `ctxloom-near.verdicts.jsonl`, one line per group, in input order. I read the source of every
group: all members for 2–3-member groups, and the first two plus the last for larger ones.
Everything below about *why* reprise matched, and about what to change in the detector, is a
**hypothesis drawn from the labels, not a measurement.**

## Counts

| verdict | n | | strength | n |
|---|---|---|---|---|
| fix | 68 | | strong | 31 |
| ok | 141 | | marginal | 178 |
| fp | 15 | | incidental | 15 |

Category × verdict:

| category | fix | ok | fp |
|---|---|---|---|
| trait-impl-boilerplate | – | 48 | 1 |
| test-fixture-dup | 14 | 36 | – |
| copy-paste-logic | 32 | – | – |
| tiny-idiom | – | 27 | 5 |
| test-setup-boilerplate | 4 | 14 | – |
| missing-helper | 13 | – | – |
| match-arm-table | – | – | 8 |
| same-shape-different-meaning | – | 8 | – |
| serde-or-derive-like | – | 5 | 1 |
| per-language-copy | 5 | – | – |
| error-mapping-boilerplate | – | 2 | – |
| clap-or-builder-chain | – | 1 | – |

Of the 68 `fix` groups, 31 are strong and 37 are marginal (worth doing, but small payoff).

## Incidental patterns (what reprise keys on, and what might stop it)

1. **`Diagnostic::code` match tables** (`match-arm-table`, 8 fp: g38, g208, g228, g426, g496, g561, plus the
   proto-enum converters g175 and the verb-dispatch tables g189). The template is `matches self match_pattern
   macro_invocation` ×N. Literal normalization erases the `code!("...")` strings, and those strings are the whole
   content of the unit. What is left is the shape the trait forces.
   *Hypothesis:* treat a unit whose arms are all `pattern => literal/macro(literal)` as a table, and either
   exclude it or require its literals to match. Another option: count literals erased by normalization as
   divergence when they make up more than ~50% of the leaf tokens. 6 of these 8 also got the 1.5× cross-area
   bonus (see Ranking).
2. **Shape forced by a type or trait** (`trait-impl-boilerplate`, `serde-or-derive-like`, most `tiny-idiom`,
   ~80 groups, nearly all ok/marginal). Examples:
   - test-fake trait methods: g116, g251, g323, g327, g526
   - a struct literal of the same proto type: g15, g132, g148
   - inverse conversions A→B and B→A, which are mirror images and not the same code: g79, g183, g332, g340, g903
   - serde map vs seq: g404 (fp)

   Anti-unification matches them because the field names and the method-call skeleton line up exactly.
   *Hypotheses:*
   - Demote groups whose members are bodies of **methods of the same trait impl** (`fn code`, `fn serialize`,
     fake `async fn get_x`).
   - Demote a conversion pair whose source and target types are swapped.
   - Down-rank struct-literal-only units (template is just `struct_expression`) unless they score sim ≥ 0.95
     and tokens ≥ 100.
3. **Tiny idioms across crates** (g52 `for x in [..] { assert!() }`, g296/g451 flavor matches, g433
   extract-or-panic, g467 command+args literals, g988 the named constructors of one type). These are all
   ≤ 50 tokens.
   *Hypothesis:* raise the near-tier floor to about 50 normalized tokens, or scale value by
   `max(0, tokens − 40)`. At tokens < 40, none of my 53 groups was strong.

## Legitimate duplication worth acting on (ranked)

1. **CommandBook fact/command builders** (g5, g27, g40, g100): the same 15-line nested CommandBook is built
   by hand in 6+ crates, in prod and in tests. Extract `fact_book(cover, any, external_id, description)` and
   `command_book(cover, any)`. A related small one is the uuid-to-text chain (g305).
2. **Parallel fragment/command handlers in library-api** (g65, g73, g143, g236 strong; g151, g184, g194,
   g311, g288, g583, g652 marginal). served_writes.rs, resources.rs and reads.rs carry about 11 fragment
   vs command pairs. Make the item handlers generic over `ItemKind`, starting with create/update `plan` and
   `respond`.
3. **engine-claude vs engine-opencode copies** (g60 keep_stderr, g78 user_base, g69 the end/terminate loop,
   g86 + g1629 the conversation queue and undelivered drain). Extract a shared engine-support crate.
4. **g88**: one_shot and interactive are 99% the same. Pass the final step as a closure.
5. **g47**: two recursive `collect` dir walkers in deps-files. Extract one `walk`.
6. **g186**: watch_run and watch_session use the same blocking-iterator-to-stream bridge. Make it generic.
7. **g96** record/observe should go through `serve_fact`, and **g113** observation_key/listing_key share a
   hashing loop that should be `hash_paths`.
8. **The duplicated fake Surface** (g30 plan, g95 decode) between surface-cli's test world and
   setup-application's fakes.rs. Keep one fake.
9. **Test support for the angzarr harness:**
   - g11: rejection unwrapping
   - g12, g85, g408: the Registry + Harness constructor
   - g18, g51: event_book plus after_tombstone, copied across read-model tests
10. **Byte-identical test helpers:**
    - g31: message_vars
    - g22: three `asked` copies
    - g87: a nested walk, twice in one file
    - g131: session-events
    - g178: the git fixture
    - g107: the fake commit/delete

## Sensitivity

**86% of my groups are marginal or incidental** (193/224; only 31 are strong). The main separator is size:

| tokens | strong | marginal | incidental |
|---|---|---|---|
| < 40 | 0 | 48 | 5 |
| 40–60 | 2 | 79 | 8 |
| 60–100 | 12 | 45 | 2 |
| ≥ 100 | 17 | 6 | 0 |

Medians: strong groups have tok 106 / sim 0.957; marginal 48 / 0.901; incidental 42 / 0.883.

Similarity helps but is weaker. 18 of the 31 strong groups have sim ≥ 0.95, yet 50 marginal groups do too:
small 2-member boilerplate pairs often reach sim 0.97–0.99.

What strong groups have that marginal ones lack:
- **logic beyond one call:** a loop, a match plus construction, a multi-step sequence
- **most members in one crate or one file, or byte-identical across crates**, rather than the same *shape*
  over different callees

Marginal groups are mostly thin glue (2–4 statements forwarding to a helper that already exists) or test
fakes and fixtures.

*Hypothesis:* a near-tier floor of ~60 tokens would remove 142 groups and lose 2 strong ones (g186 at
93 tokens would survive). A floor of ~100 would keep 17 of the 31 strong groups and cut the report by about 90%.

Test code is 116/224 groups (101 of them marginal). Of the 31 strong groups, 11 are test code. A
`--no-tests` default, or a separate test section, would cut noise roughly in half.

## Ranking quality

Value works out to `tokens × (members−1) × (1.5 if the group spans more than one area else 1.0)`. I derived
this from the input; every group fits it except three.

- **Member-count inflation:**
  - g9 (#3, value 528) is 13 three-line forwarding methods, marginal.
  - g19 (#9, 333) is 10 refuse! handlers, marginal.
  - g7 (#2, 555) is a 5-line NotFound idiom, marginal.

  All three outrank g65/g73 (strong, ~150 tokens, value 155/147 at #27/#33) and g88 (strong, value 124,
  #42). Multiplying by (n−1) rewards many copies of something small.
- **Cross-area bonus inflation:** 10 of the 15 incidental groups received the 1.5× bonus. Code tables in two
  crates are exactly what that bonus amplifies.
- **Weak ordering overall:** the top 20 hold 10 strong groups, and strong groups appear down to position 96
  (g236). Some strong groups rank low: g186 #76, g178 #73, g131 #56.

*Hypothesis:* use `tokens × log2(members) × sim²` with no area bonus. Alternatively, apply the area bonus
only when the members are byte-identical (sim ≥ 0.98).

## Surprises in tier assignment

- **`fakes.rs` counts as prod.** setup-application, run-launcher, deps-application and
  library-application keep fakes in `src/fakes.rs`, so groups such as g30, g95, g107, g610 and g760 get
  kind prod or mixed even though they are test doubles. The test classifier keys on `.test.rs`, and should
  also recognize `fakes.rs` (and `#[cfg(test)]`/feature-gated modules).
- **One parallel structure is reported as many pairs.** The fragment/command family alone is about 11
  separate 2-member groups. The `related` field links some of them, but the report shows no merged cluster,
  so the most important refactor (generic item handlers) never appears as one finding. The same happens to
  the CommandBook family (4 groups) and the engine family (5 groups).
- **Same-file sibling pairs are a large share of the report** (served_writes.rs, session_client.rs,
  caller.rs, gherkin_*.test.rs). They are real, but a reviewer would want them per file, not per pair.
- **Tests that re-implement prod** (g451 file_url_of, g121 purge fake) are a useful finding, and reprise
  surfaces them only incidentally.
