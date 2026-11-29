//! `reprise check --base <git-ref>` (spec §2, §6): PR mode. Parses
//! `git diff -U0` hunk ranges (DECISIONS.md D7a: a unit is touched iff its
//! line span intersects a hunk), scans, then classifies findings against the
//! baseline. A finding fails CI iff its tier is at or above `fail_on` in the
//! §6 confidence order, it involves a touched unit, and it is not baselined —
//! or is baselined but worsened. Baselined groups are STILL tracked for
//! inconsistent updates: accepting a duplicate's existence is not accepting
//! its divergence (spec §6).

use crate::baseline::{Baseline, BaselineEntry, BaselineMember, relative_file};
use crate::config::Config;
use crate::report::{Group, Member, Stats, Tier, UnitSummary};
use anyhow::{Context, bail};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Divergence increase below this is measurement noise, not drift (D20).
pub const DIVERGENCE_EPS: f64 = 0.01;

// ---------- git diff → touched line ranges (D7a) ----------

#[derive(Debug, Default)]
pub struct DiffMap {
    /// Root-relative file → new-side hunk line ranges (1-based, inclusive).
    hunks: HashMap<String, Vec<(u32, u32)>>,
    /// Files the diff deletes: their baseline members count as touched.
    deleted: HashSet<String>,
    /// Root-relative file → new-side ranges of hunks that ADD lines (exact,
    /// no deletion adjacency).
    edits: HashMap<String, Vec<(u32, u32)>>,
    /// Root-relative file → OLD-side (base) line ranges every hunk removes.
    removals: HashMap<String, Vec<(u32, u32)>>,
}

fn spans_overlap(a: (u32, u32), b: (u32, u32)) -> bool {
    a.0 <= b.1 && b.0 <= a.1
}

/// Does any of `file`'s ranges in `ranges` overlap `span`?
fn any_overlap(ranges: &HashMap<String, Vec<(u32, u32)>>, file: &str, span: (u32, u32)) -> bool {
    ranges
        .get(file)
        .is_some_and(|rs| rs.iter().any(|&r| spans_overlap(r, span)))
}

impl DiffMap {
    pub fn touches(&self, file: &str, span: (u32, u32)) -> bool {
        self.deleted.contains(file) || any_overlap(&self.hunks, file, span)
    }

    pub fn file_touched(&self, file: &str) -> bool {
        self.deleted.contains(file) || self.hunks.contains_key(file)
    }

    /// Did the diff edit the live unit at new-side `span`, or delete lines of
    /// its base-side `base_span`? Unlike [`touches`](Self::touches), a pure
    /// deletion is judged on the base side, so deleting a neighbouring unit
    /// does not touch the unit that abuts the deletion point.
    fn touches_member(&self, file: &str, span: (u32, u32), base_span: (u32, u32)) -> bool {
        self.deleted.contains(file)
            || any_overlap(&self.edits, file, span)
            || any_overlap(&self.removals, file, base_span)
    }
}

fn git_diff(root: &Path, base: &str) -> anyhow::Result<DiffMap> {
    let probe = crate::vcs::git_cmd(root)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .context("running git (is it installed?)")?;
    if !probe.status.success() {
        bail!(
            "`reprise check` requires a git repository at {} (git rev-parse failed: {})",
            root.display(),
            String::from_utf8_lossy(&probe.stderr).trim()
        );
    }
    // --cached: base..INDEX, never base..worktree. `check` weighs the prospective
    // COMMIT, so an edit nobody staged is not a change `check` has any business
    // reporting — without this, a pre-commit hook on a shared or multi-agent
    // checkout fails commits over other sessions' work-in-progress.
    // --relative both restricts the diff to the scan root and emits paths
    // relative to it; -U0 hunks carry exact touched ranges (D7a).
    let out = crate::vcs::git_cmd(root)
        .args([
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--relative",
            "--cached",
            "-U0",
            base,
        ])
        .output()
        .context("running git diff")?;
    if !out.status.success() {
        bail!(
            "git diff --cached -U0 {base} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(parse_diff(&String::from_utf8_lossy(&out.stdout)))
}

/// Parse unified-diff hunk headers. Only `---`/`+++` lines inside a file
/// header block are honored, so content lines can't spoof paths (-U0 emits
/// no context lines, but removed lines still start with `-`).
fn parse_diff(text: &str) -> DiffMap {
    let mut map = DiffMap::default();
    let mut in_header = false;
    let mut old_path: Option<String> = None;
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.starts_with("diff --git ") {
            in_header = true;
            old_path = None;
            current = None;
            continue;
        }
        if in_header {
            if let Some(rest) = line.strip_prefix("--- ") {
                old_path = rest.strip_prefix("a/").map(str::to_string);
                continue;
            }
            if let Some(rest) = line.strip_prefix("+++ ") {
                if rest == "/dev/null" {
                    if let Some(p) = old_path.take() {
                        map.deleted.insert(p);
                    }
                    current = None;
                } else {
                    current = Some(rest.strip_prefix("b/").unwrap_or(rest).to_string());
                }
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("@@ ") {
            in_header = false;
            let Some(file) = &current else { continue };
            let side = |sign: char| {
                let w = rest.split_whitespace().find(|w| w.starts_with(sign))?;
                let nums = &w[1..];
                match nums.split_once(',') {
                    Some((s, c)) => s.parse::<u32>().ok().zip(c.parse::<u32>().ok()),
                    None => nums.parse::<u32>().ok().map(|s| (s, 1)),
                }
            };
            let Some((start, count)) = side('+') else {
                continue;
            };
            let new = (count > 0).then(|| (start, start + count - 1));
            if let Some((ostart, ocount)) = side('-').filter(|&(_, c)| c > 0) {
                map.removals
                    .entry(file.clone())
                    .or_default()
                    .push((ostart, ostart + ocount - 1));
            }
            let range = match new {
                Some(r) => {
                    map.edits.entry(file.clone()).or_default().push(r);
                    r
                }
                // Pure deletion: the removal point sits between new-side
                // lines `start` and `start+1` — both are adjacent to it.
                None => (start.max(1), start + 1),
            };
            map.hunks.entry(file.clone()).or_default().push(range);
        }
    }
    map
}

// ---------- classification ----------

#[derive(Debug, Serialize)]
pub struct CheckFinding {
    /// inconsistent-update | new | worsened | drifting
    pub kind: String,
    /// Fails the CI gate (tier at or above `fail_on`, spec §6 order).
    pub fails: bool,
    pub group: Group,
    /// Members the diff touched (inconsistent-update findings).
    pub touched: Vec<Member>,
    /// Members the diff did NOT touch — "members 2 and 3 were not updated".
    pub untouched: Vec<Member>,
    /// (baseline divergence, current divergence) when drift is measurable.
    pub trend: Option<(f64, f64)>,
}

#[derive(Debug, Serialize)]
pub struct CheckReport {
    pub base: String,
    pub fail_on: String,
    /// Inconsistent-update findings first, then by §6 tier order.
    pub findings: Vec<CheckFinding>,
    pub failing: usize,
    /// Base-state source: "base-scan" (fresh worktree scan of the base ref)
    /// or "base-scan (cached)" (transient .reprise/base-state cache hit).
    /// The persistent baseline is a pinned git ref (D40) — never a file.
    pub base_state: String,
    /// Baseline entries in the gating (`main`) section; 0 = no baseline file.
    pub baseline_total: usize,
    /// Current findings matched to a baseline entry.
    pub baseline_matched: usize,
    /// Matched, unworsened findings exempted by the baseline.
    pub baseline_exempt: usize,
    pub touched_units: usize,
    pub stats: Stats,
}

impl CheckReport {
    pub fn failed(&self) -> bool {
        self.failing > 0
    }
}

fn member_matches(bm: &BaselineMember, file_rel: &str, name: &str, span: (u32, u32)) -> bool {
    file_rel == bm.file
        && ((!name.is_empty() && name != "<anon>" && name == bm.name)
            || spans_overlap(span, bm.line_span))
}

/// Line distance between two spans; 0 when they overlap.
fn span_distance(a: (u32, u32), b: (u32, u32)) -> u32 {
    if spans_overlap(a, b) {
        0
    } else if a.1 < b.0 {
        b.0 - a.1
    } else {
        a.0 - b.1
    }
}

/// Among same-file candidates, pick the one best matching `target`: an
/// overlapping span beats a merely-near one, ties broken by least line distance.
fn best_span_match<'a>(cands: &[&'a UnitSummary], target: (u32, u32)) -> Option<&'a UnitSummary> {
    cands
        .iter()
        .min_by_key(|u| {
            (
                !spans_overlap(u.line_span, target),
                span_distance(u.line_span, target),
            )
        })
        .copied()
}

/// Map a baseline member `bm` onto the current unit list `us` for its file
/// (spec §6.1: line numbers shift, fingerprints are stable). Names are NOT
/// unique — Rust `fn new` across impl blocks, trait `fmt` impls, Go same-named
/// methods on different receivers — so when several units share `bm.name`,
/// disambiguate by span overlap / nearness, and for fingerprint-guarded tiers
/// prefer a same-name candidate whose fingerprint matches the group. A UNIQUE
/// name keeps the "name wins" behavior.
///
/// A NAMED member whose name is gone from its file falls back to span overlap
/// only on a fingerprint-guarded (exact) tier, where the group fingerprint
/// vouches that the overlapping unit is this member renamed. Near and inline
/// members carry no per-member fingerprint, and the unit occupying a deleted
/// member's old lines is, as often as not, an unrelated function that shifted
/// up — so there the member is unmapped: it has LEFT the group (D20(b)/(d),
/// disloyal-fading). Only an anonymous member, which has no name to lose,
/// keeps the unguarded span map.
fn select_unit<'a>(
    us: &[&'a UnitSummary],
    bm: &BaselineMember,
    fingerprint: &str,
    fp_guarded: bool,
) -> Option<&'a UnitSummary> {
    if !bm.name.is_empty() && bm.name != "<anon>" {
        let named: Vec<&'a UnitSummary> =
            us.iter().copied().filter(|u| u.name == bm.name).collect();
        match named.as_slice() {
            // No name match: only a fingerprint can vouch for a span map.
            [] if !fp_guarded => return None,
            [] => {}
            [only] => return Some(*only), // unique name: historical behavior
            many => {
                // Multiple same-named units. For fp-guarded tiers, prefer the
                // fingerprint match(es); then the best span match among the pool.
                let fp_matches: Vec<&'a UnitSummary> = if fp_guarded {
                    many.iter()
                        .copied()
                        .filter(|u| u.fingerprint == fingerprint)
                        .collect()
                } else {
                    Vec::new()
                };
                let pool = if fp_matches.is_empty() {
                    many
                } else {
                    fp_matches.as_slice()
                };
                return best_span_match(pool, bm.line_span);
            }
        }
    }
    us.iter().copied().find(|u| {
        spans_overlap(u.line_span, bm.line_span) && (!fp_guarded || u.fingerprint == fingerprint)
    })
}

/// A CURRENT-report group member -> the unit it lives in. Unit-tier members
/// carry their unit's own span, so an exact span match settles it; region
/// members are line RUNS inside a unit, so fall back to the tightest unit that
/// encloses the run. A run spanning more than one unit maps to none, and an
/// unmapped member is never treated as accepted.
fn unit_for_member<'a>(us: &[&'a UnitSummary], m: &Member) -> Option<&'a UnitSummary> {
    if let Some(u) = us.iter().copied().find(|u| u.line_span == m.line_span) {
        return Some(u);
    }
    us.iter()
        .copied()
        .filter(|u| u.line_span.0 <= m.line_span.0 && m.line_span.1 <= u.line_span.1)
        .min_by_key(|u| u.line_span.1 - u.line_span.0)
}

// Version legs that MUST bust the base-state snapshot when they move — the
// exact set the per-file cache folds in ([`crate::cache::VersionLegs`]). The
// base-state snapshot is loaded via `Baseline::load`, which validates ONLY
// `fingerprint_scheme`. So without these legs a bump serves a STALE snapshot
// whose fingerprints mismatch every current group → `baseline_matched` drops to
// 0 → every touched duplicate falsely reports `new` and CI fails (bold-yelp;
// spec §12: stale fingerprints must never feed baseline/drift comparisons).
use crate::cache::VersionLegs;

/// Base-state snapshot cache signature: the config Debug plus every version leg
/// the per-file cache folds in (bold-yelp). A bump to any leg changes the key,
/// so `check` rescans the base ref instead of serving a stale snapshot.
fn base_state_cfg_sig(cfg: &Config, legs: &VersionLegs) -> u64 {
    let mut buf = Vec::new();
    buf.extend_from_slice(format!("{cfg:?}").as_bytes());
    buf.push(0);
    legs.write(&mut buf);
    xxhash_rust::xxh3::xxh3_64(&buf)
}

/// Base state for the comparison (spec §6 semantics): TWO-SCAN — scan the base
/// ref and synthesize the same entry set. Cached transiently under
/// .reprise/base-state/ keyed by resolved base SHA + config, so repeat checks
/// skip the base scan.
///
/// The base ref is read STRAIGHT FROM THE OBJECT STORE (`GitRev::Ref`), never
/// checked out. The previous implementation ran `git worktree add` inside the
/// scanned repo and removed it in `Drop` — but `Drop` does not run on SIGKILL,
/// and an OOM-killed scan is precisely that, so a killed `check` could strand a
/// worktree registration in the user's `.git`. A report-only tool must not leave
/// admin state in the repo it reports on. Reading objects also retires the D41
/// `git archive` fallback: object reads do not care about the checkout layout
/// that made `worktree add` fail.
fn base_state(root: &Path, cfg: &Config, base: &str) -> anyhow::Result<(Baseline, String)> {
    let sha_out = crate::vcs::git_cmd(root)
        .args(["rev-parse", "--verify"])
        .arg(format!("{base}^{{commit}}"))
        .output()?;
    anyhow::ensure!(
        sha_out.status.success(),
        "cannot resolve base `{base}`: {}",
        String::from_utf8_lossy(&sha_out.stderr)
    );
    let sha = String::from_utf8_lossy(&sha_out.stdout).trim().to_string();
    let cfg_sig = base_state_cfg_sig(cfg, &VersionLegs::current());
    let state_dir = root.join(".reprise").join("base-state");
    let cache_path = state_dir.join(format!("{sha}-{cfg_sig:016x}.json"));
    let keep = cfg.cache.base_state_entries;
    let cached = cfg.cache.mode != crate::config::CacheMode::Off && keep > 0;
    if cached && let Ok(b) = Baseline::load(&cache_path) {
        // Recency for the LRU bound: a hit is a use.
        if let Ok(f) = std::fs::File::options().write(true).open(&cache_path) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Ok((b, "base-scan (cached)".to_string()));
    }
    let base_src =
        crate::source::GitSource::new(root, crate::source::GitRev::Ref(sha.clone()), cfg)?;
    let base_report = crate::scan_source(&base_src, cfg)?;
    let b = crate::baseline::create(&base_report, root);
    if cached {
        let _ = std::fs::create_dir_all(&state_dir);
        let _ = b.save(&cache_path);
        prune_base_states(&state_dir, keep);
    }
    Ok((b, "base-scan".to_string()))
}

/// Keep the `keep` most recently used base-state snapshots in `dir` (by mtime, which a
/// hit refreshes) and delete the rest (D77). Only `*.json` files are considered; failures
/// are ignored — the cache is transient, and a lost snapshot is one rescan.
fn prune_base_states(dir: &Path, keep: usize) {
    let Ok(it) = std::fs::read_dir(dir) else {
        return;
    };
    let mut snaps: Vec<(std::time::SystemTime, std::path::PathBuf)> = it
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let m = e.path().symlink_metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, e.path()))
        })
        .collect();
    // Newest first; ties broken by name so the order is deterministic.
    snaps.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (_, path) in snaps.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

pub fn run(
    root: &Path,
    cfg: &Config,
    base: &str,
    fail_on_override: Option<&str>,
) -> anyhow::Result<CheckReport> {
    let diff = git_diff(root, base)?;
    let fail_on = fail_on_override.unwrap_or(&cfg.report.fail_on).to_string();
    let threshold = Tier::parse_fail_on(&fail_on)?;
    let (baseline, base_state) = base_state(root, cfg, base)?;
    let baseline = Some(baseline);
    // THE INDEX, not the checkout: `check` judges the bytes that are about to be
    // committed. Reading the worktree here is what let an unstaged edit — another
    // session's work-in-progress on a shared checkout — fail a commit that did not
    // contain it.
    let index = crate::source::GitSource::new(root, crate::source::GitRev::Index, cfg)?;
    let report = crate::scan_source(&index, cfg)?;

    let rel = |p: &Path| relative_file(p, root);
    let fails = |tier: Tier| -> bool {
        matches!((tier.fail_rank(), threshold), (Some(r), Some(t)) if r <= t)
    };
    // Findings and members render root-relative: check output is for review.
    let rel_member = |m: &Member| -> Member {
        let mut m = m.clone();
        m.file = PathBuf::from(rel(&m.file));
        m
    };
    let rel_group = |g: &Group| -> Group {
        let mut g = g.clone();
        for m in &mut g.members {
            *m = rel_member(m);
        }
        g
    };

    // Current plain units by relative file, for baseline-member mapping
    // (spec §6.1 tolerance: line numbers shift; fingerprints are stable).
    let mut units_by_file: HashMap<String, Vec<&UnitSummary>> = HashMap::new();
    for u in &report.unit_index {
        units_by_file.entry(rel(&u.file)).or_default().push(u);
    }
    let touched_units = report
        .unit_index
        .iter()
        .filter(|u| diff.touches(&rel(&u.file), u.line_span))
        .count();

    let empty = Vec::new();
    let entries: &Vec<BaselineEntry> = baseline.as_ref().map(|b| &b.findings).unwrap_or(&empty);
    let main_entries: Vec<&BaselineEntry> =
        entries.iter().filter(|e| e.section == "main").collect();
    let mut by_fp: HashMap<&str, Vec<&BaselineEntry>> = HashMap::new();
    for e in &main_entries {
        by_fp.entry(e.fingerprint.as_str()).or_default().push(e);
    }
    let current_by_fp: HashMap<&str, &Group> = report
        .groups
        .iter()
        .map(|g| (g.fingerprint.as_str(), g))
        .collect();

    let mut findings: Vec<CheckFinding> = Vec::new();
    // Baseline groups whose drift an inconsistent-update finding already
    // reports; the per-group pass must not double-report them.
    let mut drift_reported: HashSet<&str> = HashSet::new();

    // ---- inconsistent-update: from BASELINE state (spec §6), so a group
    // whose members drifted apart beyond max_divergence still fires ----
    if cfg.baseline.track_drift {
        // Drift tracking is for COPIES that must be co-updated: unit-granularity
        // tiers only. Region entries are shared idiom runs inside otherwise-
        // different functions — mapping their members at unit granularity made
        // every edit anywhere in a large function "touch" every region it
        // contains (8 false IU failures on our own CI, D39). Regions are
        // tracked only via span-precise touch below; internal-repeat (single
        // member) never qualifies.
        let iu_tracked = |e: &BaselineEntry| {
            matches!(
                e.tier.as_str(),
                "exact-normalized" | "near-normalized" | "inline-assisted"
            ) || e.tier == "exact-region"
        };
        for e in main_entries
            .iter()
            .filter(|e| e.members.len() >= 2 && iu_tracked(e))
        {
            let region = e.tier == "exact-region";
            // Span-overlap alone cannot tell "the same duplicate moved or was
            // renamed" from "this member was deleted and an unrelated function
            // shifted into its old line range" — the latter mis-maps the
            // deleted member onto that function, scores it untouched, and fires
            // a false inconsistent-update when a group is fully consolidated
            // (the ideal dedup). For the exact tiers every member carries the
            // group fingerprint, so require a fingerprint match to accept a
            // span-overlap map; a genuinely deleted member then matches neither
            // name nor fingerprint, stays unmapped, and routes to the
            // unmapped branch below: it has left the group. Fuzzy tiers
            // (near/inline) share no exact fingerprint, so there a named member
            // whose name is gone is unmapped outright; nothing vouches for a
            // span map (select_unit; disloyal-fading).
            let fp_guarded = region || e.tier == "exact-normalized";
            let mut touched: Vec<Member> = Vec::new();
            let mut untouched: Vec<Member> = Vec::new();
            let mut touched_accepts = true;
            for bm in &e.members {
                // Map the snapshot onto the current tree: same file, then name —
                // but names aren't unique, so same-named candidates are
                // disambiguated by span/fingerprint; span-overlap is the
                // fallback (select_unit; tacky-muck).
                let unit = units_by_file
                    .get(&bm.file)
                    .and_then(|us| select_unit(us, bm, &e.fingerprint, fp_guarded))
                    // A span-fallback map onto a unit that is ITSELF a sibling
                    // member (by name) is not this member: with the member
                    // deleted, an identical sibling shifts into its old lines.
                    .filter(|u| {
                        u.name == bm.name
                            || !e.members.iter().any(|o| {
                                o.file == bm.file
                                    && !o.name.is_empty()
                                    && o.name != "<anon>"
                                    && o.name == u.name
                            })
                    });
                let (is_touched, line_span) = if region {
                    // Regions: span-precise — the diff must intersect the run
                    // itself, not merely the enclosing unit (D39).
                    (diff.touches(&bm.file, bm.line_span), bm.line_span)
                } else {
                    match unit {
                        // Judge a deletion on the BASE side: deleting the
                        // neighbouring member does not touch the sibling that
                        // abuts the deletion point.
                        Some(u) => (
                            diff.touches_member(&bm.file, u.line_span, bm.line_span),
                            u.line_span,
                        ),
                        // Unmapped: nothing live is identifiably this member —
                        // it was deleted (or rewritten past recognition, i.e.
                        // replaced by a different unit). Either way it has
                        // LEFT the group: removing a copy is the dedup this
                        // check recommends, not a one-sided edit of the group
                        // (explicit-muster). It is neither touched nor
                        // untouched; the live members alone decide.
                        None => continue,
                    }
                };
                let member = Member {
                    file: PathBuf::from(&bm.file),
                    lang: String::new(),
                    name: bm.name.clone(),
                    line_span,
                    parse_degraded: false,
                    role: bm.role,
                };
                if is_touched {
                    touched_accepts &= unit.is_some_and(|u| u.accept_drift);
                    touched.push(member);
                } else {
                    untouched.push(member);
                }
            }
            if touched.is_empty() || untouched.is_empty() {
                continue; // all-or-nothing updates are consistent
            }
            let cur = current_by_fp.get(e.fingerprint.as_str());
            let trend = cur
                .map(|g| (e.divergence, g.divergence))
                .filter(|(b, c)| (c - b).abs() > DIVERGENCE_EPS);
            drift_reported.insert(e.fingerprint.as_str());
            let mut members = touched.clone();
            members.extend(untouched.iter().cloned());
            findings.push(CheckFinding {
                kind: "inconsistent-update".into(),
                // Unit-copy drift is the Juergens fault mechanism and gates
                // hard; shared-run (region) drift is real information but a
                // legitimate one-sided change has no acceptance path in
                // artifact-free mode, so it reports without failing (D39).
                // `reprise:accept-drift` on every touched member is the
                // reviewed, source-located acceptance record (D41).
                // The finding carries its base group's prominence, and a micro group never
                // gates (D75, D81).
                fails: fails(Tier::InconsistentUpdate)
                    && !region
                    && !touched_accepts
                    && e.prominence != crate::report::Prominence::Micro,
                group: Group {
                    id: String::new(),
                    tier: Tier::InconsistentUpdate,
                    prominence: e.prominence,
                    fingerprint: e.fingerprint.clone(),
                    token_count: cur.map(|g| g.token_count).unwrap_or(0),
                    value: cur.map(|g| g.value).unwrap_or(0.0),
                    note: None,
                    divergence: cur.map(|g| g.divergence).unwrap_or(e.divergence),
                    template: cur.and_then(|g| g.template.clone()),
                    inline_chain: None,
                    members,
                },
                touched,
                untouched,
                trend,
            });
        }
    }

    // ---- current findings vs baseline: new / worsened / drifting ----
    let mut baseline_matched = 0usize;
    let mut baseline_exempt = 0usize;
    for g in &report.groups {
        // Micro-regions stay in `scan` output (ranked low, counted honestly)
        // but are noise at commit time — a 4-line idiom shared with an
        // unrelated function isn't review-worthy. Substantial regions only
        // (user feedback; same floor as the scan summary split, D36/D37).
        // Micro groups (D75) are likewise reported by `scan` but never gate.
        if g.prominence == crate::report::Prominence::Micro {
            continue;
        }
        let touched_raw: Vec<&Member> = g
            .members
            .iter()
            .filter(|m| diff.touches(&rel(&m.file), m.line_span))
            .collect();
        let touched: Vec<Member> = touched_raw.iter().copied().map(&rel_member).collect();
        // `reprise:accept-drift` on every TOUCHED member is the reviewed,
        // source-located record that this duplication is deliberate, and it
        // waives the DUPLICATION gates (`new` / `worsened`) exactly as it
        // waives inconsistent-update. The finding still reports as info and the
        // unit stays covered by every tier -- that is the whole difference from
        // `reprise:ignore`, which drops the unit from the corpus and with it
        // any chance of ever noticing the copies diverge.
        let touched_accepts = !touched_raw.is_empty()
            && touched_raw.iter().all(|m| {
                units_by_file
                    .get(&rel(&m.file))
                    .and_then(|us| unit_for_member(us, m))
                    .is_some_and(|u| u.accept_drift)
            });
        // Baseline identity: fingerprint key + at least one member overlap
        // (guards against key collisions between disjoint groups).
        let entry = by_fp.get(g.fingerprint.as_str()).and_then(|es| {
            es.iter()
                .find(|e| {
                    e.members.iter().any(|bm| {
                        g.members
                            .iter()
                            .any(|m| member_matches(bm, &rel(&m.file), &m.name, m.line_span))
                    })
                })
                .copied()
        });
        let Some(e) = entry else {
            if !touched.is_empty() {
                findings.push(CheckFinding {
                    kind: "new".into(),
                    fails: fails(g.tier) && !touched_accepts,
                    group: rel_group(g),
                    touched,
                    untouched: Vec::new(),
                    trend: None,
                });
            }
            continue;
        };
        baseline_matched += 1;
        let member_added = g.members.iter().any(|m| {
            !e.members
                .iter()
                .any(|bm| member_matches(bm, &rel(&m.file), &m.name, m.line_span))
        });
        let drifted = g.divergence > e.divergence + DIVERGENCE_EPS;
        let trend = drifted.then_some((e.divergence, g.divergence));
        if touched.is_empty() {
            // Untouched findings never fail (§6); still flag measurable drift.
            baseline_exempt += 1;
            if drifted
                && cfg.baseline.track_drift
                && !drift_reported.contains(g.fingerprint.as_str())
            {
                findings.push(CheckFinding {
                    kind: "drifting".into(),
                    fails: false,
                    group: rel_group(g),
                    touched: Vec::new(),
                    untouched: Vec::new(),
                    trend,
                });
            }
            continue;
        }
        if member_added || drifted {
            if drift_reported.contains(g.fingerprint.as_str()) && !member_added {
                continue; // the inconsistent-update finding carries this drift
            }
            findings.push(CheckFinding {
                kind: "worsened".into(),
                fails: fails(g.tier) && !touched_accepts,
                group: rel_group(g),
                touched,
                untouched: Vec::new(),
                trend,
            });
        } else {
            baseline_exempt += 1;
        }
    }

    // Lead with inconsistent-update, then §6 tier order, then value.
    findings.sort_by(|a, b| {
        let key = |f: &CheckFinding| {
            (
                f.group.tier.fail_rank().unwrap_or(u32::MAX),
                std::cmp::Reverse((f.group.value * 1000.0) as u64),
                f.group.fingerprint.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    let failing = findings.iter().filter(|f| f.fails).count();

    Ok(CheckReport {
        base: base.to_string(),
        fail_on,
        findings,
        failing,
        base_state: base_state.clone(),
        baseline_total: main_entries.len(),
        baseline_matched,
        baseline_exempt,
        touched_units,
        stats: report.stats,
    })
}

// ---------- terminal rendering (spec §6: lead with inconsistent-update,
// baseline counts in the header) ----------

impl CheckReport {
    pub fn render_terminal(&self, verbose: bool) -> String {
        let s = &self.stats;
        let mut out = format!(
            "reprise check vs {}: {} touched units of {} indexed; base state: {} findings \
             ({} matched, {} exempt); {} suppressed; cache [{} hits, {} misses]; {}ms\n",
            self.base,
            self.touched_units,
            s.units_indexed,
            self.baseline_total,
            self.baseline_matched,
            self.baseline_exempt,
            s.suppressed_units,
            s.cache_hits,
            s.cache_misses,
            s.duration_ms,
        );
        if self.findings.is_empty() {
            out.push_str(&format!(
                "\nclean: no reportable findings (fail_on {})\n",
                self.fail_on
            ));
            return out;
        }
        for (i, f) in self.findings.iter().enumerate() {
            let gate = if f.fails { "FAIL" } else { "info" };
            out.push_str(&format!(
                "\n#{} [{}] {} · {}",
                i + 1,
                f.group.tier,
                gate,
                f.kind,
            ));
            if f.group.divergence > 0.0 {
                out.push_str(&format!(
                    " · similarity {:.0}%",
                    (1.0 - f.group.divergence) * 100.0
                ));
            }
            out.push('\n');
            if f.kind == "inconsistent-update" {
                out.push_str(&format!(
                    "    this change touches {} of {} members of a duplicate group; \
                     {} member(s) were NOT updated:\n",
                    f.touched.len(),
                    f.group.members.len(),
                    f.untouched.len(),
                ));
                for m in &f.touched {
                    out.push_str(&format!("    touched:   {}\n", member_line(m)));
                    if verbose {
                        crate::report::render_member_source_block(&mut out, m);
                    }
                }
                for m in &f.untouched {
                    out.push_str(&format!("    UNTOUCHED: {}\n", member_line(m)));
                    if verbose {
                        crate::report::render_member_source_block(&mut out, m);
                    }
                }
            } else {
                for m in &f.group.members {
                    out.push_str(&format!("    {}\n", member_line(m)));
                    if verbose {
                        crate::report::render_member_source_block(&mut out, m);
                    }
                }
            }
            if let Some((was, now)) = f.trend {
                out.push_str(&format!(
                    "    drifting: divergence {:.3} at baseline → {:.3} now\n",
                    was, now
                ));
            }
            if let Some(template) = &f.group.template {
                crate::report::render_template_block(&mut out, template, 8);
            }
        }
        if self.failing > 0 {
            out.push_str(&format!(
                "\nFAIL: {} finding(s) at or above fail_on {}\n",
                self.failing, self.fail_on
            ));
        } else {
            out.push_str(&format!(
                "\nclean: {} informational finding(s), none at or above fail_on {}\n",
                self.findings.len(),
                self.fail_on
            ));
        }
        out
    }
}

fn member_line(m: &Member) -> String {
    format!(
        "{}:{}-{}  {}",
        m.file.display(),
        m.line_span.0,
        m.line_span.1,
        m.name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hunk_ranges_and_deletions() {
        let diff = "\
diff --git a/src/a.rs b/src/a.rs
index 111..222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,2 +12,3 @@ fn ctx()
+x
+y
+z
@@ -30 +40,0 @@ fn ctx()
-gone
diff --git a/src/dead.rs b/src/dead.rs
deleted file mode 100644
--- a/src/dead.rs
+++ /dev/null
@@ -1,5 +0,0 @@
-a
";
        let map = parse_diff(diff);
        assert!(map.touches("src/a.rs", (12, 12)));
        assert!(map.touches("src/a.rs", (1, 12)));
        assert!(map.touches("src/a.rs", (14, 20)));
        assert!(!map.touches("src/a.rs", (15, 20)));
        // Pure deletion at new-line 40: adjacency touches 40-41.
        assert!(map.touches("src/a.rs", (41, 45)));
        assert!(!map.touches("src/a.rs", (42, 45)));
        assert!(map.touches("src/dead.rs", (3, 7)));
        assert!(!map.file_touched("src/other.rs"));
        // touches_member judges a pure deletion on the BASE side: the unit
        // abutting the deletion point (new 41.., base 31..) is not touched;
        // a unit whose base lines were removed is.
        assert!(!map.touches_member("src/a.rs", (41, 45), (31, 35)));
        assert!(map.touches_member("src/a.rs", (38, 40), (28, 30)));
        // Added lines touch by their new-side range.
        assert!(map.touches_member("src/a.rs", (14, 20), (100, 101)));
        assert!(!map.touches_member("src/a.rs", (15, 20), (100, 101)));
        assert!(map.touches_member("src/dead.rs", (3, 7), (3, 7)));
    }

    // ---- bold-yelp: base-state key folds the version legs ----

    #[test]
    fn base_state_key_folds_every_version_leg() {
        let cfg = Config::default();
        let base = VersionLegs::current();
        let sig = base_state_cfg_sig(&cfg, &base);

        const OTHER_GRAMMARS: &[&str] = &["tree-sitter/9.9.9-test"];
        let mut ext = base.clone();
        ext.extraction = base.extraction.wrapping_add(1);
        let mut fp = base.clone();
        fp.fingerprint_scheme = base.fingerprint_scheme.wrapping_add(1);
        let mut pkg = base.clone();
        pkg.pkg_version = "0.0.0-test";
        let mut gram = base.clone();
        gram.grammars = OTHER_GRAMMARS;
        let mut ir = base.clone();
        ir.ir_scheme = base.ir_scheme.wrapping_add(1);

        // Every leg the per-file cache keys on must also move the base-state key,
        // or a grammar/extraction/scheme/tool bump serves a stale snapshot.
        for (leg, v) in [
            ("extraction", &ext),
            ("fingerprint_scheme", &fp),
            ("pkg_version", &pkg),
            ("grammars", &gram),
            ("ir_scheme", &ir),
        ] {
            assert_ne!(
                sig,
                base_state_cfg_sig(&cfg, v),
                "version leg `{leg}` is not folded into the base-state cache key"
            );
        }
        // Same legs ⇒ same key: a genuinely-warm snapshot still hits.
        assert_eq!(sig, base_state_cfg_sig(&cfg, &VersionLegs::current()));
    }

    // ---- tacky-muck: same-named units mapped by span/fingerprint ----

    fn unit(name: &str, span: (u32, u32), fp: &str) -> UnitSummary {
        UnitSummary {
            file: PathBuf::from("src/a.rs"),
            name: name.to_string(),
            line_span: span,
            fingerprint: fp.to_string(),
            accept_drift: false,
        }
    }

    fn bmember(name: &str, span: (u32, u32)) -> BaselineMember {
        BaselineMember {
            file: "src/a.rs".into(),
            name: name.into(),
            line_span: span,
            role: crate::testrole::UnitRole::Production,
        }
    }

    #[test]
    fn select_unit_disambiguates_same_named_by_span() {
        // Two `fn new` in one file (distinct impl blocks): the OLD name-only map
        // took the first, mis-scoring drift onto the wrong span.
        let u_lo = unit("new", (10, 20), "aaa");
        let u_hi = unit("new", (100, 110), "bbb");
        let us = vec![&u_lo, &u_hi];
        // Baseline member sits at the high span → must pick the high unit.
        let bm = bmember("new", (101, 109));
        assert_eq!(
            select_unit(&us, &bm, "zzz", false).unwrap().line_span,
            (100, 110)
        );
        // ...and the low span picks the low unit.
        let bm2 = bmember("new", (11, 19));
        assert_eq!(
            select_unit(&us, &bm2, "zzz", false).unwrap().line_span,
            (10, 20)
        );
    }

    #[test]
    fn select_unit_prefers_fingerprint_among_same_name_when_guarded() {
        // fp-guarded tier: among same-named units the fingerprint match wins even
        // when another same-named unit overlaps the (shifted) baseline span.
        let u_match = unit("new", (10, 20), "GROUP");
        let u_other = unit("new", (30, 40), "other");
        let us = vec![&u_match, &u_other];
        let bm = bmember("new", (31, 39)); // span overlaps u_other
        assert_eq!(
            select_unit(&us, &bm, "GROUP", true).unwrap().fingerprint,
            "GROUP"
        );
    }

    #[test]
    fn select_unit_unique_name_keeps_historical_behavior() {
        // A single same-named unit maps regardless of span (the name is the stable
        // key when unique; line numbers shift, spec §6.1).
        let u = unit("solo", (10, 20), "aaa");
        let us = vec![&u];
        let bm = bmember("solo", (900, 950));
        assert_eq!(
            select_unit(&us, &bm, "zzz", false).unwrap().line_span,
            (10, 20)
        );
    }

    #[test]
    fn select_unit_unguarded_named_member_with_its_name_gone_is_unmapped() {
        // A deleted near/inline member: an unrelated unit now occupies its old
        // lines. Nothing vouches that it is the member, so it is not mapped.
        let shifted = unit("checksum_stream", (2, 14), "aaa");
        let us = vec![&shifted];
        assert!(select_unit(&us, &bmember("process_batch_0", (2, 14)), "G", false).is_none());
        // On a guarded tier the group fingerprint vouches for a rename.
        let renamed = unit("renamed", (2, 14), "G");
        let us = vec![&renamed];
        assert!(select_unit(&us, &bmember("process_batch_0", (2, 14)), "G", true).is_some());
        assert!(
            select_unit(&[&shifted], &bmember("process_batch_0", (2, 14)), "G", true).is_none()
        );
    }

    #[test]
    fn select_unit_anon_falls_back_to_span_overlap() {
        let u = unit("<anon>", (10, 20), "aaa");
        let us = vec![&u];
        assert!(select_unit(&us, &bmember("<anon>", (15, 18)), "aaa", false).is_some());
        // Non-overlapping anonymous member → no map.
        assert!(select_unit(&us, &bmember("<anon>", (100, 110)), "aaa", false).is_none());
    }
}
