//! Inline-accounting contract (workstream A): text spliced in by the inliner may help
//! ALIGN two units, but a match must stand on source-present (caller-written) code.
//!
//! - DETECTION is kept: a function that calls a helper still matches a function with the
//!   helper's body written out — even when the calling side is a thin wrapper.
//! - SCORING counts only source-present text: a callee body both members spliced exists
//!   once in the source, so it can neither make two callers "match" nor inflate a group's
//!   token_count/value or dilute its divergence.

use reprise::config::Config;
use reprise::lang::Lang;
use reprise::report::{Group, ScanReport};
use std::fs;
use tempfile::TempDir;

fn scan(sources: &[&str]) -> ScanReport {
    let dir = TempDir::new().unwrap();
    for (i, src) in sources.iter().enumerate() {
        fs::write(dir.path().join(format!("m{i}.rs")), src).unwrap();
    }
    reprise::scan(dir.path(), &Config::default()).unwrap()
}

/// Reportable groups (main section) containing both named units.
fn groups_with<'a>(r: &'a ScanReport, a: &str, b: &str) -> Vec<&'a Group> {
    r.groups
        .iter()
        .chain(&r.test_groups)
        .filter(|g| g.members.iter().any(|m| m.name == a) && g.members.iter().any(|m| m.name == b))
        .collect()
}

/// A ~100-token helper, shared by the callers below.
const HELPER: &str = r#"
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

/// Two 2-statement steps that share only the helper call: their own code differs.
const THIN_CALLERS: &str = r#"
fn step_answered(world: &mut World) {
    let got = settle_marks(&world.lines, "answer:", 3);
    world.answers.extend(got);
}

fn step_rehosted(world: &mut World) {
    let got = settle_marks(&world.history, "host:", 9);
    assert!(got.len() > world.hosts, "rehost count");
}
"#;

#[test]
fn thin_callers_sharing_a_helper_do_not_group() {
    let r = scan(&[HELPER, THIN_CALLERS]);
    let gs = groups_with(&r, "step_answered", "step_rehosted");
    assert!(
        gs.is_empty(),
        "two thin callers matched on the helper's spliced body alone: {:?}",
        gs.iter()
            .map(|g| (g.tier.to_string(), g.token_count))
            .collect::<Vec<_>>()
    );
}

/// Callers with real own code that DIVERGES beyond max_divergence; the shared helper's
/// spliced body would dilute the divergence under the threshold if it were counted.
const DIVERGING_CALLERS: &str = r#"
fn render_report(world: &mut World, cap: usize) -> usize {
    let rows = settle_marks(&world.lines, "row:", cap);
    let mut width = 0;
    for r in &rows {
        width = width.max(r.len());
    }
    world.width = width + 2;
    rows.len()
}

fn audit_report(world: &mut World, cap: usize) -> usize {
    let rows = settle_marks(&world.lines, "row:", cap);
    let mut width = 0;
    for r in &rows {
        world.flags.push(r.clone());
    }
    world.audited = true;
    width
}
"#;

#[test]
fn diverging_callers_are_not_made_similar_by_a_shared_helper() {
    let r = scan(&[HELPER, DIVERGING_CALLERS]);
    let inline: Vec<_> = groups_with(&r, "render_report", "audit_report")
        .into_iter()
        .filter(|g| g.tier.to_string() == "inline-assisted")
        .collect();
    assert!(
        inline.is_empty(),
        "a shared helper's spliced mass diluted the callers' divergence: {:?}",
        inline
            .iter()
            .map(|g| (g.token_count, g.divergence))
            .collect::<Vec<_>>()
    );
}

/// The Type-3-behind-helper-extraction case, with the CALLING side as thin as it gets
/// while still receiving a variant (2 statements): one function calls the helper, the
/// other has the helper's body written out.
const THIN_CALL_SIDE: &str = r#"
fn collect_answers(world: &mut World) -> Vec<String> {
    let lines = world.lines.clone();
    settle_marks(&lines, "answer:", 3)
}
"#;

const WRITTEN_OUT_SIDE: &str = r#"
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

#[test]
fn written_out_vs_thin_helper_call_still_groups() {
    let r = scan(&[HELPER, THIN_CALL_SIDE, WRITTEN_OUT_SIDE]);
    let gs = groups_with(&r, "collect_answers", "collect_answers_flat");
    assert!(
        !gs.is_empty(),
        "helper extraction hid a clone: the thin caller no longer matches the written-out copy"
    );
}

#[test]
fn written_out_vs_call_scores_only_source_present_tokens() {
    let r = scan(&[HELPER, THIN_CALL_SIDE, WRITTEN_OUT_SIDE]);
    let g = groups_with(&r, "collect_answers", "collect_answers_flat")
        .into_iter()
        .find(|g| g.tier.to_string() == "inline-assisted")
        .expect("an inline-assisted group joins the two");
    // The written-out side's tokens are real source and count; the calling side's spliced
    // body does not. So the group can never be bigger than the written-out unit itself.
    let flat = reprise::unit::units_from_source(WRITTEN_OUT_SIDE, Lang::Rust, &Config::default());
    let flat_tokens = flat.iter().map(|u| u.token_count).max().unwrap();
    assert!(
        g.token_count <= flat_tokens,
        "group token_count {} exceeds the written-out unit's own {} tokens",
        g.token_count,
        flat_tokens
    );
}
