//! Micro-exact (D82): an exact duplicate of a unit below the unit floor is reported as an
//! `exact-normalized` group at `prominence: micro` when it passes the admission gate
//! (`[thresholds] micro_exact_min_tokens` / `_min_kinds` / `_max_literal_buckets`). It is never
//! a new tier or section, never fails `check`, and `micro_exact_min_tokens = 0` turns it off.

use reprise::ScanReport;
use reprise::config::Config;
use reprise::report::{Prominence, Tier};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// A small helper with real structure and external names: under the IR floor (33), over the
/// micro floor (15), more than 8 distinct kinds, two external names, no literal.
const HELPER: &str = "fn detail_of(err: &Error, depth: usize) -> String {\n    \
    if depth > limit() { return err.summary(); }\n    \
    err.source().map(render_detail).unwrap()\n}\n";

/// The same size class, but a literal-parameterised stub with too few kinds to be a helper.
const STUB: &str = "fn mode(&self) -> Mode {\n    \
    Mode::parse(\"alpha\", \"beta\", 3, 4, 5, \"gamma\", 6, 7)\n}\n";

fn scan_files(files: &[(&str, &str)], cfg: &Config) -> (ScanReport, TempDir) {
    let dir = TempDir::new().unwrap();
    for (name, src) in files {
        fs::write(dir.path().join(name), src).unwrap();
    }
    let mut cfg = cfg.clone();
    cfg.cache.mode = reprise::config::CacheMode::Off;
    let r = reprise::scan(dir.path(), &cfg).unwrap();
    (r, dir)
}

fn names(r: &ScanReport) -> Vec<(Tier, Prominence, Vec<String>)> {
    r.groups
        .iter()
        .map(|g| {
            let mut n: Vec<String> = g
                .members
                .iter()
                .map(|m| {
                    format!(
                        "{}:{}",
                        Path::new(&m.file).file_name().unwrap().to_string_lossy(),
                        m.name
                    )
                })
                .collect();
            n.sort();
            (g.tier, g.prominence, n)
        })
        .collect()
}

#[test]
fn the_fixture_units_are_below_the_floor_and_above_the_micro_floor() {
    let cfg = Config::default();
    let li = std::sync::Arc::new(reprise::intern::LabelInterner::new());
    for src in [HELPER, STUB] {
        let u = &reprise::unit::units_from_source_with_interner(
            src,
            reprise::lang::Lang::Rust,
            &cfg,
            &li,
        )[0];
        let f = reprise::group::exact_features(u.tree.expect_resident());
        eprintln!("{}: {} tokens, {f:?}", u.name, u.token_count);
        assert!(
            u.token_count < cfg.min_unit_floor()
                && u.token_count >= cfg.thresholds.micro_exact_min_tokens,
            "{} tokens: {src}",
            u.token_count
        );
    }
}

#[test]
fn a_cross_file_below_floor_copy_is_a_micro_exact_normalized_group() {
    let (r, _d) = scan_files(&[("a.rs", HELPER), ("b.rs", HELPER)], &Config::default());
    assert_eq!(
        names(&r),
        vec![(
            Tier::ExactNormalized,
            Prominence::Micro,
            vec!["a.rs:detail_of".to_string(), "b.rs:detail_of".to_string()]
        )],
        "{:#?}",
        r.groups
    );
    assert_eq!(r.stats.micro_by_tier.get("exact-normalized"), Some(&1));
}

#[test]
fn a_literal_stub_copy_is_rejected_and_counted() {
    let (r, _d) = scan_files(&[("a.rs", STUB), ("b.rs", STUB)], &Config::default());
    assert!(r.groups.is_empty(), "{:#?}", r.groups);
    assert_eq!(r.stats.micro_exact_rejected, 1);
}

#[test]
fn a_same_file_copy_needs_no_literal() {
    // Same file: the cross-file arm is closed, so admission falls to the literal arm.
    let same_file = format!("{HELPER}\n{}", HELPER.replace("detail_of", "detail_again"));
    let (r, _d) = scan_files(&[("a.rs", &same_file)], &Config::default());
    assert_eq!(r.groups.len(), 1, "no literal: admitted: {:#?}", r.groups);
    let with_literal = same_file.replace("depth > limit()", "depth > 4");
    let (r, _d) = scan_files(&[("a.rs", &with_literal)], &Config::default());
    assert!(
        r.groups.is_empty(),
        "same file with a literal: {:#?}",
        r.groups
    );
}

#[test]
fn micro_exact_min_tokens_zero_disables_the_pass() {
    let mut cfg = Config::default();
    cfg.thresholds.micro_exact_min_tokens = 0;
    let (r, _d) = scan_files(&[("a.rs", HELPER), ("b.rs", HELPER)], &cfg);
    assert!(r.groups.is_empty(), "{:#?}", r.groups);
    assert_eq!(r.stats.micro_exact_rejected, 0);
}

#[test]
fn a_copy_nested_in_a_reported_unit_is_suppressed() {
    // The helper as a nested fn inside a duplicated above-floor fn: the outer exact group
    // reports, and the nested micro copy is contained by its members, so it does not.
    let outer = format!(
        "pub fn process(entries: &[(String, i64)], cutoff: i64, err: &Error) -> Vec<String> {{\n    \
         {}\n    let mut out = Vec::new();\n    for (label, score) in entries {{\n        \
         if *score < cutoff {{ continue; }}\n        out.push(format!(\"{{label}}: {{score}}\"));\n        \
         out.push(detail_of(err, out.len()));\n    }}\n    out\n}}\n",
        HELPER.replace('\n', "\n    ")
    );
    let (r, _d) = scan_files(&[("a.rs", &outer), ("b.rs", &outer)], &Config::default());
    assert!(
        r.stats.units_below_floor >= 2,
        "the nested copies are extracted units"
    );
    let got = names(&r);
    assert!(
        got.iter()
            .all(|(_, _, n)| !n.iter().any(|m| m.ends_with(":detail_of"))),
        "{got:#?}"
    );
    assert!(
        got.iter()
            .any(|(t, p, _)| *t == Tier::ExactNormalized && *p == Prominence::Substantial),
        "{got:#?}"
    );
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Micro never gates `check` (D75): a change that adds a micro-exact copy reports it, but
/// does not fail.
#[test]
fn a_new_micro_exact_copy_does_not_fail_check() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("a.rs"), HELPER).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    fs::write(root.join("b.rs"), HELPER).unwrap();
    git(root, &["add", "."]);
    let report = reprise::check::run(root, &Config::default(), "HEAD", None).unwrap();
    assert!(!report.failed(), "{:#?}", report.findings);
}
