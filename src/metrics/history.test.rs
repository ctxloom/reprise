use super::*;
use crate::config::Config;
use crate::source::{BlobMemo, GitRev, GitSource};
use std::path::Path;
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

fn rev_parse(root: &Path) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .expect("git rev-parse");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Three commits: the first adds two Rust files, the second changes ONLY one of
/// them, the third changes neither (a no-op commit touching an unrelated file)
/// so the walk has a commit where NOTHING under measurement changed at all.
/// Returns (tempdir, [sha1, sha2, sha3]).
fn three_commit_repo() -> (tempfile::TempDir, [String; 3]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-q"]);
    std::fs::write(root.join("a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(root.join("b.rs"), "fn b() {}\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "one"]);
    let first = rev_parse(root);

    std::fs::write(root.join("b.rs"), "fn b() { let x = 1; }\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "two"]);
    let second = rev_parse(root);

    std::fs::write(root.join("README.md"), "notes\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "three"]);
    let third = rev_parse(root);

    (dir, [first, second, third])
}

/// The WP6a oracle (D57): a shared `FactsMemo` across a per-commit walk must
/// extract each distinct blob's facts exactly once. Commit 1 has two new blobs
/// (2 misses); commit 2 changes exactly one of them (1 miss, 1 hit for the
/// unchanged file); commit 3 changes neither Rust file — a README addition is
/// not a Rust blob, so BOTH Rust files should be memo hits, zero new misses.
#[test]
fn facts_memo_extracts_each_distinct_blob_exactly_once_across_a_commit_walk() {
    let (dir, [first, second, third]) = three_commit_repo();
    let root = dir.path();
    let cfg = Config::default();

    let mut blob_memo = BlobMemo::default();
    let mut facts_memo = FactsMemo::default();

    let src1 = GitSource::new_memoized(root, GitRev::Ref(first), &cfg, &mut blob_memo)
        .expect("commit 1 source");
    analyze(&src1, &cfg, &mut facts_memo).expect("commit 1 analyze");
    assert_eq!(facts_memo.misses, 2, "commit 1: both files are new blobs");
    assert_eq!(facts_memo.hits, 0, "commit 1: nothing memoized yet");

    let src2 = GitSource::new_memoized(root, GitRev::Ref(second), &cfg, &mut blob_memo)
        .expect("commit 2 source");
    analyze(&src2, &cfg, &mut facts_memo).expect("commit 2 analyze");
    assert_eq!(
        facts_memo.misses, 3,
        "commit 2: exactly one new blob (b.rs)"
    );
    assert_eq!(facts_memo.hits, 1, "commit 2: a.rs is an unchanged blob");

    let src3 = GitSource::new_memoized(root, GitRev::Ref(third), &cfg, &mut blob_memo)
        .expect("commit 3 source");
    analyze(&src3, &cfg, &mut facts_memo).expect("commit 3 analyze");
    assert_eq!(
        facts_memo.misses, 3,
        "commit 3: README isn't Rust, no new Rust blob to extract"
    );
    assert_eq!(
        facts_memo.hits, 3,
        "commit 3: both a.rs and b.rs are unchanged blobs (cumulative hits)"
    );
}

/// `retain_only` bounds the facts memo's memory the same way `BlobMemo` does —
/// a walk keeps only the current commit's OIDs resident.
#[test]
fn retain_only_drops_facts_outside_the_kept_set() {
    let (dir, [first, _second, _third]) = three_commit_repo();
    let root = dir.path();
    let cfg = Config::default();

    let mut blob_memo = BlobMemo::default();
    let mut facts_memo = FactsMemo::default();
    assert!(facts_memo.is_empty(), "a fresh memo holds nothing");
    let src = GitSource::new_memoized(root, GitRev::Ref(first), &cfg, &mut blob_memo)
        .expect("commit source");
    analyze(&src, &cfg, &mut facts_memo).expect("analyze");
    assert_eq!(facts_memo.len(), 2);
    assert!(!facts_memo.is_empty(), "a populated memo is not empty");

    facts_memo.retain_only(&std::collections::HashSet::new());
    assert_eq!(
        facts_memo.len(),
        0,
        "retaining the empty set clears the memo"
    );
    assert!(facts_memo.is_empty(), "and reports itself empty again");
}

// ---------------------------------------------------------------------------
// WP6b — per-commit metric snapshots
// ---------------------------------------------------------------------------

/// A tiny Rust crate, two commits: the second ADDS an import from `a.rs` to
/// `b.rs` that the first commit does not have. Returns (tempdir, [sha1, sha2])
/// oldest-first, so `sha2` (HEAD) is the child of `sha1`.
fn rust_crate_gains_an_import() -> (tempfile::TempDir, [String; 2]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-q"]);
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "mod a;\nmod b;\n").unwrap();
    std::fs::write(root.join("src/a.rs"), "pub fn a() {}\n").unwrap();
    std::fs::write(root.join("src/b.rs"), "pub fn b() {}\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "one"]);
    let first = rev_parse(root);

    // ADD an import: a.rs now depends on b.rs, an edge commit 1 did not have.
    std::fs::write(
        root.join("src/a.rs"),
        "use crate::b;\n\npub fn a() {\n    b::b();\n}\n",
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "two"]);
    let second = rev_parse(root);

    (dir, [first, second])
}

fn rust_partition(snapshot: &CommitSnapshot) -> &PartitionPoint {
    snapshot
        .partitions
        .iter()
        .find(|p| p.lang == "rust")
        .expect("rust partition present in snapshot")
}

/// The WP6b oracle: the constructed history IS the oracle. Two commits walked
/// ⇒ exactly two snapshots, ordered NEWEST-FIRST (`git rev-list`'s own order),
/// so `snapshots[0]` is HEAD (the child, with the added import) and
/// `snapshots[1]` is its parent.
#[test]
fn history_walk_yields_one_snapshot_per_commit_newest_first() {
    let (dir, [first, second]) = rust_crate_gains_an_import();
    let root = dir.path();
    let cfg = Config::default();

    let section = walk(root, 2, &cfg).expect("history walk");
    assert_eq!(section.commits_walked, 2);
    assert_eq!(section.snapshots.len(), 2);
    assert_eq!(section.snapshots[0].commit, second, "newest first: HEAD");
    assert_eq!(section.snapshots[1].commit, first, "then its parent");
}

/// The commit that ADDED `a.rs -> b.rs` must show a strictly higher rust-graph
/// edge count than its parent, which lacked that import. This is the series'
/// entire point: a metric visibly moving commit to commit.
#[test]
fn a_commit_that_adds_an_import_has_more_edges_than_its_parent() {
    let (dir, [_first, _second]) = rust_crate_gains_an_import();
    let root = dir.path();
    let cfg = Config::default();

    let section = walk(root, 2, &cfg).expect("history walk");
    let child = rust_partition(&section.snapshots[0]);
    let parent = rust_partition(&section.snapshots[1]);
    assert!(
        child.edges > parent.edges,
        "child edges {} should exceed parent edges {}",
        child.edges,
        parent.edges
    );
}

/// `history_max_commits` clamps `N` DOWN — a metrics run on a decade-old repo
/// cannot silently become an afternoon's work just because someone asked for
/// more commits than the config allows.
#[test]
fn history_max_commits_clamps_the_requested_walk_length() {
    let (dir, [_first, _second]) = rust_crate_gains_an_import();
    let root = dir.path();
    let mut cfg = Config::default();
    cfg.metrics.history_max_commits = 1;

    let section = walk(root, 2, &cfg).expect("history walk");
    assert_eq!(
        section.commits_walked, 1,
        "history_max_commits=1 must cap the walk at 1 commit even though 2 were requested"
    );
}

/// Git stores content ONCE: two files with identical bytes share one blob OID.
/// A memo keyed on the OID alone therefore serves the SECOND file the FIRST
/// file's facts — and `FileFacts.file` is the path, so the second file inherits
/// the first one's identity. The graph then carries one node twice and misses
/// the other entirely, and C is worse still (its `FileModule` container is NAMED
/// after the path). Identical files are not exotic: empty `__init__.py`,
/// duplicated headers, re-exported stubs.
#[test]
fn two_files_with_identical_content_keep_their_own_identities() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-q"]);
    std::fs::create_dir_all(root.join("pkg")).unwrap();
    // Byte-identical: git assigns both ONE blob oid.
    let body = "def helper():\n    return 1\n";
    std::fs::write(root.join("pkg/alpha.py"), body).unwrap();
    std::fs::write(root.join("pkg/beta.py"), body).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "two identical files"]);

    let cfg = Config::default();
    let mut blobs = BlobMemo::default();
    let source = GitSource::new_memoized(root, GitRev::Ref(rev_parse(root)), &cfg, &mut blobs)
        .expect("git source");
    // Same blob, two paths — the precondition this test rests on.
    assert_eq!(
        source.oid_of(&root.join("pkg/alpha.py")),
        source.oid_of(&root.join("pkg/beta.py")),
        "identical content must share one blob oid"
    );

    let mut memo = FactsMemo::default();
    let report = analyze(&source, &cfg, &mut memo).expect("analyze");
    let python = report
        .graph
        .iter()
        .find(|s| s.lang == "python")
        .expect("python partition");
    let names: Vec<&str> = python.nodes.iter().map(|n| n.node.as_str()).collect();
    assert!(names.contains(&"pkg/alpha.py"), "nodes: {names:?}");
    assert!(names.contains(&"pkg/beta.py"), "nodes: {names:?}");
}

/// `--history N` reports the metric series AND the raw file-level co-change
/// matrix over the same window: the series says how the structure moved, the
/// matrix says which files moved together. Co-change is language-blind and
/// file-level (that is what git yields) and stays raw here — projecting it into
/// a language partition happens once, in WP7, never twice.
#[test]
fn a_history_walk_reports_the_co_change_matrix_over_the_same_window() {
    let (dir, [_first, _second]) = rust_crate_gains_an_import();
    let root = dir.path();

    let section = walk(root, 10, &Config::default()).expect("history walk");
    assert!(
        section.co_change.commits_walked > 0,
        "an empty walk count cannot be told apart from an empty repo"
    );
    // The window the matrix covers is the window the series covers.
    assert_eq!(section.co_change.commits_walked, section.commits_walked);
}
