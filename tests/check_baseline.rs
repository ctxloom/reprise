//! Phase-3 M3b integration contract: base-ref state (D40), the
//! `reprise:ignore` pragma, baseline-aware `reprise check --base` with
//! `inconsistent-update` drift findings (spec §6), and the version-keyed
//! on-disk cache (spec §4, DECISIONS.md D8).

use reprise::config::Config;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

// ---------- corpus ----------

/// Copy `n` of a ~50-token function family: same normalized structure,
/// different locals and (non-keep-list) literals — a Type-2 clone family that
/// converges on the exact-normalized tier.
fn family_member(n: usize) -> String {
    let names = ["entries", "items", "rows", "records"];
    let acc = ["total", "acc", "sum", "tally"];
    let lit = [90, 85, 70, 60];
    format!(
        r#"
pub fn process_batch_{n}({xs}: &[(String, i64)], cutoff: i64) -> Vec<String> {{
    let mut out = Vec::new();
    let mut {acc} = 0;
    for (label, score) in {xs} {{
        if *score < cutoff {{
            continue;
        }}
        {acc} += score;
        let grade = if *score >= {lit} {{ "high" }} else {{ "low" }};
        out.push(format!("{{label}}: {{score}} ({{grade}})"));
    }}
    if {acc} > {lit2} {{
        out.push(String::from("aggregate: high"));
    }}
    out
}}
"#,
        xs = names[n % 4],
        acc = acc[n % 4],
        lit = lit[n % 4],
        lit2 = lit[n % 4] * 5,
    )
}

const UNRELATED: &str = r#"
pub fn checksum_stream(data: &[u8], salt: u8) -> u8 {
    let mut state = salt;
    for chunk in data.chunks(4) {
        for byte in chunk {
            state = state.wrapping_mul(31).wrapping_add(*byte);
        }
        state ^= 0x5A;
    }
    if state == 0 {
        state = salt.wrapping_add(7);
    }
    state
}
"#;

/// A second unrelated function, distinct from `UNRELATED` and from the family.
/// It sits below the dup group in the consolidation corpus and shifts up into
/// a deleted member's old line range after the group is collapsed.
const SECOND_UNRELATED: &str = r#"
pub fn merge_windows(spans: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut sorted = spans.to_vec();
    sorted.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (lo, hi) in sorted {
        match merged.last_mut() {
            Some(prev) if lo <= prev.1 => prev.1 = prev.1.max(hi),
            _ => merged.push((lo, hi)),
        }
    }
    merged
}
"#;

/// The single generic helper the family is consolidated INTO — the ideal
/// dedup. Its structure (and fingerprint) is unrelated to the family it
/// replaces, so it forms no exact group with anything.
const GENERIC_HELPER: &str = r#"
pub fn only_new_keys<K: Eq + std::hash::Hash + Clone, V: Clone>(
    current: &[(K, V)],
    seen: &std::collections::HashSet<K>,
) -> Vec<(K, V)> {
    current
        .iter()
        .filter(|(k, _)| !seen.contains(k))
        .cloned()
        .collect()
}
"#;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The edits under test are the PROSPECTIVE COMMIT. `check` judges the git index
/// — the bytes about to be committed — so a test that writes a drift must STAGE
/// it. An unstaged edit is deliberately invisible to `check`: that is the
/// contract, and `tests/check_staged.rs` pins it (a pre-commit hook must not
/// fail a commit over another session's work-in-progress).
fn stage_all(root: &Path) {
    git(root, &["add", "-A"]);
}

fn git_repo_with_family() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for n in 0..3 {
        fs::write(root.join(format!("m{n}.rs")), family_member(n)).unwrap();
    }
    fs::write(root.join("unrelated.rs"), UNRELATED).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    dir
}

/// D40: the persistent baseline IS a git ref — no file is written. Each call
/// site follows this with `git add + commit`, and THAT commit is the baseline
/// point `check --base HEAD` scans for base state.
fn write_baseline(_root: &Path, _cfg: &Config) {}

// ---------- reprise:ignore pragma (spec §2) ----------

#[test]
fn ignore_pragma_on_line_above_suppresses_unit() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), family_member(0)).unwrap();
    fs::write(
        dir.path().join("b.rs"),
        format!("// reprise:ignore\n{}", family_member(1).trim_start()),
    )
    .unwrap();
    let report = reprise::scan(dir.path(), &Config::default()).unwrap();
    assert_eq!(report.stats.suppressed_units, 1);
    assert!(
        report.groups.is_empty(),
        "suppressed unit still grouped: {:#?}",
        report.groups
    );
    // Suppression count is visible in the terminal header (spec §12).
    let header = report.render_terminal(20, false);
    assert!(
        header.contains("1 suppressed"),
        "suppression count missing from header: {header}"
    );
}

#[test]
fn ignore_pragma_on_first_line_suppresses_unit_python() {
    let py_a = "def build_report(rows, cutoff):\n    lines = []\n    acc = 0\n    for tag, points in rows:\n        if points < cutoff:\n            continue\n        acc += points\n        if points >= 85:\n            band = \"stellar\"\n        else:\n            band = \"weak\"\n        lines.append(tag + \": \" + str(points) + \" (\" + band + \")\")\n    if acc > 400:\n        lines.append(\"aggregate: high\")\n    return lines\n";
    let py_b = py_a
        .replace(
            "build_report(rows, cutoff):",
            "make_summary(items, floor):  # reprise:ignore",
        )
        .replace("rows", "items")
        .replace("cutoff", "floor");
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.py"), py_a).unwrap();
    fs::write(dir.path().join("b.py"), py_b).unwrap();
    let report = reprise::scan(dir.path(), &Config::default()).unwrap();
    assert_eq!(report.stats.suppressed_units, 1);
    assert!(report.groups.is_empty(), "{:#?}", report.groups);
}

// ---------- baseline mode (spec §2) ----------

#[test]
fn baseline_carries_scheme_and_stable_fingerprints() {
    let dir = TempDir::new().unwrap();
    for n in 0..3 {
        fs::write(dir.path().join(format!("m{n}.rs")), family_member(n)).unwrap();
    }
    let cfg = Config::default();
    let report = reprise::scan(dir.path(), &cfg).unwrap();
    let baseline = reprise::baseline::create(&report, dir.path());
    assert_eq!(
        baseline.fingerprint_scheme,
        reprise::fingerprint::FINGERPRINT_SCHEME
    );
    assert!(!baseline.findings.is_empty());
    let entry = &baseline.findings[0];
    assert_eq!(entry.tier, "exact-normalized");
    assert_eq!(entry.members.len(), 3);
    // u128 hex key.
    assert_eq!(entry.fingerprint.len(), 32, "{}", entry.fingerprint);
    // Member files are root-relative (the baseline is checked in).
    assert!(entry.members.iter().all(|m| !m.file.starts_with('/')));

    // Round-trips through disk, and the fingerprint is reproducible.
    let path = dir.path().join("reprise-baseline.json");
    baseline.save(&path).unwrap();
    let loaded = reprise::baseline::Baseline::load(&path).unwrap();
    assert_eq!(loaded.findings[0].fingerprint, entry.fingerprint);
    let report2 = reprise::scan(dir.path(), &cfg).unwrap();
    let baseline2 = reprise::baseline::create(&report2, dir.path());
    assert_eq!(baseline2.findings[0].fingerprint, entry.fingerprint);
}

#[test]
fn baseline_scheme_mismatch_is_an_explicit_error() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("reprise-baseline.json");
    fs::write(&path, r#"{"fingerprint_scheme": 999, "findings": []}"#).unwrap();
    let err = reprise::baseline::Baseline::load(&path).unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("rescan"),
        "scheme mismatch must demand a rescan (treated as cache miss), got: {msg}"
    );
}

// ---------- on-disk cache (spec §4, D8) ----------

#[test]
fn warm_scan_is_identical_to_cold_scan() {
    let dir = TempDir::new().unwrap();
    for n in 0..3 {
        fs::write(dir.path().join(format!("m{n}.rs")), family_member(n)).unwrap();
    }
    fs::write(dir.path().join("unrelated.rs"), UNRELATED).unwrap();
    let cfg = Config::default();
    let mut cold = reprise::scan(dir.path(), &cfg).unwrap();
    assert!(cold.stats.cache_misses > 0);
    assert_eq!(cold.stats.cache_hits, 0);
    let mut warm = reprise::scan(dir.path(), &cfg).unwrap();
    assert!(warm.stats.cache_hits > 0, "{:?}", warm.stats);
    assert_eq!(warm.stats.cache_misses, 0, "{:?}", warm.stats);
    // Identity: everything except the volatile counters (timings, hit/miss
    // tallies, MEASURED memory) must be byte-equal.
    //
    // The measured `memory_*` readings are observations of the PROCESS, not scan
    // results: peak RSS is process-wide, allocator- and scheduler-dependent, and
    // differs run to run by construction. They are volatile in exactly the sense
    // `duration_ms` is, and the byte-identity harness strips `stats.memory_*` for
    // the same reason. (The other `memory_*` fields — budget, estimate, gate,
    // spill counts — ARE deterministic, which is why this test never had to
    // normalize them before.)
    for r in [&mut cold, &mut warm] {
        r.stats.duration_ms = 0;
        r.stats.phase_ms.clear();
        r.stats.cache_hits = 0;
        r.stats.cache_misses = 0;
        r.stats.memory_peak_bytes = 0;
        for read in &mut r.stats.memory_gate_reads {
            read.rss_bytes = 0;
        }
        r.stats.memory_extract_peak_bytes = 0;
    }
    assert_eq!(
        serde_json::to_string(&cold).unwrap(),
        serde_json::to_string(&warm).unwrap(),
        "cache hit changed scan results"
    );
    // The cache directory is self-gitignoring.
    assert!(dir.path().join(".reprise/cache").is_dir());
    assert_eq!(
        fs::read_to_string(dir.path().join(".reprise/.gitignore")).unwrap(),
        "*\n"
    );
}

#[test]
fn cache_respects_ignore_pragma_edits() {
    // Editing only a pragma comment must invalidate that file's cache entry.
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), family_member(0)).unwrap();
    fs::write(dir.path().join("b.rs"), family_member(1)).unwrap();
    let cfg = Config::default();
    let report = reprise::scan(dir.path(), &cfg).unwrap();
    assert_eq!(report.groups.len(), 1);
    fs::write(
        dir.path().join("b.rs"),
        format!("// reprise:ignore\n{}", family_member(1).trim_start()),
    )
    .unwrap();
    let report = reprise::scan(dir.path(), &cfg).unwrap();
    assert!(report.groups.is_empty(), "{:#?}", report.groups);
    assert_eq!(report.stats.suppressed_units, 1);
}

// ---------- check mode (spec §2 + §6) ----------

#[test]
fn check_outside_git_repo_errors_clearly() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), family_member(0)).unwrap();
    let err = reprise::check::run(dir.path(), &Config::default(), "HEAD", None).unwrap_err();
    assert!(format!("{err:#}").contains("git"), "{err:#}");
}

#[test]
fn drift_scenario_emits_inconsistent_update_naming_untouched_members() {
    let repo = git_repo_with_family();
    let root = repo.path();
    let cfg = Config::default();
    write_baseline(root, &cfg);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    // Edit exactly one member: rename a local and tweak a literal (the
    // normalized fingerprint survives; the group is still a group).
    let edited = family_member(0)
        .replace("total", "running_sum")
        .replace("90", "77");
    fs::write(root.join("m0.rs"), edited).unwrap();

    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert!(report.failed(), "inconsistent update must fail CI");
    let iu: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "inconsistent-update")
        .collect();
    assert_eq!(iu.len(), 1, "{:#?}", report.findings);
    let f = iu[0];
    assert!(f.fails);
    assert_eq!(f.group.tier.to_string(), "inconsistent-update");
    assert_eq!(f.touched.len(), 1);
    assert_eq!(f.untouched.len(), 2);
    let untouched_names: Vec<&str> = f.untouched.iter().map(|m| m.name.as_str()).collect();
    assert!(
        untouched_names.contains(&"process_batch_1"),
        "{untouched_names:?}"
    );
    assert!(
        untouched_names.contains(&"process_batch_2"),
        "{untouched_names:?}"
    );
    // Terminal rendering leads with the inconsistent-update finding and shows
    // base-state counts in the header (D40 wording).
    let text = report.render_terminal(false);
    assert!(text.contains("inconsistent-update"), "{text}");
    assert!(text.contains("base state"), "{text}");
    assert!(text.contains("process_batch_1"), "{text}");
}

/// Regression (false positive): consolidating a baselined exact-normalized dup
/// group into ONE generic helper — deleting the siblings — is the ideal dedup,
/// not a half-finished edit. The deleted members' names are gone, so they fall
/// to the span-overlap fallback; unless that fallback is identity-aware, each
/// deleted member mis-maps onto whatever unrelated function shifted into its
/// old line range, is scored "untouched", and fires a false inconsistent-update
/// ("touched 1 of 3, 2 not updated"). A complete, correct dedup must not gate
/// CI.
#[test]
fn consolidating_a_dup_group_into_one_helper_does_not_fire_inconsistent_update() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // One file: the 3-member exact-normalized family, then two unrelated
    // functions that shift up into the family's old line ranges after the
    // group collapses.
    let baseline_src = format!(
        "{}{}{}{}{}",
        family_member(0),
        family_member(1),
        family_member(2),
        UNRELATED,
        SECOND_UNRELATED,
    );
    fs::write(root.join("dup.rs"), &baseline_src).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    // The ideal dedup: replace all three siblings with one generic helper and
    // keep the unrelated functions (byte-identical, so they only shift).
    let consolidated = format!("{}{}{}", GENERIC_HELPER, UNRELATED, SECOND_UNRELATED);
    fs::write(root.join("dup.rs"), &consolidated).unwrap();

    let cfg = Config::default();
    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.kind == "inconsistent-update"),
        "full consolidation must not fire inconsistent-update: {:#?}",
        report.findings
    );
    assert!(!report.failed(), "{:#?}", report.findings);
}

/// One file holding a committed 3-member family followed by an unrelated fn.
fn single_file_family_repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let src = format!(
        "{}{}{}{}",
        family_member(0),
        family_member(1),
        family_member(2),
        UNRELATED
    );
    fs::write(root.join("dup.rs"), &src).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    dir
}

/// Regression (false positive, explicit-muster): DELETING one copy of a
/// duplicate group and leaving the others byte-identical is the remedy the
/// check recommends, not an incomplete edit. The deleted member is unmapped;
/// it used to count as "touched" (its file has a hunk), and the deletion's
/// adjacency range also touched the sibling that shifted up into its place,
/// so the survivors split touched/untouched and inconsistent-update fired.
#[test]
fn deleting_one_dup_member_in_file_does_not_fire_inconsistent_update() {
    let dir = single_file_family_repo();
    let root = dir.path();
    // Delete the MIDDLE member: the sibling below it abuts the deletion point.
    let src = format!("{}{}{}", family_member(0), family_member(2), UNRELATED);
    fs::write(root.join("dup.rs"), &src).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.kind == "inconsistent-update"),
        "deleting one copy must not fire inconsistent-update: {:#?}",
        report.findings
    );
    assert!(!report.failed(), "{:#?}", report.findings);
}

/// Same, with each member in its own file and the deletion being a whole file.
#[test]
fn deleting_one_dup_member_file_does_not_fire_inconsistent_update() {
    let dir = git_repo_with_family();
    let root = dir.path();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "init"]);
    fs::remove_file(root.join("m1.rs")).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.kind == "inconsistent-update"),
        "deleting one copy's file must not fire inconsistent-update: {:#?}",
        report.findings
    );
    assert!(!report.failed(), "{:#?}", report.findings);
}

/// A deletion does not launder a real incomplete edit: delete one member AND
/// edit another so it diverges — the edited survivor vs its untouched sibling
/// is still a one-sided change, and must fire naming only live members.
#[test]
fn deleting_one_member_and_editing_another_still_fires_inconsistent_update() {
    let dir = single_file_family_repo();
    let root = dir.path();
    // m0 uses lit2 = 90*5 = 450.
    let edited0 = family_member(0).replace("> 450", "> 999");
    assert_ne!(edited0, family_member(0), "edit did not apply");
    let src = format!("{}{}{}", edited0, family_member(2), UNRELATED);
    fs::write(root.join("dup.rs"), &src).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    let iu: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "inconsistent-update")
        .collect();
    assert_eq!(iu.len(), 1, "{:#?}", report.findings);
    let f = iu[0];
    assert!(f.fails);
    assert!(report.failed());
    let touched: Vec<&str> = f.touched.iter().map(|m| m.name.as_str()).collect();
    let untouched: Vec<&str> = f.untouched.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(touched, ["process_batch_0"], "{f:#?}");
    assert_eq!(untouched, ["process_batch_2"], "{f:#?}");
}

// ---------- deleting a member of a FUZZY-tier group (disloyal-fading) ----------
//
// The exact tiers guard the span-overlap fallback with the group fingerprint, so
// a deleted member cannot be remapped onto the unrelated unit that shifts into
// its old lines. Near and inline groups have no per-member fingerprint to guard
// with; this pins that a deletion still LEAVES the group there (D20(d)).

/// Scan `files` in a scratch directory outside the fixture repo (a scan writes
/// `.reprise/cache`, which must not end up in the fixture's commits).
fn scan_files(files: &[(&str, &str)]) -> reprise::report::ScanReport {
    let dir = TempDir::new().unwrap();
    for (name, src) in files {
        fs::write(dir.path().join(name), src).unwrap();
    }
    reprise::scan(dir.path(), &Config::default()).unwrap()
}

/// A committed repo holding `files`.
fn repo_with(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for (name, src) in files {
        fs::write(root.join(name), src).unwrap();
    }
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    dir
}

/// The tier of the main-section group joining units `a` and `b`, if any.
fn tier_joining(r: &reprise::report::ScanReport, a: &str, b: &str) -> Option<String> {
    r.groups
        .iter()
        .find(|g| g.members.iter().any(|m| m.name == a) && g.members.iter().any(|m| m.name == b))
        .map(|g| g.tier.to_string())
}

/// `family_member(0)` with one extra statement: structurally close to the
/// family (a near-normalized pair with `family_member(1)`), not equal to it.
fn near_member() -> String {
    family_member(0).replace(
        "    out\n}",
        "    out.push(String::from(\"trailer\"));\n    out\n}",
    )
}

fn assert_no_iu(report: &reprise::check::CheckReport, what: &str) {
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.kind == "inconsistent-update"),
        "{what} must not fire inconsistent-update: {:#?}",
        report.findings
    );
    assert!(!report.failed(), "{what}: {:#?}", report.findings);
}

/// The ctxloom report, reduced: a near-normalized pair; the commit deletes one
/// member and an unrelated function shifts up into its old line range. Deleting
/// a copy shrinks the group; the survivor is consistent with nothing but itself.
#[test]
fn deleting_a_near_group_member_does_not_fire_inconsistent_update() {
    let near = near_member();
    let base_a = format!("{near}{UNRELATED}");
    let b = family_member(1);
    assert_eq!(
        tier_joining(
            &scan_files(&[("a.rs", &base_a), ("b.rs", &b)]),
            "process_batch_0",
            "process_batch_1"
        )
        .as_deref(),
        Some("near-normalized"),
        "fixture must be a near-normalized group"
    );
    let dir = repo_with(&[("a.rs", &base_a), ("b.rs", &b)]);
    let root = dir.path();
    // Delete the near member; `checksum_stream` now occupies its old lines.
    fs::write(root.join("a.rs"), UNRELATED).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert_no_iu(&report, "deleting one member of a near group");
}

/// A deletion does not launder a real one-sided edit on the fuzzy tier either:
/// a near group of three, delete one member and edit another — the edited
/// survivor vs its untouched sibling still fires, naming only live members.
/// (Shared-run `exact-region` drift is span-precise and never gates, D39; only
/// the gating findings are pinned here.)
#[test]
fn deleting_a_near_member_and_editing_another_still_fires_inconsistent_update() {
    let near = near_member();
    let base_a = format!("{near}{UNRELATED}");
    let b = family_member(1);
    let c = family_member(2);
    let files = [("a.rs", base_a.as_str()), ("b.rs", &b), ("c.rs", &c)];
    assert_eq!(
        tier_joining(&scan_files(&files), "process_batch_0", "process_batch_1").as_deref(),
        Some("near-normalized"),
        "fixture must be a near-normalized group"
    );
    let dir = repo_with(&files);
    let root = dir.path();
    fs::write(root.join("a.rs"), UNRELATED).unwrap();
    // m1 uses lit2 = 85*5 = 425.
    let edited_b = b.replace("> 425", "> 999");
    assert_ne!(edited_b, b, "edit did not apply");
    fs::write(root.join("b.rs"), edited_b).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    let iu: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "inconsistent-update" && f.fails)
        .collect();
    assert!(!iu.is_empty(), "{:#?}", report.findings);
    assert!(report.failed());
    for f in iu {
        let names: Vec<&str> = f
            .touched
            .iter()
            .chain(&f.untouched)
            .map(|m| m.name.as_str())
            .collect();
        assert!(
            !names.contains(&"process_batch_0") && !names.contains(&"checksum_stream"),
            "the deleted member left the group; nothing may stand in for it: {f:#?}"
        );
    }
}

/// A ~100-token helper, and two callers: one calls it, the other has its body
/// written out — an inline-assisted pair (same shape as tests/inline_accounting.rs).
const IA_HELPER: &str = r#"
fn settle_marks(lines: &[String], mark: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = 0;
    for line in lines {
        if line.starts_with(mark) {
            seen += 1;
            if seen > limit {
                break;
            }
            out.push(line.trim_start_matches(mark).to_string());
        } else if line.is_empty() {
            out.push(String::from("-"));
        }
    }
    out.sort();
    out
}
"#;

const IA_CALLER: &str = r#"
fn collect_answers(world: &mut World) -> Vec<String> {
    let lines = world.lines.clone();
    settle_marks(&lines, "answer:", 3)
}
"#;

const IA_WRITTEN_OUT: &str = r#"
fn collect_answers_flat(world: &mut World) -> Vec<String> {
    let lines = world.lines.clone();
    let mut out = Vec::new();
    let mut seen = 0;
    for line in &lines {
        if line.starts_with("answer:") {
            seen += 1;
            if seen > 3 {
                break;
            }
            out.push(line.trim_start_matches("answer:").to_string());
        } else if line.is_empty() {
            out.push(String::from("-"));
        }
    }
    out.sort();
    out
}
"#;

/// Same as the near case, on the inline-assisted tier: delete the calling
/// member; an unrelated function shifts into its old lines.
#[test]
fn deleting_an_inline_group_member_does_not_fire_inconsistent_update() {
    let base_a = format!("{IA_CALLER}{UNRELATED}");
    let files = [
        ("a.rs", base_a.as_str()),
        ("helper.rs", IA_HELPER),
        ("flat.rs", IA_WRITTEN_OUT),
    ];
    assert_eq!(
        tier_joining(
            &scan_files(&files),
            "collect_answers",
            "collect_answers_flat"
        )
        .as_deref(),
        Some("inline-assisted"),
        "fixture must be an inline-assisted group"
    );
    let dir = repo_with(&files);
    let root = dir.path();
    fs::write(root.join("a.rs"), UNRELATED).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert_no_iu(&report, "deleting one member of an inline-assisted group");
}

#[test]
fn baselined_untouched_findings_are_exempt() {
    let repo = git_repo_with_family();
    let root = repo.path();
    let cfg = Config::default();
    write_baseline(root, &cfg);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    // Touch only the unrelated file.
    fs::write(root.join("unrelated.rs"), UNRELATED.replace("0x5A", "0x5B")).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert!(!report.failed(), "{:#?}", report.findings);
    assert!(report.baseline_total >= 1);
}

#[test]
fn new_duplicate_involving_touched_unit_fails() {
    let repo = git_repo_with_family();
    let root = repo.path();
    let cfg = Config::default();
    write_baseline(root, &cfg);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    // A brand-new duplicate pair (fresh structure, not in the baseline).
    let seed = UNRELATED.replace("checksum_stream", "digest_alpha");
    let copy = UNRELATED
        .replace("checksum_stream", "digest_beta")
        .replace("state", "mix")
        .replace("salt", "seed");
    fs::write(root.join("n0.rs"), seed).unwrap();
    fs::write(root.join("n1.rs"), copy).unwrap();
    git(root, &["add", "."]);

    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert!(report.failed(), "{:#?}", report.findings);
    assert!(
        report.findings.iter().any(|f| f.kind == "new" && f.fails),
        "{:#?}",
        report.findings
    );
}

#[test]
fn member_added_to_baselined_group_is_worsened() {
    let repo = git_repo_with_family();
    let root = repo.path();
    let cfg = Config::default();
    write_baseline(root, &cfg);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    // A fourth copy of the baselined family: baselined fingerprint, but a
    // member was added — accepting a duplicate is not accepting its growth.
    fs::write(root.join("m3.rs"), family_member(3)).unwrap();
    git(root, &["add", "."]);

    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert!(report.failed(), "{:#?}", report.findings);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == "worsened" && f.fails),
        "{:#?}",
        report.findings
    );
}

#[test]
fn fail_on_none_disables_the_gate() {
    let repo = git_repo_with_family();
    let root = repo.path();
    let cfg = Config::default();
    write_baseline(root, &cfg);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    let edited = family_member(0).replace("total", "running_sum");
    fs::write(root.join("m0.rs"), edited).unwrap();

    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", Some("none")).unwrap();
    assert!(!report.failed());
    // The finding is still reported, it just doesn't gate.
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == "inconsistent-update" && !f.fails),
        "{:#?}",
        report.findings
    );
}

#[test]
fn check_without_baseline_file_synthesizes_base_state_from_two_scan() {
    let repo = git_repo_with_family();
    let root = repo.path();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "initial"]);
    let edited = family_member(0).replace("total", "running_sum");
    fs::write(root.join("m0.rs"), edited).unwrap();

    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    // Two-scan mode: base state comes from scanning the base ref, so the
    // pre-existing group IS the base state (not "everything is new") and the
    // one-member edit fails as an inconsistent update, not a new finding.
    assert!(report.base_state.starts_with("base-scan"));
    assert!(
        report.baseline_total > 0,
        "base scan must supply base state"
    );
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == "inconsistent-update"),
        "{:#?}",
        report.findings
    );
    assert!(
        report.failed(),
        "touched member of a base-state group must gate"
    );
}

// ---------- CLI exit codes (spec §2) ----------

#[test]
fn cli_check_exit_codes() {
    let repo = git_repo_with_family();
    let root = repo.path();
    let bin = env!("CARGO_BIN_EXE_reprise");

    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    // Clean tree: exit 0.
    let out = Command::new(bin)
        .args(["check"])
        .arg(root)
        .args(["--base", "HEAD"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );

    // Drifted member: nonzero, and the report names the tier.
    let edited = family_member(0).replace("total", "running_sum");
    fs::write(root.join("m0.rs"), edited).unwrap();
    stage_all(root);
    let out = Command::new(bin)
        .args(["check"])
        .arg(root)
        .args(["--base", "HEAD"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("inconsistent-update"), "{stdout}");

    // --fail-on none: exit 0 again.
    let out = Command::new(bin)
        .args(["check"])
        .arg(root)
        .args(["--base", "HEAD", "--fail-on", "none"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

// ---- D37: user-feedback fixes (micro-regions in check, thin wrappers, hint) ----

/// a.py and b.py share only a ~35-token env-copy idiom (micro: below
/// `report.micro_region_tokens`), embedded in two otherwise-unrelated
/// functions — there is no substantial shared run. So this test guards exactly
/// one thing: micro-region *suppression* in `check` — a sub-threshold
/// exact-region run must never surface as a drift finding. Hence the single
/// negative assertion; there is no substantial region to positively assert.
#[test]
fn check_emits_only_substantial_regions() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    // Micro shared run (small env-copy idiom) inside otherwise-unrelated fns.
    let micro =
        "    out = {}\n    for key, value in sorted(env.items()):\n        out[key] = str(value)\n";
    std::fs::write(
        root.join("a.py"),
        format!("def run_cli(env, args):\n{micro}    launch(args, out)\n    monitor(out)\n    return collect_logs(out, args)\n"),
    )
    .unwrap();
    std::fs::write(
        root.join("b.py"),
        format!("def clone_server(env, spec):\n{micro}    validated = check_spec(spec, out)\n    persist(validated)\n    return handle(validated, spec)\n"),
    )
    .unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "init",
        ],
    );
    std::fs::write(root.join("c.py"), "def unrelated():\n    return 1\n").unwrap();
    let mut a = std::fs::read_to_string(root.join("a.py")).unwrap();
    a.push_str("\n# touch\n");
    std::fs::write(root.join("a.py"), a).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &reprise::Config::default(), "HEAD", None).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.group.tier == reprise::report::Tier::ExactRegion
                && f.group.token_count < reprise::Config::default().report.micro_region_tokens),
        "micro-regions must not surface in check: {:#?}",
        report
            .findings
            .iter()
            .map(|f| (f.group.tier, f.group.token_count))
            .collect::<Vec<_>>()
    );
}

/// Thin delegation wrappers (single-statement bodies calling a shared helper)
/// must not re-match through inlining — that is the recommended fix pattern.
#[test]
fn thin_delegation_wrappers_do_not_match_via_inlining() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("m.py"),
        "def render_shared(items, kind, limit):\n    rows = []\n    for item in items:\n        if item.weight > limit:\n            rows.append(format_row(item, kind))\n        else:\n            rows.append(placeholder(kind))\n        audit(item, kind)\n    return assemble(rows, kind)\n\n\ndef placeholder_fragments(items, limit):\n    return render_shared(items, \"fragments\", limit)\n\n\ndef placeholder_prompts(items, limit):\n    return render_shared(items, \"prompts\", limit)\n\n\ndef placeholder_mcp(items, limit):\n    return render_shared(items, \"mcp\", limit)\n",
    )
    .unwrap();
    let report = reprise::scan(root, &reprise::Config::default()).unwrap();
    assert!(
        !report
            .groups
            .iter()
            .any(|g| g.tier == reprise::report::Tier::InlineAssisted),
        "delegation wrappers re-matched via inlining: {:#?}",
        report.groups
    );
}

#[test]
fn check_without_baseline_prints_adoption_hint() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(root.join("a.py"), "def f(x):\n    return x\n").unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "init",
        ],
    );
    let mut a = std::fs::read_to_string(root.join("a.py")).unwrap();
    a.push_str("\n# touch\n");
    std::fs::write(root.join("a.py"), a).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &reprise::Config::default(), "HEAD", None).unwrap();
    assert!(
        report.base_state.starts_with("base-scan"),
        "{}",
        report.base_state
    );
}

/// Two-scan mode end to end (no baseline file anywhere): a 3-member family is
/// committed, one member is edited — inconsistent-update must fire from the
/// synthesized base state, and pre-existing duplication must be exempt.
#[test]
fn two_scan_mode_fires_inconsistent_update_without_any_baseline_file() {
    let dir = git_repo_with_family();
    let root = dir.path();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "init"]);
    let cfg = Config::default();
    // Pre-existing duplication, untouched: exempt, exit clean.
    stage_all(root);
    let clean = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert!(
        !clean.failed(),
        "untouched pre-existing duplication must be exempt in two-scan mode: {:#?}",
        clean.findings
    );
    assert!(clean.base_state.starts_with("base-scan"));
    // Edit exactly one member (m0 uses lit2 = 90*5 = 450).
    let f0 = root.join("m0.rs");
    let mut src = fs::read_to_string(&f0).unwrap();
    src = src.replace("> 450", "> 999");
    assert!(src.contains("> 999"), "edit did not apply");
    fs::write(&f0, src).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    let iu = report
        .findings
        .iter()
        .find(|f| f.kind == "inconsistent-update")
        .unwrap_or_else(|| {
            panic!(
                "no inconsistent-update in two-scan mode: {:#?}",
                report.findings
            )
        });
    assert_eq!(iu.touched.len(), 1);
    assert_eq!(iu.untouched.len(), 2);
    assert!(report.failed());
    // Transient base-state cache exists under .reprise (never in VCS).
    assert!(root.join(".reprise/base-state").is_dir());
    // Second run reuses it.
    stage_all(root);
    let again = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert_eq!(again.base_state, "base-scan (cached)");
}

/// D39: an edit inside a large function must NOT fire inconsistent-update for
/// region groups whose runs the edit never touched (unit-granularity mapping
/// made every edit in a big function "touch" all its regions); an edit inside
/// the shared run itself still fires.
#[test]
fn region_drift_is_span_precise() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let shared = "    buf = prepare(items)\n    buf.sort()\n    emit_header(buf, \"v2\")\n    for entry in buf:\n        validate(entry, STRICT)\n        write_row(entry, buf)\n        bump_metric(\"rows\", entry)\n    flush_all(buf)\n";
    // Big function: preamble, the shared run, then a long tail.
    let tail: String = (0..8)
        .map(|i| format!("    step_{i} = compute_{i}(items, buf)\n    audit(step_{i}, {i})\n"))
        .collect();
    fs::write(
        root.join("big.py"),
        format!("def export_daily(items, path):\n    log_start(\"daily\", path)\n{shared}{tail}    return len(items)\n"),
    )
    .unwrap();
    fs::write(
        root.join("other.py"),
        format!("def export_weekly(items, dest, limit):\n    if limit < 1:\n        return None\n    rotate_old(dest, limit)\n{shared}    notify(dest)\n    return dest\n"),
    )
    .unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "init"]);
    let cfg = Config::default();

    // Edit the TAIL of the big function — far from the shared run.
    let mut src = fs::read_to_string(root.join("big.py")).unwrap();
    src = src.replace("audit(step_7, 7)", "audit_v2(step_7, 7, path)");
    fs::write(root.join("big.py"), src).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.kind == "inconsistent-update"),
        "tail edit must not fire region IU: {:#?}",
        report.findings
    );

    // Now edit INSIDE the shared run in one copy only.
    let mut src = fs::read_to_string(root.join("big.py")).unwrap();
    src = src.replace("validate(entry, STRICT)", "validate(entry, LENIENT)");
    fs::write(root.join("big.py"), src).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == "inconsistent-update"),
        "in-run edit must fire region IU: {:#?}",
        report.findings
    );
}

/// D41: `reprise:accept-drift` on the touched member demotes IU to info —
/// the unit stays covered by every other tier, unlike `reprise:ignore`.
#[test]
fn accept_drift_pragma_demotes_iu_to_info() {
    let repo = git_repo_with_family();
    let root = repo.path();
    // Mark m0 as accepted-drift BEFORE the baseline commit.
    // family_member starts with a newline; the pragma must sit directly
    // above the fn line (blank lines end the upward scan by design).
    let marked = family_member(0).replacen('\n', "\n// reprise:accept-drift\n", 1);
    fs::write(root.join("m0.rs"), &marked).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    // One-sided edit to the accepted unit.
    fs::write(
        root.join("m0.rs"),
        marked.replace("total", "running_sum").replace("90", "77"),
    )
    .unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    let iu: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "inconsistent-update")
        .collect();
    assert_eq!(iu.len(), 1, "IU still REPORTS: {:#?}", report.findings);
    assert!(!iu[0].fails, "accept-drift demotes IU to info");
    assert!(!report.failed());

    // Control: the same edit on an unmarked sibling still gates.
    fs::write(root.join("m0.rs"), &marked).unwrap(); // revert
    let m1 = family_member(1).replace("acc", "running_sum");
    fs::write(root.join("m1.rs"), m1).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert!(
        report.failed(),
        "unmarked member must still gate: {:#?}",
        report.findings
    );
}

// ---------- D41 widening: accept-drift waives the DUPLICATION gates
// (`new` / `worsened`), not only inconsistent-update ----------

/// `family_member` starts with a newline, and a blank line ends the upward
/// pragma scan by design — so the marker must sit directly above the `fn`.
fn with_pragma(src: &str, pragma: &str) -> String {
    src.replacen('\n', &format!("\n// {pragma}\n"), 1)
}

/// Deliberate duplication is introduced TOGETHER WITH its exemption, so the
/// pragma exists only in the new code and never at the base ref. `check` reads
/// the index, so the marker in the prospective commit is what counts.
#[test]
fn accept_drift_in_the_same_change_demotes_new_group_to_info() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("seed.rs"), UNRELATED).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    // A group wholly absent from the base ref, every copy marked.
    for n in 0..2 {
        let text = with_pragma(&family_member(n), "reprise:accept-drift");
        fs::write(root.join(format!("n{n}.rs")), text).unwrap();
    }
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    let new: Vec<_> = report.findings.iter().filter(|f| f.kind == "new").collect();
    assert_eq!(
        new.len(),
        1,
        "the duplication still REPORTS: {:#?}",
        report.findings
    );
    assert!(!new[0].fails, "accept-drift demotes a new group to info");
    assert!(!report.failed());

    // Control: the same duplication unmarked gates as before.
    for n in 0..2 {
        fs::write(root.join(format!("n{n}.rs")), family_member(n)).unwrap();
    }
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert!(
        report.failed(),
        "unmarked new duplication must still gate: {:#?}",
        report.findings
    );
}

/// A copy added to a group that ALREADY exists at base is `worsened`. Marking
/// only the added (touched) copy waives the gate: the pre-existing untouched
/// members need no edit — the same `touched_accepts` rule IU uses.
#[test]
fn accept_drift_on_the_added_copy_demotes_worsened_to_info() {
    let repo = git_repo_with_family();
    let root = repo.path();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    let marked = with_pragma(&family_member(3), "reprise:accept-drift");
    fs::write(root.join("m3.rs"), &marked).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    let worsened: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "worsened")
        .collect();
    assert_eq!(
        worsened.len(),
        1,
        "the added copy still REPORTS: {:#?}",
        report.findings
    );
    assert!(
        !worsened[0].fails,
        "accept-drift on the touched member demotes worsened to info"
    );
    assert!(!report.failed());

    // Control: the same added copy unmarked gates.
    fs::write(root.join("m3.rs"), family_member(3)).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert!(
        report.failed(),
        "unmarked added copy must still gate: {:#?}",
        report.findings
    );
}

/// The contrast with `reprise:ignore`, also introduced in the same change: it
/// removes the unit from the corpus outright, so the group never forms and
/// NOTHING is reported — where accept-drift keeps the finding visible as info.
#[test]
fn ignore_in_the_same_change_suppresses_the_finding_entirely() {
    let repo = git_repo_with_family();
    let root = repo.path();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);

    let marked = with_pragma(&family_member(3), "reprise:ignore");
    fs::write(root.join("m3.rs"), &marked).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert!(
        report.findings.is_empty(),
        "ignore removes the unit, so no finding at all: {:#?}",
        report.findings
    );
    assert!(!report.failed());
}

// ---- git-env-scrub: hook-injected GIT_INDEX_FILE must not leak into
// reprise's own git children and clobber the CALLER's real index ----

/// `git commit` exports GIT_INDEX_FILE into every hook's environment,
/// pointing at the committing worktree's REAL index. `reprise check --base`,
/// on a base-state cache miss, shells out `git worktree add` (BaseWorktree::
/// add) to materialize a comparison checkout of the base ref. If that
/// subprocess inherits GIT_INDEX_FILE, its internal checkout writes the base
/// ref's tree into the CALLER's real index — silently discarding whatever was
/// staged (a hook's about-to-be-committed change). This drives `reprise`
/// through its own CLI binary (not `check::run` in-process) with
/// GIT_INDEX_FILE set on the child, exactly as a git hook would see it, and
/// asserts the caller's staged state and index file survive byte-for-byte.
#[test]
fn hook_injected_git_index_file_does_not_corrupt_caller_index() {
    let dir = git_repo_with_family();
    let root = dir.path();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "init"]);

    // Stage an uncommitted change — the CALLER's real staged state a
    // pre-commit hook would be about to commit.
    let f0 = root.join("m0.rs");
    let edited = family_member(0).replace("> 450", "> 999");
    fs::write(&f0, &edited).unwrap();
    git(root, &["add", "m0.rs"]);

    let before_diff = git_stdout(root, &["diff", "--cached"]);
    assert!(!before_diff.trim().is_empty(), "setup: nothing staged");

    // The repo's real index path, exactly what `git commit` exports as
    // GIT_INDEX_FILE into a pre-commit hook's environment. `git_repo_with_
    // family` is a plain (non-worktree) repo, so this is simply .git/index.
    let idx_path = root.join(".git").join("index");
    assert!(idx_path.is_file(), "expected a plain, non-worktree index");
    let before_idx = fs::read(&idx_path).unwrap();

    // First run of `check --base HEAD` on a fresh repo is always a base-state
    // cache miss, so it must exercise BaseWorktree::add. Spawn the actual
    // `reprise` binary (not the in-process `check::run`) with GIT_INDEX_FILE
    // set on it, so the test drives real child-process env inheritance.
    let bin = env!("CARGO_BIN_EXE_reprise");
    let _ = Command::new(bin)
        .args(["check"])
        .arg(root)
        .args(["--base", "HEAD"])
        .env("GIT_INDEX_FILE", &idx_path)
        .output()
        .unwrap();

    let after_diff = git_stdout(root, &["diff", "--cached"]);
    let after_idx = fs::read(&idx_path).unwrap();

    assert_eq!(
        before_diff, after_diff,
        "caller's staged diff changed — an inherited GIT_INDEX_FILE leaked \
         into a git child reprise spawned and clobbered the real index"
    );
    assert_eq!(
        before_idx, after_idx,
        "caller's real index file was overwritten — an inherited \
         GIT_INDEX_FILE leaked into a git child reprise spawned"
    );
}

/// Like `git`, but returns captured stdout instead of asserting on exit
/// status — used where the test inspects output rather than driving setup.
fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The inconsistent-update finding rebuilds its members from the base-state snapshot, which
/// carries each member's role: a drifted family of test helpers reports as `TestSupport`, not
/// as production code.
#[test]
fn inconsistent_update_members_carry_their_base_role() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let in_cfg_test = |src: String| format!("#[cfg(test)]\nmod helpers {{\n{src}\n}}\n");
    for n in 0..3 {
        fs::write(root.join(format!("m{n}.rs")), in_cfg_test(family_member(n))).unwrap();
    }
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    let edited = family_member(0)
        .replace("total", "running_sum")
        .replace("90", "77");
    fs::write(root.join("m0.rs"), in_cfg_test(edited)).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    let iu: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "inconsistent-update")
        .collect();
    assert_eq!(iu.len(), 1, "{:#?}", report.findings);
    assert!(
        iu[0]
            .group
            .members
            .iter()
            .all(|m| m.role == reprise::testrole::UnitRole::TestSupport),
        "{:#?}",
        iu[0].group.members
    );
}

/// D75: a micro group never gates `check` — and an inconsistent-update finding is about its
/// underlying group, so a drifted micro group reports at micro prominence and does not fail.
/// The family here is a near-normalized pair made micro by `micro_near_tokens`.
#[test]
fn inconsistent_update_on_a_micro_group_is_micro_and_does_not_fail() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let near_twin = family_member(1).replace(
        "out.push(String::from(\"aggregate: high\"));",
        "log_overflow(acc, cutoff);",
    );
    fs::write(root.join("m0.rs"), family_member(0)).unwrap();
    fs::write(root.join("m1.rs"), &near_twin).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    let mut cfg = Config::default();
    cfg.report.micro_near_tokens = 10_000;
    let scan = reprise::scan(root, &cfg).unwrap();
    assert!(
        scan.groups
            .iter()
            .any(|g| g.tier == reprise::report::Tier::NearNormalized
                && g.prominence == reprise::report::Prominence::Micro),
        "fixture must form a micro near group: {:#?}",
        scan.groups
    );
    let edited = family_member(0)
        .replace("total", "running_sum")
        .replace("90", "77");
    fs::write(root.join("m0.rs"), edited).unwrap();
    stage_all(root);
    let report = reprise::check::run(root, &cfg, "HEAD", None).unwrap();
    let iu: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "inconsistent-update")
        .collect();
    assert_eq!(iu.len(), 1, "{:#?}", report.findings);
    assert_eq!(iu[0].group.prominence, reprise::report::Prominence::Micro);
    assert!(
        !iu[0].fails,
        "a micro group's inconsistent update must not gate"
    );
    assert!(!report.failed(), "{:#?}", report.findings);
}
