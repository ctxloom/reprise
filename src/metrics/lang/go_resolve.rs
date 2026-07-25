//! Tier-2 resolver for Go (§8.2 locked algorithm). Buildless: `go.mod` is
//! read as TEXT — this module never invokes `go list`/`go build` (D-M1/D44).
//!
//! Go's canonical node is the PACKAGE DIRECTORY, not the file (§4.2): Go
//! imports name packages, so both edge endpoints are root-relative
//! directories — `from` is the directory containing the importing file (its
//! own package), `to` is the resolved import's directory. Nodes therefore
//! arrive from this resolver already at Go's native granularity; no later
//! file-to-package aggregation step is needed for the edge set itself (only
//! per-node type counts get summed per package, in `mod.rs`).
//!
//! Standard Go layout (`_test.go` files, a `vendor/` tree) needs no special
//! casing here: a `_test.go` file is an ordinary file with ordinary imports,
//! and an import that names a path outside the module — including one a
//! `vendor/` tree happens to carry a physical copy of — is external by the
//! same rule as any other out-of-module import (§8.2's own wording: "everything
//! not under the module path is external"). Vendored code is third-party code;
//! folding it into intra-repo coupling would be exactly the kind of guess this
//! resolver is designed never to make.
//!
//! # Multi-module repos
//!
//! A real repo can declare MORE THAN ONE Go module (etcd: 13 — a root
//! `go.mod` plus `api/`, `client/v3/`, `server/v3/`, etc., each its own
//! module). The single-module algorithm above only ever read `root/go.mod`,
//! so any import naming a sibling module failed that one prefix test and fell
//! through to `unresolved_external` — filing thousands of genuine in-repo
//! dependencies as "outside the scanned root" (they are not). `discover_modules`
//! walks the whole tree (as TEXT, never `go list -m`) to find every `go.mod`,
//! and `resolve_multi` matches an import against the LONGEST in-repo module
//! prefix so a nested module (`.../client/pkg/v3`) claims its own imports
//! before a shorter ancestor module does.
//!
//! Multi-module resolution also checks that the resolved target directory is
//! one the scan actually saw a file in (`known_dirs`, built from `facts`
//! itself — never a filesystem re-walk): a module-prefix match onto a
//! directory nothing was scanned in is the resolver's OWN error term
//! (`unresolved_unknown`), not `external` — `external` means no in-repo
//! module names it at all. **This check applies ONLY when more than one
//! module is discovered.** A single-module repo takes the untouched original
//! path with no such check, so its output is bit-for-bit unchanged (D58's
//! gin/cobra precision/recall numbers are calibrated against exactly that
//! behavior, including its willingness to emit an edge to a directory with no
//! scanned file — e.g. a bare `import "<module>"` naming the module's own
//! root package). Introducing the check universally would silently change
//! that calibrated baseline; gating it on `modules.len() > 1` is what keeps
//! the two regimes provably separate.

use crate::metrics::facts::{FileFacts, ImportDetail};
use crate::metrics::resolve::{ResolveOutput, ResolvedEdge, node_dir};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub fn resolve(facts: &[FileFacts], root: &Path) -> ResolveOutput {
    let mut modules = discover_modules(root);
    if modules.is_empty() {
        return ResolveOutput::unresolved_stub(facts);
    }
    // Longest module path first: a nested module's own prefix must claim an
    // import before a shorter ancestor module's prefix gets the chance to
    // (§ module doc above). Irrelevant when there's exactly one module.
    modules.sort_by_key(|m| std::cmp::Reverse(m.path.len()));
    let multi_module = modules.len() > 1;

    // Built from `facts`, never a second filesystem walk — a package "exists"
    // here iff the scan actually produced a file in it, the same discipline
    // `c_resolve`'s file index and `python_resolve`'s `Index::dirs` follow.
    let known_dirs: HashSet<String> = facts.iter().map(|f| node_dir(&f.file, root)).collect();

    let mut out = ResolveOutput::default();
    for file in facts {
        let from = node_dir(&file.file, root);
        // A `testdata` directory is NOT a Go package — the toolchain excludes it
        // from `go list ./...` entirely (it holds fixtures, not compiled code).
        // A file inside one contributes no coupling edges, and an import that
        // lands in one is not an inter-package dependency. Skipping both keeps
        // this resolver's edge set to real packages, matching the oracle's own
        // definition of "package" rather than manufacturing test-fixture edges.
        if is_testdata(&from) {
            continue;
        }
        for import in &file.imports {
            let ImportDetail::Go { path } = &import.detail else {
                continue;
            };
            match resolve_one(path, &modules) {
                // A package coupling to itself is not coupling (D54: self-edges
                // are excluded, and the graph engine drops them anyway). Go's
                // external-test-package idiom (`package doc_test` in `doc/`
                // importing `doc`) produces exactly this shape; skip it.
                Some(to) if to == from || is_testdata(&to) => {}
                // Matches an in-repo module, but the scan never saw a file in
                // that directory — the resolver's own error term, only
                // distinguishable from a real edge once there's more than one
                // module to have gotten this wrong about (see module doc).
                Some(to) if multi_module && !known_dirs.contains(&to) => {
                    out.unresolved_unknown += 1;
                }
                Some(to) => out.edges.push(ResolvedEdge {
                    from: from.clone(),
                    to,
                }),
                None => out.unresolved_external += 1,
            }
        }
    }
    out
}

/// One in-repo module: its declared `module` path (from `go.mod`, read as
/// TEXT) and the root-relative directory containing that `go.mod`.
struct GoModule {
    path: String,
    dir: String,
}

/// Whether a `/`-separated package dir has a `testdata` path segment. Go treats
/// any such directory (and everything under it) as non-package fixture data.
fn is_testdata(dir: &str) -> bool {
    dir.split('/').any(|seg| seg == "testdata")
}

/// One import path against every discovered in-repo module (§8.2 step 1,
/// generalized to N modules): under a module's path maps to the corresponding
/// subdirectory of THAT module's own dir; otherwise external (stdlib, another
/// unrelated module's path, an unvendored third-party dependency). `modules`
/// must already be sorted longest-path-first so a nested module's prefix is
/// tried before a shorter ancestor's. `strip_prefix` followed by a `/`-strip is
/// what keeps this a PATH-SEGMENT prefix test, not a string prefix test —
/// `example.com/app2` must not match module `example.com/app`.
fn resolve_one(path: &str, modules: &[GoModule]) -> Option<String> {
    for module in modules {
        let rest = if path == module.path {
            ""
        } else if let Some(r) = path
            .strip_prefix(&module.path)
            .and_then(|r| r.strip_prefix('/'))
        {
            r
        } else {
            continue;
        };
        return Some(join_dir(&module.dir, rest));
    }
    None
}

/// A module's own root-relative dir, joined with an import's remainder after
/// the module prefix. Empty remainder = the module's own root package; empty
/// dir = a module living at the scan root (the common single-module case) —
/// both fold to a plain `to_string`/no-op join rather than manufacturing a
/// leading or doubled `/`.
fn join_dir(module_dir: &str, rest: &str) -> String {
    match (module_dir.is_empty(), rest.is_empty()) {
        (true, true) => String::new(),
        (true, false) => rest.to_string(),
        (false, true) => module_dir.to_string(),
        (false, false) => format!("{module_dir}/{rest}"),
    }
}

/// Find every in-repo module: every `go.mod` under `root`, read as TEXT
/// (D-M1/D44 — never `go list -m`), excluding any path with a `vendor/`
/// component. A vendored copy of a module is a physical third-party copy, not
/// this repo's own module — descending into `vendor/` at all would let such a
/// copy shadow (or duplicate, ambiguously) the real module of the same name,
/// so those subtrees are never entered.
fn discover_modules(root: &Path) -> Vec<GoModule> {
    let mut modules = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if entry.file_name() == "vendor" {
                    continue;
                }
                stack.push(entry.path());
            } else if file_type.is_file()
                && entry.file_name() == "go.mod"
                && let Some(path) = parse_module_path(&entry.path())
            {
                let dir_path = dir.strip_prefix(root).unwrap_or(&dir);
                modules.push(GoModule {
                    path,
                    dir: dir_path.to_string_lossy().replace('\\', "/"),
                });
            }
        }
    }
    modules
}

/// Parse a `go.mod` as TEXT for its `module <path>` directive: the module
/// keyword, then the path token, whitespace-delimited (a tab or a run of
/// spaces both occur in the wild), with an optional trailing `//` comment
/// stripped first. No other line in a go.mod can start with the bare word
/// `module`, so the first hit is authoritative.
fn parse_module_path(go_mod: &Path) -> Option<String> {
    let text = std::fs::read_to_string(go_mod).ok()?;
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or(line);
        let mut words = line.split_whitespace();
        if words.next() == Some("module") {
            return words.next().map(str::to_string);
        }
    }
    None
}

#[cfg(test)]
#[path = "go_resolve.test.rs"]
mod go_resolve_tests;
