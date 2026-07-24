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

use crate::metrics::facts::{FileFacts, ImportDetail};
use crate::metrics::resolve::{ResolveOutput, ResolvedEdge};
use std::path::Path;

pub fn resolve(facts: &[FileFacts], root: &Path) -> ResolveOutput {
    let Some(module) = module_path(root) else {
        return ResolveOutput::unresolved_stub(facts);
    };

    let mut out = ResolveOutput::default();
    for file in facts {
        let from = dir_of(&file.file);
        for import in &file.imports {
            let ImportDetail::Go { path } = &import.detail else {
                continue;
            };
            match resolve_one(path, &module) {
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

/// One import path against the module path (§8.2 step 1): under the module
/// path maps to the corresponding subdirectory; otherwise external (stdlib,
/// another module's path, an unvendored third-party dependency). `strip_prefix`
/// followed by a `/`-strip is what keeps this a PATH-SEGMENT prefix test, not
/// a string prefix test — `example.com/app2` must not match module
/// `example.com/app`.
fn resolve_one(path: &str, module: &str) -> Option<String> {
    if path == module {
        return Some(String::new());
    }
    path.strip_prefix(module)
        .and_then(|rest| rest.strip_prefix('/'))
        .map(str::to_string)
}

/// Parse `go.mod` as TEXT for its `module <path>` directive: the module
/// keyword, then the path token, whitespace-delimited (a tab or a run of
/// spaces both occur in the wild), with an optional trailing `//` comment
/// stripped first. No other line in a go.mod can start with the bare word
/// `module`, so the first hit is authoritative.
fn module_path(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("go.mod")).ok()?;
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or(line);
        let mut words = line.split_whitespace();
        if words.next() == Some("module") {
            return words.next().map(str::to_string);
        }
    }
    None
}

/// The root-relative directory containing `file` — Go's per-file package
/// dir — as a `/`-separated string (`""` for a file directly at the scan
/// root, which is itself a valid, distinct node id: `Path::parent` already
/// yields `Some("")` there, so no separate empty-vs-missing branch is needed).
fn dir_of(file: &Path) -> String {
    file.parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "go_resolve.test.rs"]
mod go_resolve_tests;
