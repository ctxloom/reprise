//! The internal-repeat report gate (D73): findings that are literal tables or tiny reps.
//!
//! Every one of the 21 internal-repeat groups the reviewers labelled on the ctxloom and
//! reprise self-scans was `incidental`; none strong. The fixtures below are those groups'
//! shapes, taken from the real code (ctxloom `archive.test.rs` zip headers, `gherkin_*.test.rs`
//! `project.write` fixtures, reprise `ir/pass.rs` `it.next().expect(..)` destructuring). The
//! KEEP fixtures are the three true positives the tier has: the wild `w9_ripgrep_cpufeatures`
//! shape (m4a's S44), and phase2's unrolled loop — kept here as the precision/recall pair the
//! rule is calibrated between.
//!
//! The DROP fixtures each reproduce the false positive with the gate switched off
//! (`the_rule_can_be_switched_off`).

use reprise::config::{Config, LiteralTableRepeats};
use reprise::report::Prominence;
use reprise::report::ScanReport;
use std::fs;
use tempfile::TempDir;

fn scan(ext: &str, src: &str, cfg: &Config) -> ScanReport {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join(format!("m.{ext}")), src).unwrap();
    let mut cfg = cfg.clone();
    cfg.cache.mode = reprise::config::CacheMode::Off;
    reprise::scan(dir.path(), &cfg).unwrap()
}

fn internal_repeats(r: &ScanReport) -> usize {
    r.groups
        .iter()
        .chain(r.test_groups.iter())
        .filter(|g| g.tier.to_string() == "internal-repeat")
        .count()
}

/// ctxloom-other g780/g781/g1364: `out.extend(N.to_le_bytes())` x6 — each line writes a
/// different header field; after literal erasure every line is the same 8 tokens.
const ZIP_HEADER: &str = r#"
fn local_header(out: &mut Vec<u8>, crc: u32, name: &str) {
    let size = name.len();
    out.extend(0x0403_4b50u32.to_le_bytes());
    out.extend(45u16.to_le_bytes());
    out.extend(0x0800u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0x21u16.to_le_bytes());
    out.extend(crc.to_le_bytes());
    out.extend((size as u16).to_le_bytes());
    out.extend(name.as_bytes());
}
"#;

/// ctxloom-other g1362/g1363: a fixture writing distinct files. 16 tokens per rep (above the
/// per-rep floor), so this pins the LITERAL-TABLE half of the rule: one statement per rep,
/// and only literal values vary between reps.
const FIXTURE_WRITES: &str = r#"
fn team_profile(project: &Project, root: &str) {
    project.write(
        &format!("{root}/prompts/onboarding.md"),
        &format!("---\ndescription: the team's onboarding command\n---\n"),
    );
    project.write(
        &format!("{root}/mcp/toolserver.yaml"),
        &format!("command: serve\nargs:\n  - \"--flag\"\n"),
    );
    project.write(
        &format!("{root}/hooks/session_start/team-hook.yaml"),
        &format!("type: command\ncommand: 'echo hi'\n"),
    );
    project.profile(root, "team");
}
"#;

/// reprise g304/g305 (`src/ir/pass.rs`): destructuring three children — 10 tokens per rep,
/// locals vary (`l`/`op`/`r`), so this pins the PER-REP FLOOR half of the rule.
const NEXT_EXPECT: &str = r#"
fn split_binop(inner: Node) -> (Node, Node, Node) {
    let span = inner.span;
    let mut it = inner.children.into_iter();
    let l = it.next().expect("binop left");
    let op = it.next().expect("binop op");
    let r = it.next().expect("binop right");
    check(span);
    (l, op, r)
}
"#;

/// The wild `w9_ripgrep_cpufeatures` true positive (= m4a's S44 shape): two statements per
/// rep, a fresh local bound and used in each — 18 tokens per rep, locals vary.
const CPU_FEATURES: &str = r#"
fn runtime_cpu_features() -> Vec<String> {
    let mut features = vec![];
    let sse2 = is_x86_feature_detected!("sse2");
    features.push(format!("{sign}SSE2", sign = sign(sse2)));
    let ssse3 = is_x86_feature_detected!("ssse3");
    features.push(format!("{sign}SSSE3", sign = sign(ssse3)));
    let avx2 = is_x86_feature_detected!("avx2");
    features.push(format!("{sign}AVX2", sign = sign(avx2)));
    features
}
"#;

/// phase2's unrolled loop: the reps differ ONLY in a literal (`state[0]`/`[1]`/`[2]`) — it is
/// literal-only variance, and still the tier's canonical true positive. A rule that drops
/// every literal-only run (rather than literal-only SINGLE-STATEMENT runs) loses it.
const PY_UNROLLED: &str = "def mix_rounds(state, seed):\n    acc = seed\n    acc = rotate(acc, 7)\n    acc = acc ^ mash(state[0], 31)\n    acc = acc + 1442695\n    acc = acc ^ (acc >> 13)\n    acc = acc * 636413\n    acc = rotate(acc, 7)\n    acc = acc ^ mash(state[1], 31)\n    acc = acc + 1442695\n    acc = acc ^ (acc >> 13)\n    acc = acc * 636413\n    acc = rotate(acc, 7)\n    acc = acc ^ mash(state[2], 31)\n    acc = acc + 1442695\n    acc = acc ^ (acc >> 13)\n    acc = acc * 636413\n    return acc\n";

#[test]
fn zip_header_literal_table_is_not_an_internal_repeat() {
    let r = scan("rs", ZIP_HEADER, &Config::default());
    assert_eq!(internal_repeats(&r), 0, "{:#?}", r.groups);
}

#[test]
fn fixture_write_literal_table_is_not_an_internal_repeat() {
    let r = scan("rs", FIXTURE_WRITES, &Config::default());
    assert_eq!(internal_repeats(&r), 0, "{:#?}", r.groups);
}

#[test]
fn small_destructuring_run_is_not_an_internal_repeat() {
    let r = scan("rs", NEXT_EXPECT, &Config::default());
    assert_eq!(internal_repeats(&r), 0, "{:#?}", r.groups);
}

#[test]
fn cpu_feature_rerollable_run_is_still_an_internal_repeat() {
    let r = scan("rs", CPU_FEATURES, &Config::default());
    assert_eq!(internal_repeats(&r), 1, "{:#?}", r.groups);
}

#[test]
fn unrolled_loop_with_literal_only_variance_is_still_an_internal_repeat() {
    let r = scan("py", PY_UNROLLED, &Config::default());
    assert_eq!(internal_repeats(&r), 1, "{:#?}", r.groups);
}

/// The suppressions are counted, never silent (CLAUDE.md: a mechanism nothing counts can
/// run forever unmeasured).
#[test]
fn suppressed_internal_repeats_are_counted_in_stats() {
    let r = scan("rs", ZIP_HEADER, &Config::default());
    let s = &r.stats;
    assert!(
        s.internal_repeats_below_rep_floor + s.internal_repeats_literal_table >= 1,
        "{s:#?}"
    );
}

/// Restoring the pre-rule behaviour is one config edit: floor 0 + literal tables kept.
#[test]
fn the_rule_can_be_switched_off() {
    let mut cfg = Config::default();
    cfg.thresholds.repeat_min_template_tokens = 0;
    cfg.report.literal_table_repeats = LiteralTableRepeats::Report;
    for (ext, src) in [
        ("rs", ZIP_HEADER),
        ("rs", FIXTURE_WRITES),
        ("rs", NEXT_EXPECT),
    ] {
        assert_eq!(internal_repeats(&scan(ext, src, &cfg)), 1, "{src}");
    }
}

/// The internal-repeat findings' prominences, in report order.
fn repeat_prominences(r: &ScanReport) -> Vec<Prominence> {
    r.groups
        .iter()
        .chain(r.test_groups.iter())
        .filter(|g| g.tier.to_string() == "internal-repeat")
        .map(|g| g.prominence)
        .collect()
}

/// `literal_table_repeats` (D73): "drop" (default) removes a literal table, "report" keeps it
/// as a substantial finding, "micro" keeps it at `Prominence::Micro` — reported, ranked last,
/// never gating `check`. Every mode counts it in `stats.internal_repeats_literal_table`.
#[test]
fn literal_table_mode_drops_reports_or_demotes() {
    for (mode, want) in [
        (LiteralTableRepeats::Drop, vec![]),
        (LiteralTableRepeats::Report, vec![Prominence::Substantial]),
        (LiteralTableRepeats::Micro, vec![Prominence::Micro]),
    ] {
        let mut cfg = Config::default();
        cfg.thresholds.repeat_min_template_tokens = 0;
        cfg.report.literal_table_repeats = mode;
        let r = scan("rs", ZIP_HEADER, &cfg);
        assert_eq!(repeat_prominences(&r), want, "{mode:?}");
        assert_eq!(r.stats.internal_repeats_literal_table, 1, "{mode:?}");
    }
}

/// A rerollable run that is NOT a literal table is substantial in every mode.
#[test]
fn literal_table_mode_leaves_other_repeats_alone() {
    for mode in [
        LiteralTableRepeats::Drop,
        LiteralTableRepeats::Report,
        LiteralTableRepeats::Micro,
    ] {
        let mut cfg = Config::default();
        cfg.report.literal_table_repeats = mode;
        let r = scan("rs", CPU_FEATURES, &cfg);
        assert_eq!(
            repeat_prominences(&r),
            vec![Prominence::Substantial],
            "{mode:?}"
        );
    }
}

#[test]
fn literal_table_mode_parses_from_toml_and_rejects_booleans() {
    let parse = |t: &str| toml::from_str::<Config>(t);
    for (text, want) in [
        ("drop", LiteralTableRepeats::Drop),
        ("report", LiteralTableRepeats::Report),
        ("micro", LiteralTableRepeats::Micro),
    ] {
        let cfg = parse(&format!("[report]\nliteral_table_repeats = \"{text}\"\n")).unwrap();
        assert_eq!(cfg.report.literal_table_repeats, want);
    }
    assert_eq!(
        Config::default().report.literal_table_repeats,
        LiteralTableRepeats::Drop
    );
    assert!(parse("[report]\nliteral_table_repeats = true\n").is_err());
    assert!(parse("[report]\nliteral_table_repeats = \"keep\"\n").is_err());
}
