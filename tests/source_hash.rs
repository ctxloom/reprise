//! The extraction source hash (D91): `build.rs` computes it with `build/source_hash.rs`,
//! compiled here too, so these tests exercise the exact code that keys the cache.

#[path = "../build/source_hash.rs"]
mod source_hash;

use std::fs;
use std::path::Path;

const LOCK: &str = r#"
[[package]]
name = "serde"
version = "1.0.228"

[[package]]
name = "tree-sitter"
version = "0.26.10"

[[package]]
name = "tree-sitter-go"
version = "0.25.0"
"#;

/// A crate root with `src/` holding `files` and a `Cargo.lock` of `lock`.
fn crate_root(files: &[(&str, &str)], lock: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (rel, body) in files {
        let p = dir.path().join("src").join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    fs::write(dir.path().join("Cargo.lock"), lock).unwrap();
    dir
}

fn hash(root: &Path) -> u128 {
    source_hash::extraction_hash(root).unwrap().0
}

const TREE: &[(&str, &str)] = &[
    ("lib.rs", "mod a;\n"),
    ("a.rs", "pub fn a() {}\n"),
    ("frontend/go.rs", "pub fn lower() {}\n"),
];

#[test]
fn the_same_sources_give_the_same_hash_wherever_they_live() {
    // Two checkouts at different absolute paths: nothing absolute enters the digest.
    let one = crate_root(TREE, LOCK);
    let two = crate_root(TREE, LOCK);
    assert_ne!(one.path(), two.path());
    assert_eq!(hash(one.path()), hash(two.path()));
    assert_eq!(hash(one.path()), hash(one.path()));
}

#[test]
fn changing_adding_or_renaming_a_src_file_changes_the_hash() {
    let base = hash(crate_root(TREE, LOCK).path());
    let edited = [TREE[0], ("a.rs", "pub fn a() { }\n"), TREE[2]];
    assert_ne!(hash(crate_root(&edited, LOCK).path()), base, "edit");
    let added = [TREE[0], TREE[1], TREE[2], ("frontend/snapshots/x.snap", "")];
    assert_ne!(
        hash(crate_root(&added, LOCK).path()),
        base,
        "added non-.rs file"
    );
    let renamed = [TREE[0], ("b.rs", TREE[1].1), TREE[2]];
    assert_ne!(hash(crate_root(&renamed, LOCK).path()), base, "rename");
    // A byte moved across the path/content boundary is a different input.
    let a = source_hash::digest([("ab", b"c".as_slice())], &[]);
    let b = source_hash::digest([("a", b"bc".as_slice())], &[]);
    assert_ne!(a, b);
}

#[test]
fn a_tree_sitter_bump_changes_the_hash_and_other_dependencies_do_not() {
    let base = hash(crate_root(TREE, LOCK).path());
    let grammar = LOCK.replace("0.25.0", "0.25.1");
    assert_ne!(hash(crate_root(TREE, &grammar).path()), base, "grammar");
    let runtime = LOCK.replace("0.26.10", "0.26.11");
    assert_ne!(hash(crate_root(TREE, &runtime).path()), base, "runtime");
    let other = LOCK.replace("1.0.228", "1.0.229");
    assert_eq!(hash(crate_root(TREE, &other).path()), base, "serde");
}

#[test]
fn the_real_lockfile_yields_the_runtime_and_every_grammar() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lock = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    let got = source_hash::grammar_versions(&lock);
    let toml = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    // Every tree-sitter crate Cargo.toml depends on, at whatever version the lock resolved.
    let mut checked = 0;
    for line in toml.lines() {
        if let Some((name, _)) = line.split_once(" = ")
            && (name == "tree-sitter" || name.starts_with("tree-sitter-"))
        {
            assert!(
                got.iter().any(|g| g.starts_with(&format!("{name}/"))),
                "{name} missing from {got:?}"
            );
            checked += 1;
        }
    }
    assert!(
        checked >= 7,
        "found only {checked} tree-sitter dependencies in Cargo.toml"
    );
}

#[test]
fn the_binary_carries_the_hash_of_the_tree_it_was_built_from() {
    // Fails if build.rs's rerun-if-changed missed an input: a stale constant.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert_eq!(
        reprise::cache::EXTRACTION_HASH,
        format!("{:032x}", hash(root))
    );
}
