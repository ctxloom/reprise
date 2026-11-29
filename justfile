default: test

build:
    cargo build --workspace

# The build measurement scans and benches run; `just build` covers the servers.
# Optimized CLI binary at target/release/reprise.
build-release:
    cargo build --release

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

# Mutation-recall benchmark (spec §7.1) — the Phase-1/2/3 gate metric, with a
# per-language breakdown: Rust, Python, Go and C seeds lower to the IR, TypeScript
# and Kotlin seeds through their historical profiles.
bench-mutations:
    cargo test --test mutation_recall -- --nocapture

# Retrieval bake-off (docs/substantiality-metric.md §0.4): races the REAL
# `matchtree::Retriever` seam — the shipping landmark retriever over
# `matchtree::build_reps` — against canonical alternatives (minhash-lsh,
# winnowing/MOSS, sourcerer-rare) that implement the SAME trait bench-side, judged
# by a retriever-independent oracle (verify-on-union ACCEPT + synthetic mutants).
# Fidelity is automatic: the incumbent IS the production code, not a reconstruction,
# and the oracle verifies through the shipping `matchtree::verify_pair` cascade.
# Pass one root (default: src). Mirrors `just bench-mutations`.
bench-retrieval ROOT="src":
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

# Coverage says a line ran; mutation says a test would have noticed if it were
# wrong, which is the only thing that separates a real assertion from a
# plausible-looking one.
#
# cherenkov builds the test binaries once and applies each mutant under gdb,
# so it writes no source file: it runs in this checkout, and uncommitted tests
# count. .cargo/mutants.toml scopes it (every test of the workspace, tests/
# included; no fixtures). A mutant of path-building code can make a test write
# into the checkout: cherenkov names every path a run wrote, so check
# `git status` after a run. Extra ARGS go to `cherenkov run` (`--test NAME`,
# `--in-diff FILE`, `--format json`).
#
# MUTANTS_JOBS (default 2) bounds the workers; four overran a 16 GB cap on a
# whole-crate run. A one-module run peaks near 15 GB even at 2 (D85).
#
# Verdicts go to .cherenkov/verdicts/<glob>.jsonl, one file per glob, committed:
# one sorted line per mutant with no time or run id, so a test change that
# kills or loses a mutant shows as that line in the diff. The run store
# (.cherenkov/store/runs.sqlite) is cherenkov's own and git-ignored: a killed
# run is carried on by the next `just mutants` of the same GLOB, which does not
# rerun the mutants already decided.
#
# Mutation-test reprise's tests (cherenkov) on the files GLOB matches: `just mutants src/metrics/graph.rs`
mutants glob *args:
    #!/usr/bin/env bash
    set -euo pipefail
    slug="{{ replace(replace(replace(glob, "/", "-"), "*", "_"), "{", "_") }}"
    mkdir -p .cherenkov/verdicts
    cherenkov run . -f "{{ glob }}" --jobs "${MUTANTS_JOBS:-2}" \
        --store .cherenkov/store/runs.sqlite \
        --verdicts ".cherenkov/verdicts/${slug}.jsonl" {{ args }}

# S0.2/S0.3 measurement harness (gates WP6). Needs a FULL-HISTORY clone
# outside the repo (the corpus submodules are shallow by design). Reports
# within-run ratios against an interleaved control — wall drifts +/-50% here.
s0-history repo n="100":
    cargo run --release --example s0_history -- {{ repo }} {{ n }}

# S0.1 resolver-accuracy harness (gates each language's Tier-2 resolver). The
# oracle runs HERE only (D-M1): `go list` for Go. Needs the toolchain + network.
s0-resolution lang repo:
    cargo run --release --example s0_resolution -- {{ lang }} {{ repo }}
