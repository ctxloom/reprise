# Dogfood labels, 2026-11-28

604 clone groups that reprise reported on two real repositories, each judged by reading the members'
source. This is the reference set for measuring reprise's precision and ranking. DECISIONS D72–D75
cite it.

## What was scanned

| Corpus | Commit | Notes |
|---|---|---|
| reprise (self-scan) | `28dc65084804a7f978ac90001d0b3b662372379d` (release/0.7) | Self-scan config excludes `benches/**` |
| ctxloom | `328f9f353b6da352729785072845f02ed1370611` (main) | Uncommitted changes were config/tooling only (`.ctxloom/*.yaml`, editor dirs), no source |

The binary that produced the labelled groups was built from reprise `28dc650`, the same tree as the
self-scan. A release/0.8 build at `ed0965991f821f2f96a037fd2bb8396fa88779d4` reproduces all 604 groups
exactly by member set.

## Reprise commits

| Tag / branch | Commit | What it is |
|---|---|---|
| `dogfood/2026-11-28-baseline` | `28dc65084804a7f978ac90001d0b3b662372379d` | The binary and tree the labels describe |
| release/0.8 merge of 0.7 | `ed0965991f821f2f96a037fd2bb8396fa88779d4` | Baseline for the precision work |
| `dogfood/2026-11-28-precision` | the commit adding this directory, on top of `168f20b12815bf178299e6ce94cee5118c2651b6` | D72–D75 landed (`EXTRACTION_VERSION` 10) |
| `measure/inline-accounting` | `c0261fc449de763e8e5cf2f38710d5576389bcf8` | Phase-1 instrumentation: `REPRISE_INLINE_*` knobs |
| `measure/internal-repeat` | `a61dfb94fceb22f5c19b27abbfc56cb1152006b8` | Phase-1 instrumentation: `REPRISE_DUMP_REPEATS`, literal census |
| `measure/near-small` | `0dbf0f36e32b29ef530e90d4a80e7ed2773918be` | Phase-1 instrumentation: `REPRISE_NEAR_FEATURES` |

The three `measure/*` branches are kept local; they carry measurement-only code not meant to land.

Bench corpus submodules at the precision commit: click `b2e30a1`, cobra `88b30ab`, curl `68720b4`,
flask `22d9247`, gin `73726dc`, redis `5a693aa`, ripgrep `af60c2d`, serde `a866b33`.

Environment: rustc/cargo 1.96.1, Linux 6.12 x86_64, 20 cores, 31 GiB, jemalloc.

## Files

- `labels/<slice>.groups.jsonl`: the judged groups (id, fingerprint, tier, value, tokens, similarity,
  members). Member paths are prefixed `ctxloom:` or `reprise:` and relative to the corpus root.
- `labels/<slice>.verdicts.jsonl`: one label per group, same order, keyed by `id` and `fp`:
  `verdict` (fix, ok, fp, unsure), `strength` (strong, marginal, incidental), `category`,
  `why_matched`, `reason`, `fix`.
- `digests/<slice>.md`: each reviewer's write-up of the patterns.
- `results/eval-base.txt` and `results/eval-final.txt`: label outcome per slice before and after
  D72–D75.
- `results/bench-mutations-final.txt`: mutation recall at the precision commit.

Slices: `reprise` (120 groups, all tiers), `ctxloom-near` (224 near-normalized), `ctxloom-other`
(260 exact-normalized, exact-region, inline-assisted, internal-repeat). They cover every main-report
group except micro exact-regions under 60 tokens.

## How the labels were made

Three Opus reviewers, one per slice, read each group's member source and labelled it independently.
`strength` answers whether a reviewer would want the finding flagged at all; `verdict` answers what
to do about it. The project owner spot-checked a sample against the source and agreed with the
reviewer in every case checked. The number checked was not recorded and no per-group human verdicts
are stored, so this is endorsement, not a measured agreement rate.

## Result

| | Strong | Marginal | Incidental |
|---|---|---|---|
| Labelled | 146 | 374 | 84 |
| Still substantial after D72–D75 | 145 | 221 | 16 |
| Demoted to micro | 1 | 134 | 16 |
| No longer reported | 0 | 19 | 52 |

The one strong group demoted is reprise `g127`, a 2-member, same-file pair of 47 tokens that no
measured signal separates from the marginal mass. Mutation recall is unchanged in every class.

## Reproducing

Check out each corpus at its commit, build reprise at the commit under test, and run
`reprise scan --format json <corpus>`. Match groups to labels by member set (file and line span), not
by group id: ids are rank positions and change whenever ranking does. Extraction is cached per file
in `<corpus>/.reprise/cache`, keyed on a hash of the sources reprise was built from (D91), so a
build from different sources never reads another's entries.
