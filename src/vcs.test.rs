//! CHARACTERIZATION test protecting a pure-move refactor (WP2 of the metrics
//! plan): `git_cmd` moved from `check.rs` into this module unchanged, so
//! red-first TDD is waived here — the one place in this codebase it is. What
//! must survive the move is the invariant stated on `git_cmd` itself: every
//! git child spawned through here has `GIT_INDEX_FILE`, `GIT_DIR`, and
//! `GIT_WORK_TREE` explicitly stripped from its environment, because an
//! inherited value redirects the child at the CALLER's repo state (e.g. a
//! pre-commit hook's index) and corrupts it.

use super::*;

/// `Command::env_remove` records the var in the command's env map with a
/// `None` value (as opposed to just never mentioning it) — that explicit
/// removal is what `get_envs()` lets us assert on directly, without spawning
/// a real git process or depending on the ambient environment.
#[test]
fn git_cmd_strips_all_three_hook_injected_env_vars() {
    let cmd = git_cmd(Path::new("/some/repo"));

    let removed: std::collections::HashSet<&std::ffi::OsStr> = cmd
        .get_envs()
        .filter(|(_, value)| value.is_none())
        .map(|(key, _)| key)
        .collect();

    for var in ["GIT_INDEX_FILE", "GIT_DIR", "GIT_WORK_TREE"] {
        assert!(
            removed.contains(std::ffi::OsStr::new(var)),
            "{var} must be explicitly removed from the child env, not just absent"
        );
    }
}
