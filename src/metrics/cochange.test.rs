//! The constructed history IS the oracle: every test builds a throwaway git
//! repo with `std::process::Command` (same convention as `source.test.rs`)
//! and asserts against the exact change sets it wrote, computed by hand.

use super::*;
use crate::config::MetricsCfg;
use std::process::Command;

fn git(root: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .expect("git")
        .status
        .success();
    assert!(ok, "git {args:?} failed");
}

fn init(dir: &tempfile::TempDir) {
    git(dir.path(), &["init", "-q"]);
}

fn write(dir: &tempfile::TempDir, rel: &str, content: &str) {
    std::fs::write(dir.path().join(rel), content).expect("write");
}

fn commit(dir: &tempfile::TempDir, msg: &str) {
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", msg]);
}

/// Every pair a query returns must satisfy `a < b` and `a != b` — the "no
/// self-pairs, one canonical spelling" invariant checked across every test's
/// result, not just the dedicated test for it.
fn assert_pairs_well_formed(cc: &CoChange) {
    for p in &cc.pairs {
        assert!(p.a < p.b, "pair not canonically ordered: {p:?}");
    }
}

// ---- 1. Two files co-change in 3 commits; a third changes alone ----

#[test]
fn two_coupled_files_and_one_alone_have_hand_computed_support_and_confidence() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    write(&dir, "x.rs", "fn x() {}\n");
    commit(&dir, "add x"); // touches x: 1
    write(&dir, "y.rs", "fn y() {}\n");
    commit(&dir, "add y"); // touches y: 1
    write(&dir, "z.rs", "fn z() {}\n");
    commit(&dir, "add z"); // touches z: 1 (never paired with anything)

    for n in 0..3 {
        write(&dir, "x.rs", &format!("fn x() {{ let n = {n}; }}\n"));
        write(&dir, "y.rs", &format!("fn y() {{ let n = {n}; }}\n"));
        commit(&dir, &format!("couple {n}")); // touches x: +1, y: +1, together
    }
    // x changes once more WITHOUT y, to make confidence directional/asymmetric.
    write(&dir, "x.rs", "fn x() { let solo = true; }\n");
    commit(&dir, "x solo");

    write(&dir, "z.rs", "fn z() { let solo = true; }\n");
    commit(&dir, "z solo"); // z alone again; still never paired

    let cfg = Config::default();
    let cc = co_change(dir.path(), &cfg, 100).expect("co_change");

    assert_eq!(cc.commits_walked, 8);
    assert_eq!(cc.commits_dropped_bulk, 0);
    assert_pairs_well_formed(&cc);

    // x touched in: add x, couple*3, x solo = 5. y touched in: add y, couple*3 = 4.
    // support(x,y) = 3 (only the "couple" commits touch both).
    assert_eq!(
        cc.pairs.len(),
        1,
        "z must never pair with anything: {:?}",
        cc.pairs
    );
    let p = &cc.pairs[0];
    assert_eq!(p.a, "x.rs");
    assert_eq!(p.b, "y.rs");
    assert_eq!(p.support, 3);
    assert!((p.confidence_a_to_b - 3.0 / 5.0).abs() < 1e-9);
    assert!((p.confidence_b_to_a - 3.0 / 4.0).abs() < 1e-9);

    assert_eq!(cc.files_seen, 3);
}

// ---- 2. `cochange_min_support` excludes a pair that co-changed only once ----

#[test]
fn min_support_excludes_a_single_co_change() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    write(&dir, "a.rs", "fn a() {}\n");
    write(&dir, "b.rs", "fn b() {}\n");
    commit(&dir, "add both"); // the ONE co-change of (a,b)
    write(&dir, "a.rs", "fn a() { let x = 1; }\n");
    commit(&dir, "a solo"); // a touched again, alone

    let cfg = Config::default();
    assert_eq!(
        cfg.metrics.cochange_min_support, 2,
        "default floor assumed by this test"
    );
    let cc = co_change(dir.path(), &cfg, 100).expect("co_change");

    assert_eq!(cc.commits_walked, 2);
    assert!(
        cc.pairs.is_empty(),
        "support-1 pair must be excluded by the default min_support=2: {:?}",
        cc.pairs
    );
}

// ---- 3. A rename keeps ONE series; support spans the rename ----

/// Git's rename detector needs real content to score similarity against — a
/// one-line file edited in the SAME commit as its rename falls below git's
/// minimum-blob-size floor for the expensive break/similarity path (confirmed
/// empirically: a single changed line in an 11-line file scores `R090` and is
/// detected, the same edit in a 1-line file is reported as a plain `D`+`A`
/// instead). This body is sized to stay reliably above that floor.
fn sized_body(marker: &str, n: i32) -> String {
    format!(
        "fn {marker}() {{\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    \
         let d = 4;\n    let e = 5;\n    let f = 6;\n    let g = 7;\n    let h = 8;\n    \
         let n = {n};\n}}\n"
    )
}

#[test]
fn a_rename_keeps_one_series_and_support_spans_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    write(&dir, "old.rs", &sized_body("old", 0));
    write(&dir, "y.rs", &sized_body("y", 0));
    commit(&dir, "add old+y"); // co-change occurrence 1

    write(&dir, "old.rs", &sized_body("old", 1));
    write(&dir, "y.rs", &sized_body("y", 1));
    commit(&dir, "modify old+y"); // occurrence 2

    git(dir.path(), &["mv", "old.rs", "new.rs"]);
    write(&dir, "new.rs", &sized_body("old", 2));
    write(&dir, "y.rs", &sized_body("y", 2));
    commit(&dir, "rename old->new, modify y"); // occurrence 3 (rename+edit = ONE file event)

    write(&dir, "new.rs", &sized_body("old", 3));
    write(&dir, "y.rs", &sized_body("y", 3));
    commit(&dir, "modify new+y"); // occurrence 4

    let cfg = Config::default();
    let cc = co_change(dir.path(), &cfg, 100).expect("co_change");

    assert_eq!(cc.commits_walked, 4);
    assert_pairs_well_formed(&cc);
    assert!(
        cc.pairs.iter().all(|p| p.a != "old.rs" && p.b != "old.rs"),
        "old.rs must never appear as its own series after the rename: {:?}",
        cc.pairs
    );
    assert_eq!(
        cc.pairs.len(),
        1,
        "renamed file + y.rs must collapse to exactly one series/pair: {:?}",
        cc.pairs
    );
    let p = &cc.pairs[0];
    assert_eq!(p.a, "new.rs");
    assert_eq!(p.b, "y.rs");
    assert_eq!(
        p.support, 4,
        "support must span pre- and post-rename commits"
    );
    assert!((p.confidence_a_to_b - 1.0).abs() < 1e-9);
    assert!((p.confidence_b_to_a - 1.0).abs() < 1e-9);
}

// ---- 3b. A rename CHAIN (A->B->C) also collapses to one series ----
// Not explicitly settled by the WP6c prompt (escalation #2); this pins down
// the chosen behavior: canonicalization chases the rename map transitively,
// so a mid-history double-rename still reads as one file across its whole life.

#[test]
fn a_rename_chain_a_to_b_to_c_stays_one_series() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    write(&dir, "a.rs", "fn f() {}\n");
    commit(&dir, "add a"); // 1
    git(dir.path(), &["mv", "a.rs", "b.rs"]);
    commit(&dir, "rename a->b"); // 2
    git(dir.path(), &["mv", "b.rs", "c.rs"]);
    commit(&dir, "rename b->c"); // 3
    write(&dir, "c.rs", "fn f() { let x = 1; }\n");
    commit(&dir, "modify c"); // 4

    let cfg = Config::default();
    let cc = co_change(dir.path(), &cfg, 100).expect("co_change");

    assert_eq!(cc.commits_walked, 4);
    // A lone file (however many times renamed) never generates a PAIR — this
    // asserts the chain didn't fracture into phantom multi-node coupling.
    assert!(
        cc.pairs.is_empty(),
        "a solo renamed-chain file must pair with nothing: {:?}",
        cc.pairs
    );
    assert_eq!(
        cc.files_seen, 1,
        "the whole chain must collapse to ONE node, not three"
    );
}

// ---- 4. A bulk commit above the cap is dropped and counted ----

#[test]
fn bulk_commit_is_dropped_and_counted_visibly() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    // A 6-file bulk commit, with the cap set to 3: every pair among these six
    // must be absent, and the six files must never even enter `files_seen`.
    for i in 0..6 {
        write(&dir, &format!("f{i}.rs"), &format!("fn f{i}() {{}}\n"));
    }
    commit(&dir, "bulk sweep of 6 files");

    // A legitimate, small co-change that reaches min_support on its own —
    // if the bulk commit were mistakenly counted, this pair's support/touch
    // counts would be off by one.
    write(&dir, "f0.rs", "fn f0() { let n = 1; }\n");
    write(&dir, "f1.rs", "fn f1() { let n = 1; }\n");
    commit(&dir, "couple f0+f1 (1)");
    write(&dir, "f0.rs", "fn f0() { let n = 2; }\n");
    write(&dir, "f1.rs", "fn f1() { let n = 2; }\n");
    commit(&dir, "couple f0+f1 (2)");

    let cfg = Config {
        metrics: MetricsCfg {
            cochange_max_commit_files: 3,
            ..MetricsCfg::default()
        },
        ..Config::default()
    };
    let cc = co_change(dir.path(), &cfg, 100).expect("co_change");

    assert_eq!(cc.commits_walked, 3);
    assert_eq!(cc.commits_dropped_bulk, 1);
    assert_pairs_well_formed(&cc);
    assert_eq!(
        cc.pairs.len(),
        1,
        "only the small couple must survive: {:?}",
        cc.pairs
    );
    let p = &cc.pairs[0];
    assert_eq!(p.a, "f0.rs");
    assert_eq!(p.b, "f1.rs");
    assert_eq!(
        p.support, 2,
        "the bulk commit must not inflate support to 3"
    );
    assert!((p.confidence_a_to_b - 1.0).abs() < 1e-9);
    assert!((p.confidence_b_to_a - 1.0).abs() < 1e-9);
    // The dropped commit's 6 files must never enter the graph at all.
    assert_eq!(
        cc.files_seen, 2,
        "bulk-commit files must not leak into files_seen: {:?}",
        cc
    );
}

// ---- 5. A non-source file never becomes a co-change participant ----

#[test]
fn non_source_file_is_not_a_co_change_participant() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    write(&dir, "x.rs", "fn x() {}\n");
    commit(&dir, "add x");
    write(&dir, "x.rs", "fn x() { let n = 1; }\n");
    write(&dir, "README.md", "one\n");
    commit(&dir, "x + readme (1)");
    write(&dir, "x.rs", "fn x() { let n = 2; }\n");
    write(&dir, "README.md", "two\n");
    commit(&dir, "x + readme (2)");

    let cfg = Config::default();
    let cc = co_change(dir.path(), &cfg, 100).expect("co_change");

    assert_eq!(cc.commits_walked, 3);
    assert!(
        cc.pairs.is_empty(),
        "README.md must never pair with x.rs even though it co-changed twice: {:?}",
        cc.pairs
    );
    assert_eq!(
        cc.files_seen, 1,
        "README.md must not even be counted as a node"
    );
}

// ---- 6. A file never pairs with itself ----

#[test]
fn a_file_never_pairs_with_itself() {
    // Natural git history cannot put the same path twice in one commit's
    // status list (a git tree cannot hold a path twice), so this drives the
    // internal pairing helper directly with a file list carrying a forced
    // duplicate (the shape a buggy canonicalization chase could produce).
    let files = vec!["a.rs".to_string(), "a.rs".to_string(), "b.rs".to_string()];
    let pairs = commit_pairs(&files);
    assert!(
        pairs.iter().all(|(a, b)| a != b),
        "a duplicated file in one commit's set must never produce a self-pair: {pairs:?}"
    );
    assert_eq!(pairs, vec![("a.rs".to_string(), "b.rs".to_string())]);
}

// ---- 7. An empty/shallow history reports the truth, not a silent empty matrix ----

#[test]
fn shallow_clone_reports_the_true_walked_count_not_the_requested_max() {
    let src = tempfile::tempdir().expect("tempdir");
    init(&src);
    for i in 0..5 {
        write(&src, "f.rs", &format!("fn f() {{ let n = {i}; }}\n"));
        commit(&src, &format!("commit {i}"));
    }

    let dest = tempfile::tempdir().expect("tempdir");
    // Remove the empty dir tempfile just created so `git clone` can create it.
    std::fs::remove_dir(dest.path()).expect("rmdir");
    let ok = Command::new("git")
        .args(["clone", "--depth", "1", "--no-local", "-q"])
        .arg(format!("file://{}", src.path().display()))
        .arg(dest.path())
        .output()
        .expect("git clone")
        .status
        .success();
    assert!(ok, "shallow clone failed");

    let cfg = Config::default();
    // Ask for far more than the 5 real commits (and MUCH more than the 1
    // commit a depth-1 clone actually has) — a caller who trusted the
    // request, not the truth, would believe it walked 500.
    let cc = co_change(dest.path(), &cfg, 500).expect("co_change");

    assert_eq!(
        cc.commits_walked, 1,
        "a depth-1 shallow clone must report exactly what git could walk, not the requested max"
    );
}

// ---- 9. A scan root BELOW the repo root ----

/// `git log` names files from the REPO root and reports the whole repo, but a
/// metrics run is scoped to its SCAN root and names nodes relative to it. Run
/// against a subdirectory, the two disagree twice over: every path gains a
/// prefix the other layers never use, and files from outside the scan appear
/// as if they were in it. WP7 compares this layer against the static one by
/// node NAME, so a prefix mismatch does not error — it silently finds nothing.
#[test]
fn a_scan_root_below_the_repo_root_yields_scan_relative_paths_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    std::fs::create_dir_all(dir.path().join("sub/pkg")).expect("mkdir");
    std::fs::create_dir_all(dir.path().join("outside")).expect("mkdir");
    write(&dir, "sub/pkg/a.rs", "fn a() {}\n");
    write(&dir, "sub/pkg/b.rs", "fn b() {}\n");
    write(&dir, "outside/o.rs", "fn o() {}\n");
    commit(&dir, "one");
    for n in 0..2 {
        write(
            &dir,
            "sub/pkg/a.rs",
            &format!("fn a() {{ let _ = {n}; }}\n"),
        );
        write(
            &dir,
            "sub/pkg/b.rs",
            &format!("fn b() {{ let _ = {n}; }}\n"),
        );
        write(
            &dir,
            "outside/o.rs",
            &format!("fn o() {{ let _ = {n}; }}\n"),
        );
        commit(&dir, "together");
    }

    let scan_root = dir.path().join("sub");
    let cc = co_change(&scan_root, &Config::default(), 50).expect("co_change");
    assert_pairs_well_formed(&cc);

    let names: Vec<(&str, &str)> = cc
        .pairs
        .iter()
        .map(|p| (p.a.as_str(), p.b.as_str()))
        .collect();
    assert!(
        names.contains(&("pkg/a.rs", "pkg/b.rs")),
        "paths must be relative to the SCAN root, not the repo root: {names:?}"
    );
    assert!(
        cc.pairs
            .iter()
            .all(|p| !p.a.contains("outside") && !p.b.contains("outside")),
        "a file outside the scan root is not in this scan: {names:?}"
    );
}

// ---- 10. The bulk-drop boundary is inclusive of the cap ----

/// `cochange_max_commit_files` is a MAXIMUM: a commit touching exactly that many
/// files is kept, and only one MORE is bulk-refactor noise. Off by one here
/// silently discards the largest commits a project legitimately makes, and the
/// result still looks like a clean matrix.
#[test]
fn a_commit_touching_exactly_the_cap_is_kept_not_dropped() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    for i in 0..3 {
        write(&dir, &format!("f{i}.rs"), &format!("fn f{i}() {{}}\n"));
    }
    commit(&dir, "exactly three files");
    for i in 0..3 {
        write(
            &dir,
            &format!("f{i}.rs"),
            &format!("fn f{i}() {{ let n = 1; }}\n"),
        );
    }
    commit(&dir, "exactly three again");

    let cfg = Config {
        metrics: MetricsCfg {
            cochange_max_commit_files: 3,
            ..MetricsCfg::default()
        },
        ..Config::default()
    };
    let cc = co_change(dir.path(), &cfg, 100).expect("co_change");
    assert_eq!(
        cc.commits_dropped_bulk, 0,
        "3 files at a cap of 3 is not bulk"
    );
    assert_eq!(cc.files_seen, 3);
    // All three pairs among the three files, at support 2.
    assert_eq!(cc.pairs.len(), 3, "pairs: {:?}", cc.pairs);
    assert!(cc.pairs.iter().all(|p| p.support == 2));
}

#[test]
fn one_file_over_the_cap_is_dropped() {
    let dir = tempfile::tempdir().expect("tempdir");
    init(&dir);
    for i in 0..4 {
        write(&dir, &format!("f{i}.rs"), &format!("fn f{i}() {{}}\n"));
    }
    commit(&dir, "four files, cap three");

    let cfg = Config {
        metrics: MetricsCfg {
            cochange_max_commit_files: 3,
            ..MetricsCfg::default()
        },
        ..Config::default()
    };
    let cc = co_change(dir.path(), &cfg, 100).expect("co_change");
    assert_eq!(cc.commits_dropped_bulk, 1, "one over the cap IS bulk");
    assert_eq!(cc.files_seen, 0);
}

// ---- 11. The rename-chase backstop ----

/// A rename map is built from git output, so a cycle should be impossible — but
/// `canonicalize` chases it in a loop, and an unbounded chase over a cyclic map
/// hangs the whole run rather than reporting anything. The backstop is the
/// difference between a wrong answer and no answer at all, so it is tested even
/// though real input never reaches it.
#[test]
fn canonicalize_terminates_on_a_cyclic_rename_map() {
    let mut map = HashMap::new();
    map.insert("a".to_string(), "b".to_string());
    map.insert("b".to_string(), "a".to_string());
    // Either endpoint is an acceptable answer; hanging is not.
    let out = canonicalize(&map, "a".to_string());
    assert!(out == "a" || out == "b", "unexpected resolution: {out}");
}

#[test]
fn canonicalize_stops_at_a_self_referential_entry() {
    // A round-trip rename (A->B then later B->A) leaves `map[A] == A`.
    let mut map = HashMap::new();
    map.insert("a".to_string(), "a".to_string());
    assert_eq!(canonicalize(&map, "a".to_string()), "a");
}

#[test]
fn canonicalize_follows_a_chain_longer_than_one_hop() {
    // The hop counter must ADVANCE toward its bound, not away from it: a chain
    // of several renames still resolves to the newest name.
    let mut map = HashMap::new();
    map.insert("a".to_string(), "b".to_string());
    map.insert("b".to_string(), "c".to_string());
    map.insert("c".to_string(), "d".to_string());
    assert_eq!(canonicalize(&map, "a".to_string()), "d");
}
