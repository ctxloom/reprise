//! S0.2 / S0.3 — historical-scan cost and subprocess-git-at-scale measurement.
//!
//! Gates WP6 (historical metrics + co-change). Answers, with numbers rather than
//! argument, three questions the plan poses:
//!   - S0.2: does a warm N-commit walk cost less than the gate multiple of a
//!     single cold scan of the same tree? (< 20x ripgrep/100 ⇒ per-commit
//!     snapshots ship; above ⇒ cut to co-change-only.)
//!   - S0.2: what share of warm per-commit cost is git plumbing (GitSource
//!     construction: ls-tree + cat-file) vs extraction? (>= 20% ⇒ design the
//!     OID-aware GitSource variant, escalation #2b.)
//!   - S0.3: how does subprocess git scale — one `git log` over full history,
//!     and the per-commit `ls-tree` loop? (git >= 20% of end-to-end wall AND
//!     not closed by the OID variant ⇒ consider gix.)
//!
//! Wall time on this box drifts +/-50% batch to batch, so every headline number
//! is a WITHIN-RUN RATIO measured in one batch against an interleaved control —
//! never a raw millisecond compared across runs. Peak RSS is stable; wall is not.
//!
//! This is a dev-only probe (examples are package-excluded). It shells `git`
//! directly rather than through the crate's `git_cmd` funnel: it is measuring
//! subprocess overhead, it runs by hand and never under a git hook, so the
//! hook-env-stripping that funnel exists for does not apply here.
//!
//! Usage: `just s0-history <full-history-clone> <N>` (default N=100).

use reprise::config::Config;
use reprise::source::{BlobMemo, GitRev, GitSource};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let repo = args
        .next()
        .expect("usage: s0_history <full-history-clone> <N>");
    let n: usize = args.next().map(|s| s.parse().unwrap()).unwrap_or(100);
    let root = Path::new(&repo);
    anyhow::ensure!(root.join(".git").exists(), "{repo} is not a git clone");

    let cfg = Config::default();

    // The last N first-parent commits, oldest-first so the walk mimics history
    // replay (each commit's cache is warmed by its predecessors).
    let commits = first_parent_commits(root, n)?;
    let n = commits.len();
    println!("# S0.2/S0.3 — {repo}");
    println!("# {n} first-parent commits, oldest-first\n");

    // ---- S0.3: subprocess git at history scale -----------------------------
    // One whole-history `git log` (co-change's single-pass input) and the
    // per-commit ls-tree loop, each timed on its own.
    let t = Instant::now();
    let log_bytes = git_log_namestatus(root)?;
    let s03_log = t.elapsed();

    let t = Instant::now();
    let mut lstree_total_entries = 0usize;
    for c in &commits {
        lstree_total_entries += ls_tree_entry_count(root, c)?;
    }
    let s03_lstree = t.elapsed();

    println!("## S0.3 — subprocess git");
    println!(
        "  git log --name-status (whole history): {:>8.1?}  ({} bytes)",
        s03_log,
        log_bytes.len()
    );
    println!(
        "  ls-tree -r loop ({n} commits):          {:>8.1?}  ({:.2} ms/commit, {lstree_total_entries} entries)",
        s03_lstree,
        s03_lstree.as_secs_f64() * 1000.0 / n as f64,
    );

    // ---- S0.2: cold vs warm walk, with an interleaved control --------------
    // Control = a single scan of the newest commit's tree, run cold, interleaved
    // A/B/A/B with the walk phases so drift hits control and treatment alike and
    // divides out of the ratio.
    let newest = commits.last().unwrap().clone();

    clear_cache(root);
    let control_cold_a = time_single_scan(root, &newest, &cfg)?;

    clear_cache(root);
    let cold = time_walk(root, &commits, &cfg)?;

    // control B (cache now warm from the cold walk — clear to keep it a COLD
    // single-scan control, matching control A's condition)
    clear_cache(root);
    let control_cold_b = time_single_scan(root, &newest, &cfg)?;

    // warm walk: cache populated by the cold walk above; do NOT clear.
    let _ = time_walk(root, &commits, &cfg)?; // prime any residual, discard
    let warm = time_walk(root, &commits, &cfg)?;

    // OID-memoized warm walk: one BlobMemo shared across the walk, so each
    // distinct blob is catted once. This is the escalation-#2b variant the
    // per-commit-snapshot gate is re-measured against.
    let (warm_oid, cats, resident) = time_walk_memoized(root, &commits, &cfg)?;

    // The HONEST per-commit cost for WP6: metrics-facts extraction (Tier-1
    // facts), not the heavier corpus_units clone pipeline the walks above use as
    // a proxy. Same OID-memoized GitSource; the difference is what runs per file.
    let facts_walk = time_walk_metrics_facts(root, &commits, &cfg, false)?;
    // The same walk WITH a content-keyed facts memo (the plan's §4.5 blob-OID
    // facts memo, keyed here by content hash — identical content ⇒ identical
    // facts). This is what WP6 must actually do; the delta is the whole point.
    let facts_memo_walk = time_walk_metrics_facts(root, &commits, &cfg, true)?;

    clear_cache(root);
    let control_cold_c = time_single_scan(root, &newest, &cfg)?;

    let control = median3(
        control_cold_a.wall,
        control_cold_b.wall,
        control_cold_c.wall,
    );

    println!("\n## S0.2 — historical scan cost (within-run ratios)");
    println!(
        "  control single COLD scan (median of 3): {:>8.1?}  (drift check: {:.1?} / {:.1?} / {:.1?})",
        control, control_cold_a.wall, control_cold_b.wall, control_cold_c.wall
    );
    report_walk("cold walk        ", &cold, n, control);
    report_walk("warm walk        ", &warm, n, control);
    report_walk("warm walk (OID)  ", &warm_oid, n, control);
    println!(
        "    OID memo: {cats} distinct blobs catted over the walk (naive would re-cat every commit); {resident} resident at end"
    );
    report_walk("metrics facts    ", &facts_walk, n, control);
    report_walk("metrics facts memo", &facts_memo_walk, n, control);

    let warm_git_share = warm.git.as_secs_f64() / warm.wall.as_secs_f64();
    let warm_ratio = warm.wall.as_secs_f64() / control.as_secs_f64();
    let hit_rate = warm.cache_hits as f64 / (warm.cache_hits + warm.cache_misses).max(1) as f64;

    let warm_oid_ratio = warm_oid.wall.as_secs_f64() / control.as_secs_f64();
    let warm_oid_git_share = warm_oid.git.as_secs_f64() / warm_oid.wall.as_secs_f64();

    println!("\n## Gate verdicts");
    verdict(
        "S0.2 per-commit gate, NAIVE walk (warm / single cold scan < 20x)",
        warm_ratio,
        20.0,
        Cmp::Below,
    );
    verdict(
        "S0.2 per-commit gate, OID walk (warm-OID / single cold scan < 20x)",
        warm_oid_ratio,
        20.0,
        Cmp::Below,
    );
    let facts_ratio = facts_walk.wall.as_secs_f64() / control.as_secs_f64();
    verdict(
        "S0.2 per-commit gate, REAL WP6 cost, NO facts memo (< 20x)",
        facts_ratio,
        20.0,
        Cmp::Below,
    );
    let facts_memo_ratio = facts_memo_walk.wall.as_secs_f64() / control.as_secs_f64();
    verdict(
        "S0.2 per-commit gate, REAL WP6 cost, WITH §4.5 facts memo (< 20x)",
        facts_memo_ratio,
        20.0,
        Cmp::Below,
    );
    verdict(
        "S0.2 OID-aware-GitSource trigger, NAIVE (git-plumbing share >= 20%)",
        warm_git_share * 100.0,
        20.0,
        Cmp::AtOrAbove,
    );
    println!(
        "  after OID memo, git-plumbing share drops to {:.1}%  (the trigger's target)",
        warm_oid_git_share * 100.0
    );
    println!(
        "  adjacent-commit cache hit rate (warm): {:.1}%  (EXPECTATION: high — most files unchanged commit-to-commit)",
        hit_rate * 100.0
    );
    let s03_git_share = (s03_log + s03_lstree).as_secs_f64() / warm.wall.as_secs_f64();
    verdict(
        "S0.3 gix trigger (subprocess git >= 20% of end-to-end warm wall)",
        s03_git_share * 100.0,
        20.0,
        Cmp::AtOrAbove,
    );
    Ok(())
}

struct WalkTiming {
    wall: Duration,
    git: Duration, // GitSource::new share (ls-tree + cat-file)
    extract: Duration,
    cache_hits: usize,
    cache_misses: usize,
}

struct ScanTiming {
    wall: Duration,
}

fn time_walk(root: &Path, commits: &[String], cfg: &Config) -> anyhow::Result<WalkTiming> {
    let mut git = Duration::ZERO;
    let mut extract = Duration::ZERO;
    let mut cache_hits = 0;
    let mut cache_misses = 0;
    let wall_start = Instant::now();
    for c in commits {
        let t = Instant::now();
        let src = GitSource::new(root, GitRev::Ref(c.clone()), cfg)?;
        git += t.elapsed();

        let t = Instant::now();
        let corpus = reprise::corpus_units_from(&src, cfg)?;
        extract += t.elapsed();
        cache_hits += corpus.stats.cache_hits;
        cache_misses += corpus.stats.cache_misses;
    }
    Ok(WalkTiming {
        wall: wall_start.elapsed(),
        git,
        extract,
        cache_hits,
        cache_misses,
    })
}

/// Warm walk sharing ONE `BlobMemo` across every commit, so each distinct blob
/// is catted once. Returns the timing plus (distinct blobs catted, blobs
/// resident at end) — the memory cost of the memo, reported so the win is not
/// bought with an unbounded cache nobody measured.
fn time_walk_memoized(
    root: &Path,
    commits: &[String],
    cfg: &Config,
) -> anyhow::Result<(WalkTiming, usize, usize)> {
    let mut memo = BlobMemo::default();
    let mut git = Duration::ZERO;
    let mut extract = Duration::ZERO;
    let mut cache_hits = 0;
    let mut cache_misses = 0;
    let wall_start = Instant::now();
    for c in commits {
        let t = Instant::now();
        let src = GitSource::new_memoized(root, GitRev::Ref(c.clone()), cfg, &mut memo)?;
        git += t.elapsed();

        let t = Instant::now();
        let corpus = reprise::corpus_units_from(&src, cfg)?;
        extract += t.elapsed();
        cache_hits += corpus.stats.cache_hits;
        cache_misses += corpus.stats.cache_misses;
    }
    let timing = WalkTiming {
        wall: wall_start.elapsed(),
        git,
        extract,
        cache_hits,
        cache_misses,
    };
    Ok((timing, memo.cat_count, memo.len()))
}

/// The real WP6 per-commit cost: metrics-facts extraction over each commit's
/// tree, via the OID-memoized GitSource. This runs the Tier-1 fact pass per
/// file — NOT the clone-unit pipeline — which is what a per-commit metric
/// snapshot actually pays.
///
/// With `facts_memo`, this drives the SHIPPED `metrics::history::FactsMemo`
/// (`facts_for`), not a local imitation of it. That distinction is the whole
/// point of the gate: an earlier version stood a content hash in for the blob
/// OID and skipped extraction outright on a hit, which never paid the
/// `FileFacts` clone a real hit pays — so it measured a mechanism that does not
/// ship. `bench-retrieval` reimplementing production helpers is this project's
/// standing example of how that goes wrong.
fn time_walk_metrics_facts(
    root: &Path,
    commits: &[String],
    cfg: &Config,
    facts_memo: bool,
) -> anyhow::Result<WalkTiming> {
    use reprise::metrics::history::FactsMemo;
    use reprise::source::ContentSource;
    let mut memo = BlobMemo::default();
    let mut facts = FactsMemo::default();
    let mut git = Duration::ZERO;
    let mut extract = Duration::ZERO;
    let mut uncached = 0usize;
    let wall_start = Instant::now();
    for c in commits {
        let t = Instant::now();
        let src = GitSource::new_memoized(root, GitRev::Ref(c.clone()), cfg, &mut memo)?;
        git += t.elapsed();

        let t = Instant::now();
        for (path, lang) in src.files(cfg)? {
            if let Some(text) = src.read(&path) {
                if facts_memo {
                    let _ = facts.facts_for(src.oid_of(&path), &path, &text, lang);
                } else {
                    // The un-memoized control: every file re-extracted every
                    // commit, which is what a per-commit walk costs without the
                    // §4.5 memo.
                    uncached += 1;
                    let _ = reprise::metrics::lang::extract(&path, &text, lang);
                }
            }
        }
        extract += t.elapsed();
    }
    Ok(WalkTiming {
        wall: wall_start.elapsed(),
        git,
        extract,
        cache_hits: facts.hits,
        cache_misses: if facts_memo { facts.misses } else { uncached },
    })
}

fn time_single_scan(root: &Path, commit: &str, cfg: &Config) -> anyhow::Result<ScanTiming> {
    let t = Instant::now();
    let src = GitSource::new(root, GitRev::Ref(commit.to_string()), cfg)?;
    let _ = reprise::corpus_units_from(&src, cfg)?;
    Ok(ScanTiming { wall: t.elapsed() })
}

fn report_walk(label: &str, w: &WalkTiming, n: usize, control: Duration) {
    let git_share = w.git.as_secs_f64() / w.wall.as_secs_f64() * 100.0;
    println!(
        "  {label}: {:>8.1?} total | {:.1?}/commit | git {:.0}% extract {:.0}% | {:.2}x control | hits {} misses {}",
        w.wall,
        w.wall / n as u32,
        git_share,
        w.extract.as_secs_f64() / w.wall.as_secs_f64() * 100.0,
        w.wall.as_secs_f64() / control.as_secs_f64(),
        w.cache_hits,
        w.cache_misses,
    );
}

enum Cmp {
    Below,
    AtOrAbove,
}

fn verdict(name: &str, value: f64, threshold: f64, cmp: Cmp) {
    // A gate (Cmp::Below) reads PASS/FAIL; a trigger (Cmp::AtOrAbove) reads
    // FIRES/clear. Same comparison, but the two mean opposite things to a reader.
    let mark = match cmp {
        Cmp::Below if value < threshold => "PASS",
        Cmp::Below => "FAIL",
        Cmp::AtOrAbove if value >= threshold => "FIRES",
        Cmp::AtOrAbove => "clear",
    };
    println!("  [{mark:>5}] {name}: {value:.2} vs {threshold:.0}");
}

fn median3(a: Duration, b: Duration, c: Duration) -> Duration {
    let mut v = [a, b, c];
    v.sort();
    v[1]
}

// ---- git plumbing (dev-only; direct spawn, see module doc) -----------------

fn first_parent_commits(root: &Path, n: usize) -> anyhow::Result<Vec<String>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-list", "--first-parent", "--max-count"])
        .arg(n.to_string())
        .arg("HEAD")
        .output()?;
    anyhow::ensure!(out.status.success(), "git rev-list failed");
    let mut v: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    v.reverse(); // oldest-first
    Ok(v)
}

fn git_log_namestatus(root: &Path) -> anyhow::Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "log",
            "--name-status",
            "-z",
            "--find-renames",
            "--first-parent",
        ])
        .output()?;
    anyhow::ensure!(out.status.success(), "git log failed");
    Ok(out.stdout)
}

fn ls_tree_entry_count(root: &Path, commit: &str) -> anyhow::Result<usize> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-tree", "-r", "--name-only", commit])
        .output()?;
    anyhow::ensure!(out.status.success(), "git ls-tree failed");
    Ok(String::from_utf8_lossy(&out.stdout).lines().count())
}

fn clear_cache(root: &Path) {
    let _ = std::fs::remove_dir_all(root.join(".reprise").join("cache"));
}
