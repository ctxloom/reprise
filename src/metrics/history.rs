//! WP6a: the blob-OID → extracted-[`FileFacts`] memo (D57).
//!
//! Measured: a naive per-commit metrics walk costs 253x a cold scan. Memoizing
//! blob TEXT alone (`source::BlobMemo`) is not enough — it only cuts git
//! plumbing to ~9% of wall; extraction dominates the rest. Memoizing the
//! EXTRACTED FACTS by blob OID brings the walk to 8.76x (under the 20x gate).
//! An unchanged blob is known unchanged from its OID alone (git's own content
//! hash), so it is never re-extracted, only cloned out of the memo.

use crate::config::Config;
use crate::lang::Lang;
use crate::metrics::facts::FileFacts;
use crate::metrics::report::{self, MetricsReport};
use crate::source::{BlobMemo, ContentSource, GitRev, GitSource};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Extracted [`FileFacts`] keyed by blob OID, mirroring [`crate::source::BlobMemo`]'s
/// shape (memory-only, `retain_only`-bounded) but memoizing the FACTS a blob
/// extracts to rather than its text — text memoization alone still re-runs
/// extraction on every unchanged file every commit, which is the cost that
/// dominates the naive walk (D57).
///
/// `hits`/`misses` are public on purpose: a mechanism whose value cannot be
/// measured is exactly how this project once shipped a zero-yield join for its
/// whole life without anyone noticing (`verified_only_bag`, CLAUDE.md). These
/// counters are the S0.2 re-gate's evidence.
#[derive(Default)]
pub struct FactsMemo {
    by_oid: HashMap<String, FileFacts>,
    /// Extractions served from the memo without re-running `lang::extract`.
    pub hits: usize,
    /// Blobs whose facts were not yet memoized and had to be extracted.
    pub misses: usize,
}

impl FactsMemo {
    /// Distinct OIDs currently resident.
    pub fn len(&self) -> usize {
        self.by_oid.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_oid.is_empty()
    }

    /// Drop every memoized entry whose OID is not in `keep`. A walk passes the
    /// current commit's OID set after each step, so resident memory stays
    /// bounded to ~one tree instead of the whole history's distinct blobs.
    pub fn retain_only(&mut self, keep: &HashSet<String>) {
        self.by_oid.retain(|oid, _| keep.contains(oid));
    }
}

/// Extract, resolve, and measure `source` THROUGH `memo`: a file whose blob OID
/// is already memoized is cloned out of the memo instead of re-extracted; a
/// path `source` has no OID for (never true for [`GitSource`], since every
/// listed file was assigned one at construction) extracts directly — the memo
/// never guesses a key. This is [`report::analyze_with`] wired to the memo
/// rather than a copy of its pipeline (filter → extract → resolve → graph
/// stays written once).
pub fn analyze(
    source: &GitSource,
    cfg: &Config,
    memo: &mut FactsMemo,
) -> anyhow::Result<MetricsReport> {
    report::analyze_with(source, cfg, &mut |path: &Path, src: &str, lang: Lang| {
        let Some(oid) = source.oid_of(path) else {
            return crate::metrics::lang::extract(path, src, lang);
        };
        if let Some(facts) = memo.by_oid.get(oid) {
            memo.hits += 1;
            return facts.clone();
        }
        let facts = crate::metrics::lang::extract(path, src, lang);
        memo.misses += 1;
        memo.by_oid.insert(oid.to_string(), facts.clone());
        facts
    })
}

// ---------------------------------------------------------------------------
// WP6b — per-commit metric snapshots
// ---------------------------------------------------------------------------

/// One language partition's graph summary at a single commit — the time-series
/// projection of [`report::GraphSection`]: enough to plot a metric moving
/// commit to commit, without carrying every node's full Martin-metric record
/// (which would make a report's size grow with commits × nodes, unbounded).
#[derive(Debug, Clone, Serialize)]
pub struct PartitionPoint {
    pub lang: String,
    pub node_kind: &'static str,
    pub files: u32,
    pub nodes: u32,
    pub edges: u32,
    pub propagation_cost: f64,
    pub cycles: u32,
}

/// One commit's metric snapshot: its per-partition graph summaries, plus the
/// cohesion headline (container count and the single worst LCOM4, if any
/// container had one defined — `None` when every container had fewer than the
/// two methods LCOM4 requires, never a synthesized zero).
#[derive(Debug, Clone, Serialize)]
pub struct CommitSnapshot {
    pub commit: String,
    pub partitions: Vec<PartitionPoint>,
    pub containers: u32,
    pub worst_lcom4: Option<u32>,
}

/// A `--history N` run's per-commit series. **Snapshots are ordered
/// NEWEST-FIRST** — the same order `git rev-list` emits (`snapshots[0]` is
/// HEAD; `snapshots.last()` is the oldest commit walked), so a reader diffing
/// two adjacent entries is always comparing a commit against its own parent.
#[derive(Debug, Clone, Serialize)]
pub struct HistorySection {
    /// Commits actually walked — may be less than the requested `N` (a short
    /// history, or `history_max_commits` clamping it down).
    pub commits_walked: u32,
    pub snapshots: Vec<CommitSnapshot>,
}

/// Walk the last `n` first-parent commits (`git rev-list --first-parent -n
/// <n> HEAD`, clamped to `cfg.metrics.history_max_commits` — a metrics run on
/// a decade-old repo must not silently become an afternoon's work) and record
/// one [`CommitSnapshot`] per commit.
///
/// Every commit is read straight from the object store via
/// [`GitSource::new_memoized`] — no worktree, no checkout, no state written
/// into `root`, so an OOM-killed walk (SIGKILL skips `Drop`) leaves nothing
/// behind. Both the blob memo and the WP6a [`FactsMemo`] are shared across the
/// whole walk and bounded to ~one tree after each commit (`retain_only`), so
/// memory does not grow with history length while still extracting each
/// distinct blob's facts only once (D57).
pub fn walk(root: &Path, n: u32, cfg: &Config) -> anyhow::Result<HistorySection> {
    let n = n.min(cfg.metrics.history_max_commits);
    let out = crate::vcs::git_cmd(root)
        .args(["rev-list", "--first-parent", "-n", &n.to_string(), "HEAD"])
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "git rev-list failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let shas: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();

    let mut blob_memo = BlobMemo::default();
    let mut facts_memo = FactsMemo::default();
    let mut snapshots = Vec::with_capacity(shas.len());

    for sha in &shas {
        let source = GitSource::new_memoized(root, GitRev::Ref(sha.clone()), cfg, &mut blob_memo)?;
        let report = analyze(&source, cfg, &mut facts_memo)?;

        // Bound both memos to ~this commit's tree before moving to the next —
        // the set of OIDs `source` actually listed, read back through the
        // source's own `files`/`oid_of` rather than re-deriving it, so the kept
        // set can never drift from what `new_memoized` populated the source with.
        let this_commit_oids: HashSet<String> = source
            .files(cfg)?
            .into_iter()
            .filter_map(|(path, _)| source.oid_of(&path).map(str::to_string))
            .collect();
        blob_memo.retain_only(&this_commit_oids);
        facts_memo.retain_only(&this_commit_oids);

        snapshots.push(snapshot_of(sha.clone(), &report));
    }

    Ok(HistorySection {
        commits_walked: shas.len() as u32,
        snapshots,
    })
}

fn snapshot_of(commit: String, report: &MetricsReport) -> CommitSnapshot {
    let partitions = report
        .graph
        .iter()
        .map(|g| PartitionPoint {
            lang: g.lang.clone(),
            node_kind: g.node_kind,
            files: g.files,
            nodes: g.nodes.len() as u32,
            edges: g.edge_count,
            propagation_cost: g.propagation_cost,
            cycles: g.cyclic_sccs.len() as u32,
        })
        .collect();
    CommitSnapshot {
        commit,
        containers: report.cohesion.len() as u32,
        worst_lcom4: report.cohesion.iter().filter_map(|c| c.lcom4).max(),
        partitions,
    }
}

#[cfg(test)]
#[path = "history.test.rs"]
mod history_tests;
