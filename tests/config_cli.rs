//! End-to-end: a `reprise.toml` carrying a key reprise does not have fails `scan`, `check`
//! and `metrics` with exit 2 and a message naming the key and the file. A typo or a removed
//! key must never run with defaults the user did not choose. So does a file with no
//! `version`, or a version newer than the build reads (D93).

use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn unknown_config_key_exits_2_naming_key_and_file() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "fn a() -> u32 {\n    1\n}\n").unwrap();
    fs::write(
        dir.path().join("reprise.toml"),
        "version = 1\n[thresholds]\nmax_divergnce = 0.2\n",
    )
    .unwrap();
    let root = dir.path().to_str().unwrap();
    for sub in ["scan", "check", "metrics"] {
        let out = Command::new(env!("CARGO_BIN_EXE_reprise"))
            .args([sub, root])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(2),
            "{sub}: exit 2; stderr: {stderr}"
        );
        assert!(
            stderr.contains("max_divergnce"),
            "{sub}: names the key: {stderr}"
        );
        assert!(
            stderr.contains("reprise.toml"),
            "{sub}: names the file: {stderr}"
        );
        assert!(out.stdout.is_empty(), "{sub}: no report on stdout");
    }
}

/// `scan`, `check` and `metrics` on a tree whose `reprise.toml` is `config`: each exits 2 with
/// nothing on stdout, and its stderr is handed to `check`.
fn each_subcommand_exits_2(config: &str, check: impl Fn(&str, &str)) {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "fn a() -> u32 {\n    1\n}\n").unwrap();
    fs::write(dir.path().join("reprise.toml"), config).unwrap();
    let root = dir.path().to_str().unwrap();
    for sub in ["scan", "check", "metrics"] {
        let out = Command::new(env!("CARGO_BIN_EXE_reprise"))
            .args([sub, root])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(2),
            "{sub}: exit 2; stderr: {stderr}"
        );
        assert!(out.stdout.is_empty(), "{sub}: no report on stdout");
        check(sub, &stderr);
    }
}

#[test]
fn config_without_version_exits_2_naming_file_and_fix() {
    each_subcommand_exits_2("[thresholds]\nmax_holes = 7\n", |sub, stderr| {
        assert!(
            stderr.contains("reprise.toml"),
            "{sub}: names the file: {stderr}"
        );
        assert!(
            stderr.contains("version = 1"),
            "{sub}: says to add `version = 1`: {stderr}"
        );
    });
}

#[test]
fn config_newer_than_the_build_exits_2_naming_both_versions() {
    each_subcommand_exits_2("version = 2\n", |sub, stderr| {
        assert!(
            stderr.contains("reprise.toml"),
            "{sub}: names the file: {stderr}"
        );
        assert!(
            stderr.contains("version 2") && stderr.contains("version 1"),
            "{sub}: names both versions: {stderr}"
        );
    });
}

#[test]
fn config_at_version_1_runs() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "fn a() -> u32 {\n    1\n}\n").unwrap();
    fs::write(dir.path().join("reprise.toml"), "version = 1\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_reprise"))
        .args(["scan", dir.path().to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
