//! Tier-2 resolver for python — WP4 Stage A. Locked algorithm, spec §8.2.
//!
//! Roots = the scan root, plus `src/` if present, plus any directory that is
//! the immediate parent of a top-level package (a directory D that owns an
//! `__init__.py` chain reaching no further up — climbing D's ancestors while
//! each still owns its own `__init__.py`, stopping at the first ancestor that
//! doesn't). The last case subsumes the first two for any repo that actually
//! HAS a top-level package there, but `""` and `"src"` are still added
//! explicitly so a repo with loose top-level modules (no package at all)
//! still gets a usable root.
//!
//! Everything needed to build that picture — every file that exists, and
//! which directories own an `__init__.py` — is already present in the
//! `FileFacts` path list for this partition (the same file listing the scan
//! already walked). Unlike Go's `go.mod` or Rust's `Cargo.toml`, Python
//! resolution reads no manifest; `root` is used only to strip the absolute
//! prefix off each `file` so endpoints are the root-relative form every layer
//! shares (§4.2).
//!
//! **Relative imports** (`level >= 1`) are mechanical directory arithmetic:
//! a module's `__package__` is exactly its own containing directory, whether
//! or not the file is that directory's `__init__.py` (both cases dot to the
//! same name), so no per-file special case is needed. `level` climbs
//! `level - 1` directories from there (one dot = the current package, no
//! climb); a climb past the top of the tree is `unresolved_unknown`
//! ("attempted relative import beyond top-level package").
//!
//! **Absolute imports** (`level == 0`) longest-prefix-match the dotted module
//! against the discovered roots, most specific (longest) first. The first
//! component decides scope: if no root has anything by that name, the import
//! is `unresolved_external` (stdlib/site-packages); if some root does but the
//! full dotted path still fails to resolve, that's the resolver's own error
//! term, `unresolved_unknown` — never conflated with the scope decision.
//!
//! A directory with no `__init__.py` still resolves as a **namespace
//! package** fallback, matched by directory, at either import kind.
//!
//! **Known gap** (not fixable at this granularity — see the WP report):
//! `from . import x` carries no name list in [`ImportDetail::Python`] (only
//! `level`/`module`/`is_star`), so a bare relative import with no explicit
//! module segment cannot distinguish "x is a submodule" from "x is a name
//! bound inside `__init__.py`". This resolver always takes the package's own
//! `__init__.py` (or its namespace directory) in that case — sound as "some
//! edge to the right package", but it can under-name the true submodule
//! target, and produces a same-file self-edge when the importing file IS
//! that `__init__.py`.

use crate::metrics::facts::{FileFacts, ImportDetail};
use crate::metrics::resolve::{ResolveOutput, ResolvedEdge};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

pub fn resolve(facts: &[FileFacts], root: &Path) -> ResolveOutput {
    // Endpoints are root-relative FILE paths (§4.2). Production sources hand out
    // absolute `file` paths whose components would otherwise carry the whole
    // `/home/.../repo` prefix into both the index and every `to`, while `from`
    // kept its leading slash — two spellings of the same file, invisible to each
    // other at graph-intern time and across WP7's layers. Stripping root here
    // makes `from` and `to` the identical root-relative form (both are
    // `join(root-relative components)`).
    let index = Index::build(facts, root);
    let mut out = ResolveOutput::default();
    for file_facts in facts {
        let from = join(&components_rel(&file_facts.file, root));
        let dir = dir_components_rel(&file_facts.file, root);
        for import in &file_facts.imports {
            let ImportDetail::Python { level, module, .. } = &import.detail else {
                continue;
            };
            match resolve_one(&index, &dir, *level, module.as_deref()) {
                // A file coupling to itself is not coupling (D54; the graph engine
                // drops self-edges anyway). `from . import x` inside a package's
                // own `__init__.py` resolves the package to that same file — a
                // self-edge the documented known-gap warns about; skip it.
                Resolution::Edge(to) if to == from => {}
                Resolution::Edge(to) => out.edges.push(ResolvedEdge {
                    from: from.clone(),
                    to,
                }),
                Resolution::External => out.unresolved_external += 1,
                Resolution::Unknown => out.unresolved_unknown += 1,
            }
        }
    }
    out
}

enum Resolution {
    Edge(String),
    External,
    Unknown,
}

/// The whole-partition picture the resolver reasons against: every known
/// file, every known directory (a file's path is a member of `files`; every
/// proper prefix of that path is a member of `dirs`), and the discovered
/// search roots, longest first so a more specific root claims an import
/// before the scan root falls back to claiming it too broadly.
struct Index {
    files: HashSet<Vec<String>>,
    dirs: HashSet<Vec<String>>,
    roots: Vec<Vec<String>>,
}

impl Index {
    fn build(facts: &[FileFacts], root: &Path) -> Self {
        let files: HashSet<Vec<String>> = facts
            .iter()
            .map(|f| components_rel(&f.file, root))
            .collect();

        let mut dirs: HashSet<Vec<String>> = HashSet::new();
        for path in &files {
            for i in 0..path.len() {
                dirs.insert(path[..i].to_vec());
            }
        }

        let packages: HashSet<Vec<String>> = files
            .iter()
            .filter(|p| p.last().map(String::as_str) == Some("__init__.py"))
            .map(|p| p[..p.len() - 1].to_vec())
            .collect();

        let mut roots: HashSet<Vec<String>> = HashSet::new();
        roots.insert(Vec::new());
        if files
            .iter()
            .any(|p| p.first().map(String::as_str) == Some("src"))
        {
            roots.insert(vec!["src".to_string()]);
        }
        for path in &files {
            let dir = &path[..path.len().saturating_sub(1)];
            let mut cur = dir.to_vec();
            let mut found_package = false;
            while packages.contains(&cur) {
                found_package = true;
                if cur.is_empty() {
                    break;
                }
                cur.pop();
            }
            if found_package {
                roots.insert(cur);
            }
        }

        let mut roots: Vec<Vec<String>> = roots.into_iter().collect();
        roots.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

        Index { files, dirs, roots }
    }
}

fn components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// Root-relative path components. Production `file` paths are absolute
/// (`root.join(rel)`); without stripping root, `components` would fold the whole
/// `/home/.../repo` prefix into the module path, so an import `pkg.b` would
/// "resolve" to `home/.../repo/pkg/b.py` and never match anything a co-change or
/// clone layer names root-relative. Already-relative fixture paths no-op.
fn components_rel(path: &Path, root: &Path) -> Vec<String> {
    components(path.strip_prefix(root).unwrap_or(path))
}

fn dir_components_rel(path: &Path, root: &Path) -> Vec<String> {
    let mut c = components_rel(path, root);
    c.pop();
    c
}

fn join(parts: &[String]) -> String {
    let mut p = PathBuf::new();
    for part in parts {
        p.push(part);
    }
    p.to_string_lossy().into_owned()
}

fn resolve_one(index: &Index, dir: &[String], level: u32, module: Option<&str>) -> Resolution {
    let module_components: Vec<String> = module
        .map(|m| m.split('.').map(str::to_string).collect())
        .unwrap_or_default();
    if level == 0 {
        resolve_absolute(index, &module_components)
    } else {
        resolve_relative(index, dir, level, &module_components)
    }
}

/// A leaf directory `cur` resolves three ways, tried in order: a same-name
/// `.py` module file, its own `__init__.py` (it's a package), or — the
/// namespace-package fallback — simply existing as a directory at all.
fn resolve_leaf(cur: &[String], index: &Index) -> Option<String> {
    if let Some((last, dir)) = cur.split_last() {
        let mut module_path = dir.to_vec();
        module_path.push(format!("{last}.py"));
        if index.files.contains(&module_path) {
            return Some(join(&module_path));
        }
    }
    let mut init_path = cur.to_vec();
    init_path.push("__init__.py".to_string());
    if index.files.contains(&init_path) {
        return Some(join(&init_path));
    }
    if index.dirs.contains(cur) {
        return Some(join(cur));
    }
    None
}

/// Walk `base` + `components` one component at a time; every intermediate
/// step must land on a real directory (package or namespace), and the final
/// step is resolved as a leaf. Also handles the bare-directory case
/// (`components` empty — a `from . import x` with no explicit module) by
/// resolving `base` itself as the leaf.
fn resolve_path(base: &[String], components: &[String], index: &Index) -> Option<String> {
    let mut cur = base.to_vec();
    if components.is_empty() {
        return resolve_leaf(&cur, index);
    }
    for (i, comp) in components.iter().enumerate() {
        cur.push(comp.clone());
        if i == components.len() - 1 {
            return resolve_leaf(&cur, index);
        }
        if !index.dirs.contains(&cur) {
            return None;
        }
    }
    None
}

/// Whether `root` has anything at all named `first` — a directory or a
/// module file — which is what decides "this import is meant to be
/// internal" even when the deeper path fails to resolve.
fn root_claims(root: &[String], first: &str, index: &Index) -> bool {
    let mut as_dir = root.to_vec();
    as_dir.push(first.to_string());
    if index.dirs.contains(&as_dir) {
        return true;
    }
    let mut as_module = root.to_vec();
    as_module.push(format!("{first}.py"));
    index.files.contains(&as_module)
}

fn resolve_absolute(index: &Index, components: &[String]) -> Resolution {
    let Some(first) = components.first() else {
        return Resolution::Unknown;
    };
    // Every root that can resolve this import is consulted, not just the first.
    // Two roots resolving it to DIFFERENT files is genuine ambiguity — which one
    // Python reaches depends on `sys.path` ordering, which a buildless resolver
    // cannot know — so it is the resolver's own error term, never a guess.
    // Taking the longest root silently sent an `import foo.thing` to a
    // `tests/fixtures/foo/` copy instead of the real top-level `foo/`, a false
    // edge redirecting a real dependency into fixture code. C already refuses
    // the same shape (two `util.h` for one `#include "util.h"`).
    //
    // A second resolving root is ALWAYS a genuine disagreement, never the same
    // answer twice: `resolve_path` returns `root ++ components` plus a suffix,
    // so two distinct roots cannot produce one file for one import.
    let mut resolved: Option<String> = None;
    for root in &index.roots {
        if let Some(path) = resolve_path(root, components, index) {
            if resolved.is_some() {
                return Resolution::Unknown;
            }
            resolved = Some(path);
        }
    }
    if let Some(path) = resolved {
        return Resolution::Edge(path);
    }
    for root in &index.roots {
        if root_claims(root, first, index) {
            return Resolution::Unknown;
        }
    }
    Resolution::External
}

fn resolve_relative(index: &Index, dir: &[String], level: u32, module: &[String]) -> Resolution {
    let climb = (level - 1) as usize;
    if climb > dir.len() {
        return Resolution::Unknown;
    }
    let target_dir = &dir[..dir.len() - climb];
    match resolve_path(target_dir, module, index) {
        Some(path) => Resolution::Edge(path),
        None => Resolution::Unknown,
    }
}

#[cfg(test)]
#[path = "python_resolve.test.rs"]
mod python_resolve_tests;
