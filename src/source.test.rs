use super::*;
use std::process::Command;

/// Build a throwaway git repo with two commits: the first adds `a.rs` + `b.rs`,
/// the second changes ONLY `b.rs`. Returns (tempdir, first_sha, second_sha).
fn two_commit_repo() -> (tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let git = |args: &[&str]| {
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
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(root.join("b.rs"), "fn b() {}\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "one"]);
    let first = rev_parse(root);
    std::fs::write(root.join("b.rs"), "fn b() { let x = 1; }\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "two"]);
    let second = rev_parse(root);
    (dir, first, second)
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

fn blobs_of(src: &GitSource) -> Vec<(PathBuf, String)> {
    let mut v: Vec<_> = src
        .blobs
        .iter()
        .map(|(p, t)| (p.clone(), t.clone()))
        .collect();
    v.sort();
    v
}

/// The load-bearing correctness invariant: a memoized construction of a commit
/// is BYTE-IDENTICAL to a fresh one, no matter what the memo already holds. The
/// memo is a performance shortcut and must never change the content a scan sees.
#[test]
fn memoized_construction_is_byte_identical_to_a_fresh_one() {
    let (dir, first, second) = two_commit_repo();
    let root = dir.path();
    let cfg = Config::default();

    // Fresh, independent constructions (the oracle).
    let fresh_first = GitSource::new(root, GitRev::Ref(first.clone()), &cfg).expect("fresh first");
    let fresh_second =
        GitSource::new(root, GitRev::Ref(second.clone()), &cfg).expect("fresh second");

    // A walk sharing one memo across both commits.
    let mut memo = BlobMemo::default();
    let memo_first =
        GitSource::new_memoized(root, GitRev::Ref(first.clone()), &cfg, &mut memo).expect("m1");
    let memo_second =
        GitSource::new_memoized(root, GitRev::Ref(second.clone()), &cfg, &mut memo).expect("m2");

    assert_eq!(blobs_of(&fresh_first), blobs_of(&memo_first));
    assert_eq!(blobs_of(&fresh_second), blobs_of(&memo_second));
}

/// The whole point: the second commit of a walk must re-cat only the CHANGED
/// blob, reusing the unchanged one from the memo. With two files where one
/// changed, the second construction cats exactly one blob.
#[test]
fn second_commit_cats_only_the_changed_blob() {
    let (dir, first, second) = two_commit_repo();
    let root = dir.path();
    let cfg = Config::default();

    let mut memo = BlobMemo::default();
    let _ = GitSource::new_memoized(root, GitRev::Ref(first), &cfg, &mut memo).expect("first");
    let cats_after_first = memo.cat_count;
    // First commit cats both blobs (nothing memoized yet).
    assert_eq!(cats_after_first, 2, "first commit should cat both files");

    let _ = GitSource::new_memoized(root, GitRev::Ref(second), &cfg, &mut memo).expect("second");
    // Second commit changed only b.rs ⇒ exactly one new cat.
    assert_eq!(
        memo.cat_count - cats_after_first,
        1,
        "second commit should cat only the changed blob"
    );
}

/// The WP6a facts-memo (`metrics::history::FactsMemo`) keys extraction results
/// by blob OID, so it needs the OID `git` assigned each listed file — not just
/// its text. `oid_of` must report the SAME oid `git rev-parse` reports for the
/// same ref:path, or the facts memo would key extraction under the wrong blob.
#[test]
fn oid_of_matches_git_rev_parse_for_the_same_ref_and_path() {
    let (dir, first, _second) = two_commit_repo();
    let root = dir.path();
    let cfg = Config::default();

    let mut memo = BlobMemo::default();
    let src = GitSource::new_memoized(root, GitRev::Ref(first.clone()), &cfg, &mut memo)
        .expect("git source");

    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", &format!("{first}:a.rs")])
        .output()
        .expect("git rev-parse");
    assert!(out.status.success());
    let expected = String::from_utf8_lossy(&out.stdout).trim().to_string();

    assert_eq!(src.oid_of(&root.join("a.rs")), Some(expected.as_str()));
}

/// A path `files()` never listed (never queried, never touched) has no oid —
/// the accessor must not guess or panic.
#[test]
fn oid_of_is_none_for_an_unlisted_path() {
    let (dir, first, _second) = two_commit_repo();
    let root = dir.path();
    let cfg = Config::default();

    let mut memo = BlobMemo::default();
    let src =
        GitSource::new_memoized(root, GitRev::Ref(first), &cfg, &mut memo).expect("git source");

    assert_eq!(src.oid_of(&root.join("no-such-file.rs")), None);
}

/// `retain_only` bounds memo memory to a given OID set — a walk keeps just the
/// current commit's blobs so memory stays at ~one tree, not the whole history.
#[test]
fn retain_only_drops_oids_outside_the_kept_set() {
    let (dir, first, _second) = two_commit_repo();
    let root = dir.path();
    let cfg = Config::default();

    let mut memo = BlobMemo::default();
    let _ = GitSource::new_memoized(root, GitRev::Ref(first), &cfg, &mut memo).expect("first");
    assert_eq!(memo.len(), 2);
    memo.retain_only(&HashSet::new());
    assert_eq!(memo.len(), 0, "retaining the empty set clears the memo");
}
