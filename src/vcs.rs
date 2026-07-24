//! The one sanctioned way to spawn a git child process. Every caller that
//! needs to shell out to `git` goes through here — never `Command::new("git")`
//! directly — because the env-scrubbing below is a correctness requirement,
//! not a nicety.

use std::path::Path;
use std::process::Command;

/// Every git child must ignore hook-injected env: an inherited
/// GIT_INDEX_FILE/GIT_DIR/GIT_WORK_TREE redirects this process's git
/// children at the CALLER's repo state (a pre-commit hook's index),
/// corrupting it. Always spawn git through here.
pub(crate) fn git_cmd(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo);
    cmd.env_remove("GIT_INDEX_FILE");
    cmd.env_remove("GIT_DIR");
    cmd.env_remove("GIT_WORK_TREE");
    cmd
}

/// Stdout of a git subcommand in `root` on a clean exit, else `None`. Never
/// panics: a missing git binary is just `None`. Spawns through
/// [`git_cmd`], which scrubs the hook-injected git env — an
/// inherited `GIT_INDEX_FILE` points a child at the CALLER's index (a
/// pre-commit hook's), not at `root`.
pub(crate) fn git_stdout(root: &Path, args: &[&str]) -> Option<String> {
    let out = git_cmd(root).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
#[path = "vcs.test.rs"]
mod vcs_tests;
