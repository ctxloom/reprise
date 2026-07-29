//! End-to-end `reprise metrics`: the exit contract, both formats, and the
//! report-only doctrine.
//!
//! Metrics is report-only. It exits 0 or 2 — NEVER 1 — because 1 means "CI
//! should fail", and a coupling number is not a gate. It must also leave
//! nothing behind in the repo it measured: `--at <ref>` reads the object store,
//! never a checkout or a worktree (a `Drop`-based cleanup does not run when an
//! OOM-killed scan is SIGKILLed).

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// A small Go module plus a Rust crate: two partitions, so the output has to
/// keep them apart.
fn fixture() -> TempDir {
    let td = TempDir::new().unwrap();
    let r = td.path();
    write(r, "go.mod", "module example.com/m\n\ngo 1.22\n");
    write(
        r,
        "cmd/serve/main.go",
        "package main\n\nimport \"example.com/m/internal/util\"\n\nfunc main() {\n\tutil.Help()\n}\n",
    );
    write(
        r,
        "internal/util/util.go",
        "package util\n\nfunc Help() string {\n\treturn \"help\"\n}\n",
    );
    write(
        r,
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(r, "src/lib.rs", "mod helper;\n\npub use helper::Helper;\n");
    write(
        r,
        "src/helper.rs",
        "pub struct Helper {\n    a: u32,\n}\n\nimpl Helper {\n    pub fn get(&self) -> u32 {\n        self.a\n    }\n\n    pub fn set(&mut self, v: u32) {\n        self.a = v;\n    }\n}\n",
    );
    td
}

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn run(root: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_reprise"))
        .arg("metrics")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn metrics_exits_zero_and_reports_both_partitions() {
    let td = fixture();
    let (code, stdout) = run(td.path(), &[]);
    assert_eq!(code, 0, "metrics is report-only:\n{stdout}");
    assert!(stdout.contains("cohesion"), "{stdout}");
    assert!(stdout.contains("coupling"), "{stdout}");
    assert!(stdout.contains("go"), "{stdout}");
    assert!(stdout.contains("rust"), "{stdout}");
    // Granularity is stated per partition, never assumed by the reader.
    assert!(stdout.contains("package_dir"), "{stdout}");
}

#[test]
fn json_format_emits_a_versioned_parseable_report() {
    let td = fixture();
    let (code, stdout) = run(td.path(), &["--format", "json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    let langs: Vec<&str> = v["graph"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["lang"].as_str().unwrap())
        .collect();
    assert!(
        langs.contains(&"go") && langs.contains(&"rust"),
        "{langs:?}"
    );
}

#[test]
fn an_unknown_format_is_a_usage_error_not_a_gate_failure() {
    // Exit 2 is "usage or runtime error". Exit 1 would tell CI the repo failed a
    // check that does not exist.
    let td = fixture();
    let (code, _) = run(td.path(), &["--format", "sarif"]);
    assert_eq!(code, 2);
}

#[test]
fn a_missing_git_ref_is_a_runtime_error_not_a_gate_failure() {
    let td = fixture();
    git(td.path(), &["init", "-q"]);
    let (code, _) = run(td.path(), &["--at", "no-such-ref"]);
    assert_eq!(code, 2);
}

#[test]
fn measuring_a_committed_tree_leaves_nothing_in_the_repo() {
    // The doctrine: reading a ref must not create a worktree, a checkout, or any
    // other admin state — cleanup that depends on `Drop` never runs under
    // SIGKILL, which an OOM-killed scan is.
    let td = fixture();
    let root = td.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "fixture"]);

    let (code, stdout) = run(root, &["--at", "HEAD"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("coupling"), "{stdout}");

    assert!(
        !root.join(".git/worktrees").exists(),
        "metrics must not create a git worktree"
    );
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        status.stdout.is_empty(),
        "metrics dirtied the scanned repo: {}",
        String::from_utf8_lossy(&status.stdout)
    );
}

/// `--history N` is off by default: the WP1-era output above never mentions a
/// series. When asked, it walks first-parent commits from HEAD and reports one
/// snapshot per commit, WITHOUT leaving a worktree, checkout, or dirty status —
/// the same report-only doctrine as `--at`.
#[test]
fn history_flag_walks_commits_and_leaves_the_repo_clean() {
    let td = fixture();
    let root = td.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "one"]);
    fs::write(
        root.join("src/lib.rs"),
        "mod helper;\n\npub use helper::Helper;\n// touch\n",
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "two"]);

    let (code, stdout) = run(root, &["--history", "2"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("history"), "{stdout}");
    assert!(
        stdout.contains("2 commits walked"),
        "expected two commits in the series:\n{stdout}"
    );

    assert!(
        !root.join(".git/worktrees").exists(),
        "--history must not create a git worktree"
    );
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        status.stdout.is_empty(),
        "--history dirtied the scanned repo: {}",
        String::from_utf8_lossy(&status.stdout)
    );
}

#[test]
fn history_json_includes_the_per_commit_series() {
    let td = fixture();
    let root = td.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@example.com"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "one"]);

    let (code, stdout) = run(root, &["--history", "1", "--format", "json"]);
    assert_eq!(code, 0, "{stdout}");
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["history"]["commits_walked"], 1);
    assert_eq!(v["history"]["snapshots"].as_array().unwrap().len(), 1);
}

#[test]
fn without_the_history_flag_the_report_carries_no_series() {
    let td = fixture();
    let (code, stdout) = run(td.path(), &["--format", "json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(v["history"].is_null(), "{v}");
}

#[test]
fn a_multi_segment_relative_root_resolves_identically_to_an_absolute_one() {
    // The scan root reaches the Rust resolver, which discovers crate roots by
    // walking each file's ancestors for a `Cargo.toml`. Given a multi-segment
    // RELATIVE root that discovery degraded badly and silently: measured on a
    // real corpus, `benches/corpus/serde` reported 31 edges where the absolute
    // path reported 293. Nothing errored — the coupling numbers were simply
    // wrong, which is the worst way for this to fail. The two spellings of one
    // directory must produce one answer.
    let td = fixture();
    let root = td.path();
    let parent = root.parent().expect("tempdir has a parent");
    let leaf = root.file_name().expect("tempdir has a name");

    let abs = Command::new(env!("CARGO_BIN_EXE_reprise"))
        .arg("metrics")
        .arg(root)
        .args(["--format", "json"])
        .output()
        .unwrap();
    // The same directory, named as a nested relative path from its parent.
    let rel = Command::new(env!("CARGO_BIN_EXE_reprise"))
        .arg("metrics")
        .arg(Path::new(".").join(leaf))
        .args(["--format", "json"])
        .current_dir(parent)
        .output()
        .unwrap();
    assert!(abs.status.success() && rel.status.success());

    let parse = |bytes: &[u8]| -> Vec<(String, u32, u32, u32)> {
        let v: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        v["graph"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["lang"].as_str().unwrap().to_string(),
                    s["edge_count"].as_u64().unwrap() as u32,
                    s["unresolved_external"].as_u64().unwrap() as u32,
                    s["unresolved_unknown"].as_u64().unwrap() as u32,
                )
            })
            .collect()
    };
    assert_eq!(
        parse(&abs.stdout),
        parse(&rel.stdout),
        "absolute and relative spellings of one root must resolve identically"
    );
}
