//! WP6c: the file-level co-change matrix. One pass of `git log --name-status
//! -z --find-renames --first-parent` (see [`crate::vcs::git_cmd`] for why
//! every git spawn goes through that one function), parsed into pairs of
//! files that tend to change together.
//!
//! Stored FILE-level and language-blind — that is what git yields. Projection
//! into a language partition is an axis-1 tooling concern that happens ONCE,
//! later (WP7's `layers.rs`), never here: this module knows nothing about
//! [`crate::lang::Lang`] beyond using it as an inclusion filter.

use crate::config::Config;
use crate::lang::Lang;
use crate::walk;
use std::collections::HashMap;
use std::path::Path;

/// Result of one co-change pass. `commits_walked` is load-bearing: a caller
/// must be able to tell "no co-change found" from "nothing was walked" — a
/// shallow clone yields a near-empty matrix that LOOKS like a real answer,
/// and only `commits_walked` exposes the difference.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct CoChange {
    pub pairs: Vec<CoChangePair>,
    pub commits_walked: u32,
    /// Commits dropped because they touched more than
    /// `cfg.metrics.cochange_max_commit_files` files — bulk-refactor noise
    /// that would otherwise couple every pair in the sweep equally. Counted,
    /// never silently discarded, so an empty-looking matrix is auditable.
    pub commits_dropped_bulk: u32,
    /// Distinct files that appeared in at least one counted (non-bulk-dropped)
    /// commit's filtered file set — the node count of the graph these pairs
    /// are edges of. A file seen only inside a dropped bulk commit does not
    /// count: it never entered the graph at all.
    pub files_seen: u32,
}

/// One file-level co-change edge, `a < b` lexicographically so the pair has a
/// single canonical representation — an (a,b)/(b,a) duplicate is a bug, not a
/// second edge.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CoChangePair {
    /// Root-relative, '/'-separated — git's own path spelling, kept as a
    /// `String` and never round-tripped through a `PathBuf`, which would risk
    /// a platform-native separator swap.
    pub a: String,
    pub b: String,
    pub support: u32,
    /// support / (commits touching `a`).
    pub confidence_a_to_b: f64,
    /// support / (commits touching `b`).
    pub confidence_b_to_a: f64,
}

/// One `--name-status -z` file record, before language/exclude filtering and
/// before rename canonicalization.
#[derive(Debug, Clone, PartialEq)]
enum RawChange {
    /// A/M/D/T/U/X/B: a single path.
    Path(String),
    /// `R<score>`: two paths, old then new. (`--find-copies`/`C` is never
    /// requested by [`co_change`], so a `C` record should not occur; the
    /// parser still treats one like a rename defensively — see its match arm
    /// — rather than mis-parsing the field count and corrupting the rest of
    /// the stream.)
    Rename { old: String, new: String },
}

/// Walk up to `max_commits` first-parent commits from HEAD and build the
/// file-level co-change matrix for `root`.
pub fn co_change(root: &Path, cfg: &Config, max_commits: u32) -> anyhow::Result<CoChange> {
    let n_arg = format!("-{max_commits}");
    let out = crate::vcs::git_cmd(root)
        .args([
            "log",
            "--name-status",
            // -z: NUL-terminated records with paths emitted RAW (unquoted,
            // matching `source.rs::list_entries`'s discipline — without it
            // git quotes/escapes any path with a special character).
            "-z",
            "--find-renames",
            "--first-parent",
            // Git names files from the REPO root and reports the whole repo,
            // but a metrics run is scoped to its SCAN root and names every
            // node relative to THAT (`resolve::node_file`). Scanning a
            // subdirectory, the two disagree twice over: every path gains a
            // prefix no other layer uses, and files from outside the scan
            // appear as if they were inside it. WP7 compares layers by node
            // NAME, so a prefix mismatch does not error — it silently finds
            // nothing. `--relative` is git's own answer to exactly this: it
            // excludes changes outside the directory AND emits paths relative
            // to it, so no prefix arithmetic is hand-rolled here.
            "--relative",
            n_arg.as_str(),
            // A bare NUL before every commit is the ONLY unambiguous boundary
            // marker: git's default `commit <sha>\nAuthor: ...\nDate: ...\n\n
            // <message>\n\n` header is plain text with real newlines and is
            // NOT NUL-delimited from the name-status records that follow it,
            // so parsing it directly would require distinguishing a
            // (possibly multi-line, blank-line-containing) commit message
            // from the file-status list by position alone. Overriding the
            // format to emit nothing but a NUL sidesteps that entirely.
            "--pretty=format:%x00",
        ])
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "git log failed while building the co-change matrix: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let overrides = walk::exclude_overrides(root, cfg)?;
    let raw_commits = parse_log(&out.stdout);

    // Renamed file -> its current (newest-known) name. Processed in git's own
    // newest-first order, so by the time an OLDER commit references a
    // pre-rename name, the map already resolves it to the name a NEWER commit
    // established — one series survives a rename, and a chain (A->B->C)
    // collapses transitively because each hop's target is itself resolved
    // through the map before being recorded.
    let mut rename_to_current: HashMap<String, String> = HashMap::new();
    let mut touches: HashMap<String, u32> = HashMap::new();
    let mut pair_support: HashMap<(String, String), u32> = HashMap::new();
    let mut commits_walked: u32 = 0;
    let mut commits_dropped_bulk: u32 = 0;

    for raw_files in raw_commits {
        commits_walked += 1;

        let mut canonical_files: Vec<String> = Vec::new();
        for change in raw_files {
            match change {
                RawChange::Path(p) => {
                    canonical_files.push(canonicalize(&rename_to_current, p));
                }
                RawChange::Rename { old, new } => {
                    let canonical_new = canonicalize(&rename_to_current, new);
                    rename_to_current.insert(old, canonical_new.clone());
                    canonical_files.push(canonical_new);
                }
            }
        }

        // Filter to source files the walk itself would keep, exactly the
        // same two checks `GitSource`'s tree listing applies (language first,
        // cheap; then the config excludes) — a co-change matrix over files
        // the rest of reprise ignores would report noise nobody can act on.
        canonical_files.retain(|f| {
            let p = Path::new(f.as_str());
            Lang::from_path(p).is_some() && !overrides.matched(p, false).is_ignore()
        });
        canonical_files.sort();
        canonical_files.dedup();

        if canonical_files.len() > cfg.metrics.cochange_max_commit_files as usize {
            // Bulk-refactor noise (D8c/CLAUDE.md doctrine): a sweep this wide
            // couples every pair inside it equally and swamps the pairs that
            // co-change because they encode one real decision. Dropped
            // entirely — no touch counts, no pair counts — but COUNTED, so an
            // empty-looking matrix is auditable rather than a silent lie.
            commits_dropped_bulk += 1;
            continue;
        }

        for f in &canonical_files {
            *touches.entry(f.clone()).or_insert(0) += 1;
        }
        for (a, b) in commit_pairs(&canonical_files) {
            *pair_support.entry((a, b)).or_insert(0) += 1;
        }
    }

    let mut pairs: Vec<CoChangePair> = pair_support
        .into_iter()
        .filter(|(_, support)| *support >= cfg.metrics.cochange_min_support)
        .map(|((a, b), support)| {
            let touches_a = *touches
                .get(&a)
                .expect("a touched at least once by construction");
            let touches_b = *touches
                .get(&b)
                .expect("b touched at least once by construction");
            CoChangePair {
                a,
                b,
                support,
                confidence_a_to_b: f64::from(support) / f64::from(touches_a),
                confidence_b_to_a: f64::from(support) / f64::from(touches_b),
            }
        })
        .collect();
    // Deterministic output: a report that reshuffles run to run cannot be
    // diffed. `(a, b)` is already the unique key (no two pairs share both).
    pairs.sort_by(|x, y| (x.a.as_str(), x.b.as_str()).cmp(&(y.a.as_str(), y.b.as_str())));

    Ok(CoChange {
        pairs,
        commits_walked,
        commits_dropped_bulk,
        files_seen: touches.len() as u32,
    })
}

/// Chase `map` from `name` to its current (newest-known) spelling. Bounded so
/// a self-referential entry (a round-trip rename, A->B then later B->A,
/// produces `map[A] == A`) or any accidental cycle can never spin forever —
/// real rename chains are a handful of hops at most, so the bound is never
/// load-bearing in practice, only a backstop.
fn canonicalize(map: &HashMap<String, String>, mut name: String) -> String {
    let mut hops = 0;
    while let Some(next) = map.get(&name) {
        if *next == name || hops > 64 {
            break;
        }
        name = next.clone();
        hops += 1;
    }
    name
}

/// Every distinct unordered pair among `files`, canonically ordered (`a < b`).
/// `files` is assumed pre-sorted and pre-deduped by the caller — deduping
/// here too (rather than trusting that) is what makes a self-pair structurally
/// impossible even if a future caller feeds a list with a duplicate.
fn commit_pairs(files: &[String]) -> Vec<(String, String)> {
    let mut deduped: Vec<&String> = files.iter().collect();
    deduped.sort();
    deduped.dedup();

    let mut pairs = Vec::new();
    for i in 0..deduped.len() {
        for j in (i + 1)..deduped.len() {
            pairs.push((deduped[i].clone(), deduped[j].clone()));
        }
    }
    pairs
}

/// Split `git log --name-status -z --pretty=format:%x00 --find-renames
/// --first-parent` stdout into one `Vec<RawChange>` per commit walked
/// (newest first, matching git's own order). A commit with zero changed files
/// (an empty commit) still contributes an empty `Vec`, so the caller's commit
/// count matches git's own count, not just the commits that had changes.
///
/// Known limitation, inherent to any `-z` + custom-`--pretty` parse: a path
/// containing a literal newline byte is indistinguishable from the commit
/// boundary this parser looks for. Real-world filenames essentially never do
/// this; genuinely handling it would require quoting git deliberately avoids
/// disabling under `-z`.
fn parse_log(stdout: &[u8]) -> Vec<Vec<RawChange>> {
    let mut commits: Vec<Vec<RawChange>> = Vec::new();
    let mut pending_status: Option<String> = None;
    let mut pending_first_path: Option<String> = None;

    for field in stdout.split(|&b| b == 0) {
        let text = String::from_utf8_lossy(field).into_owned();

        if let Some(rest) = text.strip_prefix('\n') {
            // `--pretty=format:%x00` puts exactly one NUL before every
            // commit; git itself then emits the `\n` that separates that
            // format output from the name-status lines following it. That
            // `\n` therefore always begins the FIRST status field of a
            // commit and never appears anywhere else in a well-formed
            // stream (status codes and paths are never newline-prefixed) —
            // it is the commit boundary, and nothing else is.
            commits.push(Vec::new());
            pending_status = None;
            pending_first_path = None;
            if !rest.is_empty() {
                pending_status = Some(rest.to_string());
            }
            continue;
        }
        if text.is_empty() {
            // The blank line `--name-status` puts between commits, turned
            // into an empty field by `-z`. Never load-bearing content.
            continue;
        }

        match pending_status.take() {
            None => {
                // A status code for the CURRENT commit; only the commit's
                // FIRST status code arrives fused with the `\n` above, so a
                // second-or-later file's status is a plain field like this.
                pending_status = Some(text);
            }
            Some(status)
                if (status.starts_with('R') || status.starts_with('C'))
                    && pending_first_path.is_none() =>
            {
                // First of a rename/copy record's two paths.
                pending_status = Some(status);
                pending_first_path = Some(text);
            }
            Some(status) => {
                if let Some(commit) = commits.last_mut() {
                    if status.starts_with('R') || status.starts_with('C') {
                        let old = pending_first_path.take().expect("first path set above");
                        commit.push(RawChange::Rename { old, new: text });
                    } else {
                        commit.push(RawChange::Path(text));
                    }
                }
                pending_status = None;
                pending_first_path = None;
            }
        }
    }
    commits
}

#[cfg(test)]
#[path = "cochange.test.rs"]
mod cochange_tests;
