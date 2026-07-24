use super::*;
use std::path::PathBuf;

fn roots(paths: &[&str]) -> Vec<PathBuf> {
    paths.iter().map(PathBuf::from).collect()
}

// A discovered crate root's submodules live in its OWN containing
// directory (`src/lib.rs` -> `src/a.rs`), never a `lib/`-stem subdirectory
// — the one rule every other case in this file exists to contrast with.
#[test]
fn crate_root_submodules_share_its_own_directory() {
    let owned = roots(&["src/lib.rs"]);
    let set: HashSet<&PathBuf> = owned.iter().collect();
    let dir = submodule_dir(Path::new("src/lib.rs"), &set);
    assert_eq!(dir, PathBuf::from("src"));
}

// A `mod.rs` is already "the file for this directory" — its submodules
// stay in the SAME directory, not a `mod/` subdirectory.
#[test]
fn mod_rs_submodules_share_its_own_directory() {
    let set: HashSet<&PathBuf> = HashSet::new();
    let dir = submodule_dir(Path::new("src/a/mod.rs"), &set);
    assert_eq!(dir, PathBuf::from("src/a"));
}

// An ordinary (non-root, non-`mod.rs`) file's submodules live in a
// stem-named subdirectory sibling to itself.
#[test]
fn ordinary_file_submodules_live_in_a_stem_named_subdirectory() {
    let set: HashSet<&PathBuf> = HashSet::new();
    let dir = submodule_dir(Path::new("src/a.rs"), &set);
    assert_eq!(dir, PathBuf::from("src/a"));
}

// A file at the scan root with no directory component at all — the
// degenerate case `.parent()` returning an empty (not None) path exercises.
#[test]
fn root_level_file_submodule_dir_has_no_parent_component() {
    let set: HashSet<&PathBuf> = HashSet::new();
    let dir = submodule_dir(Path::new("lib.rs"), &set);
    assert_eq!(dir, PathBuf::from("lib"));
}
