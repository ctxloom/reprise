use anyhow::bail;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

// INVARIANT: jemalloc is the global allocator wherever it builds AND has been
// measured; Windows and macOS use the system allocator. ONE allocator on every
// platform that can build it, so the dev/CI build and the shipped binary share an
// allocator. That uniformity is the point: a per-target allocator gate means the memory
// profile every budget is reasoned from belongs to a build no user runs.
//
// Two independent, separately-measured reasons to want jemalloc at all:
//
//  1. musl: the default musl allocator is ~16x slower than glibc under the
//     rayon-parallel scan (77s vs 4.7s on the 500k perf corpus). Linux ships
//     musl-static (D42), so musl MUST keep jemalloc.
//
//  2. glibc: glibc malloc cannot give back the trees the memory gate frees. Extraction
//     packs ~12.7 GB of `NormNode` (64 B each) into rayon's per-thread arenas as
//     MILLIONS of small chunks; the gate then spills the trees and frees them, leaving
//     ~8.7 GB of free chunks (18.3 M of them at drivers/ scale) scattered MID-ARENA — so
//     almost no page is wholly free and `malloc_trim` reclaims ~nothing. The near tier
//     then asks for LARGE contiguous Vecs (the landmark entries/events), which exceed the
//     mmap threshold and are served by FRESH mmap rather than out of that 8.7 GB — the
//     freed memory is the wrong SHAPE to satisfy the new demand, so both are resident at
//     once. jemalloc's arena/extent reclaim returns it, measured at drivers/ scale
//     (interleaved): peak RSS 22.70 GB -> 15.37 GB (-7.33 GB, -32%) AND wall -29%.
//     Output identical.
//
// jemalloc measured strictly better than mimalloc on both drivers/ and fs/, with no
// fs-scale regression — hence jemalloc, not mimalloc, wherever it builds.
//
// Windows is excluded, not by choice: tikv-jemalloc-sys fails to build for
// x86_64-pc-windows-gnu (reprise's shipped Windows target) — confirmed by attempting
// it — mirroring long-unresolved upstream Windows gaps in jemalloc itself. Windows
// keeps the system allocator.
//
// macOS is excluded, not by choice: tikv-jemalloc-sys does not cross-compile for
// either apple-darwin target under cargo-zigbuild (the darwin release toolchain
// when this was decided; darwin now builds natively on a macOS runner, where
// jemalloc is untried) — its configure step fails on a missing `sys/syscall.h`. macOS keeps the system
// allocator, which is UNMEASURED on reprise's workload (a follow-up measures it).
//
// A Windows or macOS memory figure is therefore NOT comparable to a jemalloc target's.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[derive(Parser)]
#[command(
    name = "reprise",
    version,
    about = "Code duplicate detection: repo scans and PR-time drift gating"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Full-repo scan: ranked report of duplicate groups.
    Scan {
        /// Repository root or directory to scan.
        path: PathBuf,
        /// Output format: terminal | json | sarif | cpd | jscpd.
        #[arg(long, default_value = "terminal")]
        format: String,
        /// Show at most N groups in terminal output; 0 shows all
        /// (config: [report] top, default 20).
        #[arg(long)]
        top: Option<usize>,
        /// Also show weak-similarity findings and the full test/api-profile
        /// sections (all suspicion-only; never fail CI).
        #[arg(long)]
        verbose: bool,
    },
    /// PR mode: findings involving units changed since a git ref fail CI
    /// unless present-and-unworsened in the base ref's own scan; partial
    /// edits of known duplicate groups surface as inconsistent-update
    /// findings (spec §6). The base ref IS the baseline (D40): pin one in
    /// [baseline] ref for a persistent acceptance point.
    #[command(after_help = CHECK_EXIT_CODES)]
    Check {
        /// Repository root or directory to scan.
        path: PathBuf,
        /// Git ref to diff against and to scan for base state (e.g.
        /// origin/main, HEAD~1, a pinned tag/sha). Defaults to [baseline] ref.
        #[arg(long)]
        base: Option<String>,
        /// Minimum tier that fails CI (inconsistent-update, exact-normalized,
        /// internal-repeat, exact-region, near-normalized, inline-assisted,
        /// or none). Overrides [report] fail_on (default exact-normalized).
        #[arg(long)]
        fail_on: Option<String>,
        /// Output format: terminal | json | sarif | cpd | jscpd.
        #[arg(long, default_value = "terminal")]
        format: String,
        /// Dump each member's actual source under its file:line reference.
        #[arg(long)]
        verbose: bool,
    },
    /// Structural metrics: LCOM4 cohesion per container, and dependency-graph
    /// coupling (Martin Ca/Ce/I/A/D, cycles, propagation cost) per LANGUAGE
    /// partition at that language's native granularity — Go by package
    /// directory, everyone else by file. Report-only: exits 0 or 2, never 1.
    /// Metrics is not a CI gate.
    Metrics {
        /// Repository root or directory to measure.
        path: PathBuf,
        /// Output format: terminal | json. The clone-report interchange formats
        /// (sarif/cpd/jscpd) describe duplicate findings and have no place to
        /// put a coupling metric.
        #[arg(long, default_value = "terminal")]
        format: String,
        /// Show at most N rows per ranked list; 0 shows all
        /// (config: [report] top, default 20).
        #[arg(long)]
        top: Option<usize>,
        /// Measure a committed tree instead of the working copy. Read straight
        /// from the object store — no checkout, no worktree, nothing left in
        /// the scanned repo.
        #[arg(long)]
        at: Option<String>,
        /// Walk the last N first-parent commits from HEAD and record a
        /// per-commit metric series (clamped to config: [metrics]
        /// history_max_commits, default 500). Off by default: a plain
        /// `reprise metrics` never pays a multi-commit walk's cost.
        #[arg(long)]
        history: Option<u32>,
        /// Compare three views of "these files belong together" per language
        /// partition — static dependency edges, co-change (git history), and
        /// clone-group membership — and report where they disagree. A
        /// HYPOTHESIS, not a scored metric (no build gate depends on it): off
        /// by default because it pays for a full clone scan plus a co-change
        /// walk, on top of the plain report's cost.
        #[arg(long)]
        layers: bool,
    },
    /// Print this binary's name and version.
    Version {
        /// Output format: terminal | json.
        #[arg(long, default_value = "terminal")]
        format: String,
    },
}

/// Exit-code epilogue for `check` help (spec §8 / DECISIONS.md D20f, D33).
const CHECK_EXIT_CODES: &str = "\
Exit codes:
  0  clean — no findings at or above --fail-on
  1  findings at or above --fail-on (CI should fail)
  2  usage or runtime error (bad flag, unknown format, missing git ref)";

/// Print to stdout, treating a closed pipe (`reprise scan | head`) as terminal. On a
/// broken pipe the process exits with `broken_pipe_code` — 0 for `scan` (always clean),
/// but the COMPUTED gate code for `check`, so `reprise check … | head` closing the pipe
/// can never silently mask a CI-failing gate (spec §8 exit contract).
fn emit(text: &str, broken_pipe_code: i32) -> anyhow::Result<()> {
    use std::io::Write;
    match std::io::stdout().write_all(text.as_bytes()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            std::process::exit(broken_pipe_code)
        }
        result => Ok(result?),
    }
}

/// The ctxloom family's companion-version contract: every binary in the family
/// answers `<binary> version --format json` with exactly {"name","version"} and
/// NOTHING else on stdout, because ctxloom inventories its companions at boot by
/// parsing that stream as one JSON document — a banner or a log line breaks the
/// probe. `terminal` reproduces clap's own `--version` rendering (`{name}
/// {version}`) so the two renderings can never disagree, and both read the single
/// source of truth for the value, CARGO_PKG_VERSION.
fn render_version(format: &str) -> anyhow::Result<String> {
    #[derive(serde::Serialize)]
    struct Info<'a> {
        name: &'a str,
        version: &'a str,
    }
    let info = Info {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
    };
    match format {
        "terminal" => Ok(format!("{} {}\n", info.name, info.version)),
        "json" => Ok(format!("{}\n", serde_json::to_string(&info)?)),
        other => bail!("unknown format `{other}` (expected: terminal, json)"),
    }
}

/// Exit codes (spec §8, DECISIONS.md D20f/D33): 0 clean, 1 `check` findings at
/// or above `fail_on`, 2 usage/runtime error. clap's own argument errors also
/// exit 2, so the three codes never collide.
fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(2);
        }
    }
}

fn run() -> anyhow::Result<i32> {
    match Cli::parse().command {
        Command::Scan {
            path,
            format,
            top,
            verbose,
        } => {
            let config = reprise::Config::load(&path)?;
            let report = reprise::scan(&path, &config)?;
            // Instrumented builds only (`--features hash-counter`, never shipped): the
            // scan-wide node-hash count. Wall time on the dev box drifts ±50%
            // batch-to-batch; this count does not drift, so it — not a stopwatch — is the
            // primary evidence for a change to the hashing path.
            #[cfg(feature = "hash-counter")]
            eprintln!(
                "REPRISE_HASH_OPS {} AU_NODES {}",
                reprise::fingerprint::ops::global(),
                reprise::fingerprint::ops::au_nodes()
            );
            // `scan` always exits 0, so a broken pipe exits 0 too.
            match format.as_str() {
                "terminal" => emit(
                    &report.render_terminal(top.unwrap_or(config.report.top), verbose),
                    0,
                )?,
                "json" => emit(&format!("{}\n", serde_json::to_string_pretty(&report)?), 0)?,
                "sarif" => emit(
                    &format!(
                        "{}\n",
                        reprise::formats::sarif::scan_sarif(&report, &path, &config, verbose)
                    ),
                    0,
                )?,
                "cpd" => emit(&reprise::formats::cpd::scan_cpd(&report, &path, verbose), 0)?,
                "jscpd" => emit(
                    &format!(
                        "{}\n",
                        reprise::formats::jscpd::scan_jscpd(&report, &path, verbose)
                    ),
                    0,
                )?,
                other => {
                    bail!("unknown format `{other}` (expected: terminal, json, sarif, cpd, jscpd)")
                }
            }
            Ok(0)
        }
        Command::Check {
            path,
            base,
            fail_on,
            format,
            verbose,
        } => {
            let config = reprise::Config::load(&path)?;
            // `check` is a PR check: bare `reprise check .` asks "what does this
            // BRANCH add, relative to the default branch?" — so the base resolves
            // explicit → pinned → merge-base with the default branch → HEAD, via
            // the SAME helper both servers use. A CLI-only resolution rule would
            // let a local pre-commit run and CI gate different diffs.
            let base = reprise::baseline::resolve_base(&path, base.as_deref(), &config);
            let report = reprise::check::run(&path, &config, &base, fail_on.as_deref())?;
            // Compute the gate code UP FRONT: exit 1 only for real findings, else 0
            // (errors above already mapped to 2). A broken pipe (`… | head`) must exit
            // with THIS code, not an unconditional 0 — else closing the pipe silently
            // passes a gate that should fail CI.
            let gate_code = if report.failed() { 1 } else { 0 };
            match format.as_str() {
                "terminal" => emit(&report.render_terminal(verbose), gate_code)?,
                "json" => emit(
                    &format!("{}\n", serde_json::to_string_pretty(&report)?),
                    gate_code,
                )?,
                "sarif" => emit(
                    &format!(
                        "{}\n",
                        reprise::formats::sarif::check_sarif(&report, &path, &config)
                    ),
                    gate_code,
                )?,
                "cpd" => emit(&reprise::formats::cpd::check_cpd(&report, &path), gate_code)?,
                "jscpd" => emit(
                    &format!("{}\n", reprise::formats::jscpd::check_jscpd(&report, &path)),
                    gate_code,
                )?,
                other => {
                    bail!("unknown format `{other}` (expected: terminal, json, sarif, cpd, jscpd)")
                }
            }
            Ok(gate_code)
        }
        Command::Metrics {
            path,
            format,
            top,
            at,
            history,
            layers,
        } => {
            // Canonicalize the root before anything reads it. The Rust
            // resolver locates crate roots by walking each file's ancestors for
            // a `Cargo.toml`, and it checks `root.join(dir)` — which is correct
            // when `dir` is absolute (join replaces) or root-relative, and
            // WRONG when the root is a multi-segment relative path, because the
            // file paths already carry that prefix and it gets applied twice
            // (`sub/repo/sub/repo/...`). No manifest is then found, every crate
            // root collapses into one, and the coupling numbers come out badly
            // wrong with no error at all: measured on a real corpus,
            // `benches/corpus/serde` reported 31 edges where the absolute path
            // reported 293. An absolute root makes the double-join a no-op, so
            // the two spellings of one directory cannot disagree.
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            let config = reprise::Config::load(&path)?;
            // Boxed so the SAME source instance survives past this match and
            // can be reused below for `--layers`'s clone scan — reading `--at`
            // twice (once here, once for the scan) would risk the two reading
            // different git states if the ref moved between calls.
            let source: Box<dyn reprise::source::ContentSource> = match &at {
                Some(rev) => Box::new(reprise::source::GitSource::new(
                    &path,
                    reprise::source::GitRev::Ref(rev.clone()),
                    &config,
                )?),
                None => Box::new(reprise::source::FsSource::new(&path)),
            };
            let (mut report, extracted) = reprise::metrics::report::analyze_full(
                source.as_ref(),
                &config,
                &mut |p, s, l| reprise::metrics::lang::extract(p, s, l),
            )?;
            // `--history N` is a SEPARATE walk (its own commit-list + per-commit
            // GitSource/memo pipeline), not a modifier on the HEAD-only report
            // above — it always walks first-parent from `path`'s HEAD,
            // independent of `--at` (which only selects what the non-historical
            // sections above measure).
            if let Some(n) = history {
                report.history = Some(reprise::metrics::history::walk(&path, n, &config)?);
            }
            // `--layers` (WP7, a HYPOTHESIS — never a build gate): needs a
            // co-change matrix (reuse `--history`'s if it already walked one,
            // over the SAME window the series covers; otherwise pull a fresh
            // pass over the configured default window so `--layers` alone
            // still gets a real window rather than comparing against zero
            // commits) plus a full clone scan over the same source.
            if layers {
                let cochange = match &report.history {
                    Some(h) => h.co_change.clone(),
                    None => reprise::metrics::cochange::co_change(
                        &path,
                        &config,
                        config.metrics.history_max_commits,
                    )?,
                };
                let scan = reprise::scan_source(source.as_ref(), &config)?;
                report.layers = Some(reprise::metrics::layers_report::build(
                    source.root(),
                    &extracted.resolved,
                    &cochange,
                    &scan,
                    config.metrics.cochange_min_support,
                )?);
            }
            // Report-only: every path here exits 0, so a broken pipe
            // (`reprise metrics . | head`) exits 0 too. Metrics must never grow
            // a CI gate without that being decided as a product change.
            match format.as_str() {
                "terminal" => emit(
                    &reprise::metrics::render::render_terminal(
                        &report,
                        top.unwrap_or(config.report.top),
                    ),
                    0,
                )?,
                "json" => emit(&format!("{}\n", serde_json::to_string_pretty(&report)?), 0)?,
                other => bail!("unknown format `{other}` (expected: terminal, json)"),
            }
            Ok(0)
        }
        Command::Version { format } => {
            // `version` is always clean, so a broken pipe exits 0 too.
            emit(&render_version(&format)?, 0)?;
            Ok(0)
        }
    }
}
