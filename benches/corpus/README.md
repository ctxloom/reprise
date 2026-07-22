# benches/corpus — opt-in real-world benchmark corpus

External repositories used as a large real-world corpus for benchmarking
reprise. Each is a git submodule pinned to a recent stable release tag; the
tag (and the URL it resolves against) is recorded per entry in `.gitmodules`,
and the pinned commit is the usual gitlink.

Content is **opt-in**: a normal clone of reprise does not fetch it (the
entries are `update = none`, so even `--recurse-submodules` skips them).
Fetch it, shallow, with:

    just corpus-fetch

Hygiene: reprise.toml's `[scan] exclude = ["benches/**"]` keeps self-scans
(`just scan-self`) clean of the corpus, and the test suite reads only
`benches/wild` and `benches/mutations`, so `just test` never touches it.

Licensing: nothing here is vendored or redistributed — the submodules are
pointers to the upstream projects, and all content remains under its
upstream license (see each project's own LICENSE).

## Coverage invariant: at least two repositories per language

Every language measured against this corpus needs **two or more** repositories.
One repository cannot distinguish a property of the language from a property of
that project's house style, so a single-repo accuracy or cohesion number is not
a measurement of the language at all.

Current pairs: Rust — ripgrep, serde. Python — flask, click. Go — gin, cobra.
C — redis, curl.

**redis carries vendored third-party sources under `deps/`** (jemalloc, lua, and
others). Any harness measuring layout, cohesion, or resolution accuracy must
exclude that subtree: it is neither redis's code nor representative of the
language's conventions, and counting it corrupts both the numerator and the
denominator.
