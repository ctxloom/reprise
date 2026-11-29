//! Cache eviction (D77). `.reprise/cache/` holds one generation directory per set of
//! version legs (`EXTRACTION_VERSION`, fingerprint scheme, tool version, grammar versions,
//! IR scheme); a scan deletes every other generation and the pre-generation flat layout,
//! so a version bump never strands the old cache. `.reprise/base-state/` keeps at most
//! `[cache] base_state_entries` snapshots, least-recently-used evicted.

use reprise::config::Config;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const SRC: &str = r#"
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

fn bins_under(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|it| {
            it.filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "bin")
            })
            .count()
        })
        .unwrap_or(0)
}

#[test]
fn scan_evicts_other_generations_and_the_flat_layout() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("a.rs"), SRC).unwrap();
    let cache = root.join(".reprise/cache");
    let stale_gen = cache.join("g0123456789abcdef");
    fs::create_dir_all(&stale_gen).unwrap();
    fs::write(stale_gen.join(format!("{:032x}.bin", 7u128)), [0u8; 100]).unwrap();
    fs::write(stale_gen.join(format!("{:032x}.bin", 8u128)), [0u8; 50]).unwrap();
    // The flat pre-generation layout: `<32 hex>.bin` / `.tmp` directly under the cache dir.
    fs::write(cache.join(format!("{:032x}.bin", 9u128)), [0u8; 30]).unwrap();
    fs::write(cache.join(format!("{:032x}.tmp", 9u128)), [0u8; 20]).unwrap();
    // Anything reprise did not name is left alone.
    fs::write(cache.join("notes.txt"), "keep").unwrap();

    let report = reprise::scan(root, &Config::default()).unwrap();

    assert!(!stale_gen.exists(), "stale generation survived");
    assert!(!cache.join(format!("{:032x}.bin", 9u128)).exists());
    assert!(!cache.join(format!("{:032x}.tmp", 9u128)).exists());
    assert!(
        cache.join("notes.txt").exists(),
        "an unknown file was deleted"
    );
    assert_eq!(report.stats.cache_evicted_entries, 4);
    assert_eq!(report.stats.cache_evicted_bytes, 200);
    let live = reprise::cache::generation_dir(root);
    assert_eq!(
        bins_under(&live),
        1,
        "the live generation holds this scan's entry"
    );
}

#[test]
fn the_live_generation_survives_and_hits() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("a.rs"), SRC).unwrap();
    let cold = reprise::scan(root, &Config::default()).unwrap();
    assert_eq!(cold.stats.cache_misses, 1);
    let warm = reprise::scan(root, &Config::default()).unwrap();
    assert_eq!(
        warm.stats.cache_hits, 1,
        "eviction must not touch the live generation"
    );
    assert_eq!(warm.stats.cache_evicted_entries, 0);
}

#[test]
fn a_disabled_cache_evicts_nothing() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("a.rs"), SRC).unwrap();
    let stale_gen = root.join(".reprise/cache/g0123456789abcdef");
    fs::create_dir_all(&stale_gen).unwrap();
    let mut cfg = Config::default();
    cfg.cache.mode = reprise::config::CacheMode::Off;
    let report = reprise::scan(root, &cfg).unwrap();
    assert!(stale_gen.exists());
    assert_eq!(report.stats.cache_evicted_entries, 0);
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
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

fn git_head(dir: &Path) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn snapshots(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.join(".reprise/base-state"))
        .map(|it| {
            it.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// A repo with four commits; returns their SHAs, oldest first.
fn repo_with_commits(root: &Path) -> Vec<String> {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    let mut shas = Vec::new();
    for n in 0..4 {
        fs::write(
            root.join(format!("f{n}.rs")),
            SRC.replace("0x5A", &format!("{}", 90 + n)),
        )
        .unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", &format!("c{n}")]);
        shas.push(git_head(root));
    }
    shas
}

#[test]
fn base_state_keeps_the_most_recently_used_snapshots() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let shas = repo_with_commits(root);
    let mut cfg = Config::default();
    cfg.cache.base_state_entries = 2;
    reprise::check::run(root, &cfg, &shas[0], None).unwrap();
    reprise::check::run(root, &cfg, &shas[1], None).unwrap();
    // A hit refreshes recency: shas[0] becomes the most recently used.
    let hit = reprise::check::run(root, &cfg, &shas[0], None).unwrap();
    assert_eq!(hit.base_state, "base-scan (cached)");
    reprise::check::run(root, &cfg, &shas[2], None).unwrap();
    let kept = snapshots(root);
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept.iter().any(|n| n.starts_with(&shas[0])), "{kept:?}");
    assert!(kept.iter().any(|n| n.starts_with(&shas[2])), "{kept:?}");
}

#[test]
fn base_state_entries_zero_keeps_no_snapshot() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let shas = repo_with_commits(root);
    let mut cfg = Config::default();
    cfg.cache.base_state_entries = 0;
    let a = reprise::check::run(root, &cfg, &shas[0], None).unwrap();
    let b = reprise::check::run(root, &cfg, &shas[0], None).unwrap();
    assert_eq!(a.base_state, "base-scan");
    assert_eq!(b.base_state, "base-scan");
    assert!(snapshots(root).is_empty());
}

#[test]
fn base_state_entries_parses_with_a_default() {
    assert_eq!(Config::default().cache.base_state_entries, 8);
    let cfg: Config = toml::from_str("[cache]\nbase_state_entries = 3\n").unwrap();
    assert_eq!(cfg.cache.base_state_entries, 3);
}
