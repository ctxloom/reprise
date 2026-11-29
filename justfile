default: test

build:
    cargo build --workspace

# Remove build artifacts (target/). The target dir is the largest disk consumer
# in a Rust checkout; this is the space-reclaim recipe. Rebuild with `just build`.
clean:
    cargo clean

# ===== Version management (versionator) =====
#
# Releases are merge-triggered: bump the version here, open a PR, merge. CI's
# version-guard rejects a stale VERSION; on merge, auto-release.yml tags
# v$VERSION and release-completer publishes the release + Homebrew cask. Do not
# tag by hand.

# Show the current release version.
show-version:
    @versionator output version

# Set the release version — the supported way to bump. Writes both VERSION
# (versionator's source of truth) and Cargo.toml, so `reprise --version` and the
# release tag always agree (the invariant ci.yml's version-guard enforces).
# Cargo.lock refreshes on the next build. Example: just set-version 0.2.0
set-version version:
    versionator set {{version}}
    sed -i -E '0,/^version = "[^"]*"$/ s//version = "{{version}}"/' Cargo.toml
    @echo 'VERSION + Cargo.toml set to {{version}}. Run `just build` to refresh Cargo.lock, then commit.'

# Validate .goreleaser.yaml only (no build).
release-check:
    goreleaser check

# Validate the release build locally without publishing: builds the targets and
# assembles the archives + cask exactly as a tag would, minus the upload.
# Catches config or cross-compile breakage before a release. Needs
# cargo-zigbuild + zig for the Linux/Windows targets.
#
# The two apple-darwin targets link natively against the macOS SDK, which zig
# lacks, so they only build on a macOS host. On any other host this recipe sets
# REPRISE_SKIP_DARWIN, which skips .goreleaser.yaml's `reprise-darwin` build
# (and with it the macOS archives and the cask's macOS entries) instead of
# failing; it says so before it starts. On macOS it builds all five targets,
# like release-dryrun.yml. CI never sets the variable.
release-snapshot:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ "$(uname -s)" != Darwin ]; then
        echo "release-snapshot: not on macOS, skipping the apple-darwin targets (REPRISE_SKIP_DARWIN=1)" >&2
        export REPRISE_SKIP_DARWIN=1
    fi
    goreleaser release --snapshot --clean --skip=publish

test:
    cargo test --workspace --all-targets

lint:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo fmt --check

fmt:
    cargo fmt

# Mutation-recall benchmark (spec §7.1) — the Phase-1/2 gate metric. Runs on the
# IR normalizer, the default since the §8 switchover.
bench-mutations:
    cargo test --test mutation_recall -- --nocapture

# Same benchmark, IR normalizer pinned explicitly (`[normalize] normalizer =
# "ir"`). Redundant with `bench-mutations` now that IR is the default, but kept
# as an explicit, self-documenting gate. The bench reads REPRISE_NORMALIZER to
# select the normalizer, so IR-path mutation recall is measured repeatably.
bench-mutations-ir:
    REPRISE_NORMALIZER=ir cargo test --test mutation_recall -- --nocapture

# Same benchmark on the still-supported historical normalizer path
# (`[normalize] normalizer = "historical"`) — keeps the historical path gated now
# that it is no longer the default, so its recall can't silently regress.
bench-mutations-historical:
    REPRISE_NORMALIZER=historical cargo test --test mutation_recall -- --nocapture

# Retrieval bake-off (docs/substantiality-metric.md §0.4): races the REAL
# `matchtree::Retriever` seam — the shipping landmark retriever over
# `matchtree::build_reps` — against canonical alternatives (minhash-lsh,
# winnowing/MOSS, sourcerer-rare) that implement the SAME trait bench-side, judged
# by a retriever-independent oracle (verify-on-union ACCEPT + synthetic mutants).
# Fidelity is automatic: the incumbent IS the production code, not a reconstruction,
# and the oracle verifies through the shipping `matchtree::verify_pair` cascade.
# Pass one root as an extra arg (default: src). Mirrors `just bench-mutations`.
bench-retrieval *ROOT:
    cargo run --release --example bakeoff -- {{ROOT}}

# Fetch the opt-in real-world benchmark corpus (benches/corpus submodules,
# pinned to release tags — see benches/corpus/README.md); not fetched on clone.
corpus-fetch:
    git submodule update --init --checkout --depth 1 -- benches/corpus

# Dogfood: the tool scans its own repo (spec §3)
scan-self:
    cargo run --release -- scan .

# Install the reprise CLI onto PATH from this checkout.
install:
    cargo install --path . --locked

# Install the two optional servers onto PATH: reprise-mcp (agent surface) and
# reprise-lsp (editor surface). The CLI needs neither; both are thin projections
# over the same library it calls.
install-servers:
    cargo install --path crates/reprise-mcp --locked
    cargo install --path crates/reprise-lsp --locked

# Portable Linux binary: musl-static via cargo-zigbuild. This is the SHIPPABLE
# build. zig supplies the musl C toolchain the tree-sitter grammars need, so the
# old "musl needs musl-tools" blocker (DECISIONS.md D34) no longer applies. The
# result has NO libc dependency and runs on ANY Linux regardless of glibc —
# unlike `just install` / `cargo build`, whose glibc-dynamic binary built on a
# newer-glibc host fails on an older image (e.g. Debian bookworm agent images).
# Requires: cargo-zigbuild + zig, and `rustup target add x86_64-unknown-linux-musl`.
build-static target="x86_64-unknown-linux-musl":
    cargo zigbuild --release --target {{target}}
    @file target/{{target}}/release/reprise | grep -q "statically linked" && echo "OK: {{target}} is statically linked" || { echo "ERROR: {{target}} is not static"; exit 1; }

# Build the musl-static binary and install it onto PATH (${CARGO_HOME:-~/.cargo}/bin),
# overwriting any glibc-dynamic `just install` build. Use this to bundle reprise
# into a host/image that may have an older glibc than the build host.
install-static: build-static
    install -m 0755 target/x86_64-unknown-linux-musl/release/reprise "${CARGO_HOME:-$HOME/.cargo}/bin/reprise"
    @echo "Installed musl-static reprise to ${CARGO_HOME:-$HOME/.cargo}/bin/reprise"

# Mutation-test one metrics module (cargo-mutants). Coverage says a line ran;
# mutation says a test would have noticed if it were wrong — which is the only
# thing that separates a real assertion from a plausible-looking one.
#
# Runs `--in-place` inside a disposable detached worktree, per CLAUDE.md. That
# worktree shares .git and holds only source, so cargo-mutants mutates it
# directly instead of copying the whole target tree per job — the copying
# variant filled a tmpfs and took unrelated tooling down with it.
#
# ONE module per invocation, on purpose: the whole metrics set exceeds the
# harness's background-command duration limit, and a killed combined run yields
# no number at all — per-module runs each leave a result behind.
#
# Cleanup runs at START, not only in a trap. A trap does not run on SIGKILL
# (the same reason `reprise check` must not rely on Drop to remove its state),
# and a killed run leaves the scratch worktree behind, which made the NEXT run
# fail with "already exists" rather than simply reusing it.
#
# The scratch worktree lives under $HOME, NOT /tmp. /tmp here is a 16G tmpfs
# with only a few GB free; a full target build in the worktree (~6G) overflows
# it as "No space left on device". $HOME is a real 588G disk. Override the base
# with REPRISE_MUTANTS_DIR if $HOME is ever the constrained one.
# TWO failure modes worth knowing, both silent:
#  1. The scratch worktree is built from HEAD, so UNCOMMITTED tests are invisible
#     here. Adding tests and re-running without committing reports the SAME score,
#     which reads as "my tests killed nothing" rather than "cargo never saw them".
#  2. Two of these must not run concurrently: each does `git worktree prune`, which
#     can remove the other's in-use worktree and kill it mid-run. Run them serially.
mutants-metrics module:
    #!/usr/bin/env bash
    set -euo pipefail
    slug="{{ replace(module, "/", "-") }}"
    base="${REPRISE_MUTANTS_DIR:-${HOME}/.cache/reprise-mutants-worktrees}"
    mkdir -p "$base"
    tree="${base}/${slug}"
    log="${HOME}/.cache/reprise-mutants-${slug}.log"
    mkdir -p "$(dirname "$log")"
    git worktree remove --force "$tree" 2>/dev/null || true
    rm -rf "$tree"
    git worktree prune
    git worktree add --detach --force "$tree" HEAD
    trap 'git worktree remove --force "$tree" 2>/dev/null || true; rm -rf "$tree"' EXIT
    cargo mutants -d "$tree" --in-place --timeout 120 -f "{{ module }}" -- --lib 2>&1 | tee "$log"
    echo "log: $log"

# S0.2/S0.3 measurement harness (gates WP6). Needs a FULL-HISTORY clone
# outside the repo (the corpus submodules are shallow by design). Reports
# within-run ratios against an interleaved control — wall drifts +/-50% here.
s0-history repo n="100":
    cargo run --release --example s0_history -- {{ repo }} {{ n }}

# S0.1 resolver-accuracy harness (gates each language's Tier-2 resolver). The
# oracle runs HERE only (D-M1): `go list` for Go. Needs the toolchain + network.
s0-resolution lang repo:
    cargo run --release --example s0_resolution -- {{ lang }} {{ repo }}
