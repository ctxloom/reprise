//! Tier-2 resolver for C (§8.2 locked algorithm, wave 1). Buildless: there is
//! no `-I` list, so a computed `#include` is the declared error term, never
//! expanded (D44) and never guessed.
//!
//! C's canonical node is the FILE (§4.2) — `#include` names a header file
//! directly, not a package, so edges are file-to-file. The in-repo index of
//! every header/source path comes straight from the C partition's own
//! [`FileFacts`] slice: WP3 already extracts facts for every `.c` AND `.h`
//! in the language (§6.3), so no separate filesystem walk is needed here —
//! `root` is unused, kept only so this resolver's signature matches every
//! other language's.

use crate::metrics::facts::{CInclude, FileFacts, ImportDetail};
use crate::metrics::resolve::{ResolveOutput, ResolvedEdge};
use std::collections::HashSet;
use std::path::Path;

pub fn resolve(facts: &[FileFacts], root: &Path) -> ResolveOutput {
    // Endpoints are root-relative. Production sources (`FsSource`/`GitSource`)
    // hand out absolute `file` paths, but the graph interns nodes by string and
    // WP7 compares this layer against co-change/clone layers that are all
    // root-relative (§4.2) — so an absolute endpoint here would silently fail to
    // match the same file in another layer. Both the index and every emitted
    // endpoint are stripped to root-relative; `to` follows because it is drawn
    // from the index.
    let index: HashSet<String> = facts.iter().map(|f| rel_str(&f.file, root)).collect();
    let mut out = ResolveOutput::default();

    for file in facts {
        let from = rel_str(&file.file, root);
        let including_dir = dir_of_rel(&file.file, root);
        for import in &file.imports {
            let ImportDetail::C { form } = &import.detail else {
                continue;
            };
            resolve_one(form, &including_dir, &index, &from, &mut out);
        }
    }
    out
}

/// One `#include`, §8.2 steps 1-3.
fn resolve_one(
    form: &CInclude,
    including_dir: &str,
    index: &HashSet<String>,
    from: &str,
    out: &mut ResolveOutput,
) {
    match form {
        // Step 1: quoted — relative to the including file's directory first
        // (the preprocessor's own `#include "..."` rule), THEN a suffix
        // search. Never guess among multiple suffix candidates.
        CInclude::Quoted(inc) => {
            let relative = normalize_join(including_dir, inc);
            if index.contains(&relative) {
                push_edge(out, from, relative);
                return;
            }
            apply_suffix_match(inc, index, from, out);
        }
        // Step 2: angle/system — external unless a unique in-repo suffix
        // match exists (the `-I`-as-angle-bracket idiom).
        CInclude::System(inc) => apply_suffix_match(inc, index, from, out),
        // Step 3: computed (macro-built) path — the declared error term.
        // Buildless means no `-I` list to evaluate it against (D44).
        CInclude::Computed => out.unresolved_unknown += 1,
    }
}

fn apply_suffix_match(include: &str, index: &HashSet<String>, from: &str, out: &mut ResolveOutput) {
    match unique_suffix_match(include, index) {
        Match::Unique(to) => push_edge(out, from, to),
        Match::Multiple => out.unresolved_unknown += 1,
        Match::None => out.unresolved_external += 1,
    }
}

fn push_edge(out: &mut ResolveOutput, from: &str, to: String) {
    out.edges.push(ResolvedEdge {
        from: from.to_string(),
        to,
    });
}

enum Match {
    Unique(String),
    Multiple,
    None,
}

/// `#include "foo/bar.h"` matches any in-repo path ending in `/foo/bar.h`
/// (or equal to `foo/bar.h` outright) — §8.2's path-suffix rule. A unique
/// hit resolves; more than one is `unresolved_unknown` (never guessed among
/// candidates — precision over recall).
fn unique_suffix_match(include: &str, index: &HashSet<String>) -> Match {
    let mut hits = index.iter().filter(|p| is_path_suffix(p, include));
    match (hits.next(), hits.next()) {
        (None, _) => Match::None,
        (Some(p), None) => Match::Unique(p.clone()),
        (Some(_), Some(_)) => Match::Multiple,
    }
}

fn is_path_suffix(path: &str, include: &str) -> bool {
    path == include || path.ends_with(&format!("/{include}"))
}

/// Joins `include` onto `dir` component-wise, consuming `.`/`..` segments —
/// pure path arithmetic against the in-memory index, never a filesystem
/// canonicalize (the index may be built from fixtures with no files on
/// disk). Walking past the root just pops nothing further; the resulting
/// candidate then correctly fails to match anything in the index.
fn normalize_join(dir: &str, include: &str) -> String {
    let mut parts: Vec<&str> = if dir.is_empty() {
        Vec::new()
    } else {
        dir.split('/').collect()
    };
    for seg in include.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// `file` as a root-relative `/`-separated string. Absolute in production
/// (`root.join(rel)`); already-relative fixture paths no-op through
/// `strip_prefix`. This is the canonical node form every layer shares (§4.2).
fn rel_str(file: &Path, root: &Path) -> String {
    path_str(file.strip_prefix(root).unwrap_or(file))
}

/// The root-relative directory of `file` — the base for resolving a quoted
/// `#include "..."` relative to the including file.
fn dir_of_rel(file: &Path, root: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    rel.parent().map(path_str).unwrap_or_default()
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
#[path = "c_resolve.test.rs"]
mod c_resolve_tests;
