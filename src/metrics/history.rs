//! WP6a: the blob-OID → extracted-[`FileFacts`] memo (D57).
//!
//! Measured: a naive per-commit metrics walk costs 253x a cold scan. Memoizing
//! blob TEXT alone (`source::BlobMemo`) is not enough — it only cuts git
//! plumbing to ~9% of wall; extraction dominates the rest. Memoizing the
//! EXTRACTED FACTS brings the walk to 8.76x (under the 20x gate). An unchanged
//! file is known unchanged from its blob OID alone (git's own content hash), so
//! it is never re-extracted, only cloned out of the memo. The memo keys on
//! (OID, path) rather than OID alone — see [`FactsMemo`] for why that is a
//! correctness requirement.

use crate::config::Config;
use crate::lang::Lang;
use crate::metrics::facts::FileFacts;
use crate::metrics::report::{self, MetricsReport};
use crate::source::{BlobMemo, ContentSource, GitRev, GitSource};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Extracted [`FileFacts`] keyed by (blob OID, path), mirroring
/// [`crate::source::BlobMemo`]'s shape (memory-only, `retain_only`-bounded) but
/// memoizing the FACTS a blob extracts to rather than its text — text
/// memoization alone still re-runs extraction on every unchanged file every
/// commit, which is the cost that dominates the naive walk (D57).
///
/// **The path is part of the key, and that is a correctness requirement, not a
/// refinement.** `lang::extract(path, src, lang)` is a pure function of its
/// inputs, and the PATH is one of them: it becomes `FileFacts.file`, and C names
/// its `FileModule` container after it. Git stores content once, so two
/// byte-identical files share a single blob OID — an OID-only key serves the
/// second file the first one's facts, and with them the first one's identity.
/// The graph then carries one node twice and drops the other silently. Identical
/// files are ordinary: empty `__init__.py`, duplicated headers, re-exported
/// stubs. Keying on the extractor's full input makes that unrepresentable.
///
/// This costs nothing that matters: across a commit walk a file keeps the same
/// path, so an unchanged file still hits. Only identical-content-different-path
/// misses, which is the correct answer.
///
/// `hits`/`misses` are public on purpose: a mechanism whose value cannot be
/// measured is exactly how this project once shipped a zero-yield join for its
/// whole life without anyone noticing (`verified_only_bag`, CLAUDE.md). These
/// counters are the S0.2 re-gate's evidence.
#[derive(Default)]
pub struct FactsMemo {
    by_blob_path: HashMap<(String, PathBuf), FileFacts>,
    /// Extractions served from the memo without re-running `lang::extract`.
    pub hits: usize,
    /// Blobs whose facts were not yet memoized and had to be extracted.
    pub misses: usize,
}

impl FactsMemo {
    /// Distinct (blob, path) entries currently resident.
    pub fn len(&self) -> usize {
        self.by_blob_path.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_blob_path.is_empty()
    }

    /// Drop every memoized entry whose OID is not in `keep`. A walk passes the
    /// current commit's OID set after each step, so resident memory stays
    /// bounded to ~one tree instead of the whole history's distinct blobs.
    pub fn retain_only(&mut self, keep: &HashSet<String>) {
        self.by_blob_path.retain(|(oid, _), _| keep.contains(oid));
    }

    /// One file's facts, extracted at most once per (blob, path). `oid` is
    /// `None` for a source that cannot name a blob (the filesystem walk) — that
    /// file extracts every time rather than being memoized under a guessed key.
    ///
    /// This is the memo's whole mechanism, public so the S0.2 harness measures
    /// THIS rather than a stand-in. A benchmark that reimplements the helper it
    /// gates measures its own copy: `bench-retrieval` did exactly that, and the
    /// simulated version here skipped the `FileFacts` clone a real hit pays.
    pub fn facts_for(
        &mut self,
        oid: Option<&str>,
        path: &Path,
        src: &str,
        lang: Lang,
    ) -> FileFacts {
        let Some(oid) = oid else {
            return crate::metrics::lang::extract(path, src, lang);
        };
        // One small key allocation per file, against a tree-sitter parse — the
        // ratio is why this is not worth optimizing into a borrowed key.
        let key = (oid.to_string(), path.to_path_buf());
        if let Some(facts) = self.by_blob_path.get(&key) {
            self.hits += 1;
            return facts.clone();
        }
        let facts = crate::metrics::lang::extract(path, src, lang);
        self.misses += 1;
        self.by_blob_path.insert(key, facts.clone());
        facts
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
        memo.facts_for(source.oid_of(path), path, src, lang)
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
    /// The file-level co-change matrix over the SAME window. Kept raw and
    /// language-blind — that is what git yields, and projecting it into a
    /// language partition is WP7's job, done once there rather than twice.
    /// The series says how the structure moved; this says which files moved
    /// together.
    pub co_change: crate::metrics::cochange::CoChange,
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

    // The matrix covers the SAME window as the series — one `git log` pass over
    // the same commit count, so the two sections of a report never describe
    // different spans of history.
    let co_change = crate::metrics::cochange::co_change(root, cfg, n)?;

    Ok(HistorySection {
        co_change,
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
