//! Tier-2 resolver for Rust (spec §8.2, the "locked" algorithm). Two halves:
//! discover every crate's mod tree from `mod`/`Cargo.toml` structure (Pass A
//! in `rust_modtree.rs`), then walk each `use`/`extern crate` fact's path
//! through it (Pass C, `ModTree::resolve_import`). Node granularity is the
//! FILE, never a symbol — `use crate::x::y::Z` resolves `x::y` to a module
//! file, `Z` is never looked at.
//!
//! `facts` must already be one language partition (every entry `Lang::Rust`)
//! — `resolve.rs` dispatches per-language before calling in, same contract
//! `go_resolve`/`c_resolve`/`python_resolve` share. `root` is used ONLY to
//! read each crate's `Cargo.toml` as text (`[lib]`/`[[bin]]` `path`
//! overrides); every other structural fact (does a candidate submodule file
//! exist, is a path in-crate) is answered from `facts` itself — a resolved
//! edge always lands on a file the scan actually produced, never a disk
//! path with no [`FileFacts`] behind it (§ `rust_modtree.rs` module doc).
//!
//! # Buildless honesty — where this defeats resolution (read before trusting a number)
//!
//! - **`super::` never resolves — a MEASURED policy, not an unhandled gap.**
//!   Found by running the S0.1-style corpus check on serde and ripgrep
//!   BEFORE committing to the locked algorithm's plain text: WP3's
//!   `ImportFact` list is flat per file, with no record of which inline
//!   `mod { .. }` block (if any) a `use` sits inside. `#[cfg(test)] mod
//!   tests { use super::*; }` is one of the single most common idioms in
//!   real Rust — and it is NOT the only shape; `serde_core`'s
//!   `ser/impls.rs` nests `use super::SerializeStruct;` inside plain
//!   impl-organization submodules too. Resolving `super::` by FILE-level
//!   parent (the only unit `rust_modtree.rs` has) is indistinguishable
//!   from the nested case and — because climbing needs no name match to
//!   "succeed", just a parent that exists — would have silently
//!   manufactured a real edge to the wrong file on every such file, not
//!   just occasionally. `ModTree::walk`'s doc comment carries the full
//!   reasoning; `rust_resolve.test.rs`'s
//!   `nested_inline_mod_super_glob_never_produces_a_false_edge_to_the_files_parent`
//!   reproduces the exact pattern that surfaced it. Every `super::` fact
//!   now counts as `unresolved_unknown` — a real, uniform recall loss
//!   (legitimate top-level `super::` goes uncounted too, since nothing
//!   here can tell the two apart) traded for closing a precision hole this
//!   plan's own gate (§8.1: precision ≥ 0.90 or the language doesn't ship)
//!   would otherwise have measured as false positives.
//! - **`#[path = "..."]` is invisible.** WP3's extractor
//!   (`rust_imports.rs::collect_imports`) reads only the `mod_item`'s `name`
//!   field; no `attribute_item` sibling is in its `REFERENCED_KINDS` table,
//!   confirmed by reading that file rather than guessed. A `#[path]`-retargeted
//!   `mod x;` therefore looks IDENTICAL to a conventional one here — this
//!   resolver looks for `x.rs`/`x/mod.rs` and, finding neither (the real
//!   target is wherever `#[path]` pointed), reports `unresolved_external`.
//!   That is a documented UNDERCOUNT (a real in-crate edge goes uncounted),
//!   never a false edge — precision survives, recall does not.
//! - **`mod`/bare `use x`/`extern crate x` collapse to one shape.**
//!   `ImportDetail::Rust` carries no discriminator between them (verified —
//!   same struct, same fields, populated identically in `rust_imports.rs`
//!   for all three node kinds). This resolver treats every bare,
//!   unqualified single segment as a mod-declaration CANDIDATE and confirms
//!   it against the file index (`rust_modtree.rs` module doc explains why
//!   that's sound for code that actually compiles). The one narrow gap: a
//!   bare `use external_crate;` whose name coincidentally matches an
//!   unrelated, orphaned sibling `.rs` file gets misclassified as a mod
//!   declaration — a false edge. Believed rare (real crate names rarely
//!   collide with stray local filenames) but NOT measured; the S0.1 oracle
//!   comparison is what would catch it.
//! - **`as alias` renames are unrecoverable.** WP3 keeps only the re-export's
//!   source path, not the local binding name, so `pub use a::Foo as Bar;`
//!   can never be found by a consumer looking up `Bar`. Fails closed
//!   (`unresolved_unknown` for the consumer), never a false edge.
//! - **Macro-generated `mod`/`use` are invisible by construction (D44).** A
//!   `mod` declaration a `macro_rules!`/proc-macro expands into was never in
//!   the CST WP3 walked, so it contributes nothing here — not a resolver
//!   bug, a buildless-by-design blind spot.
//! - **Multi-crate-root overlap** (a file two different crate roots'
//!   `mod` chains BOTH reach) has the second BFS silently skip it — an
//!   assumption of least surprise, not a measured non-issue.
//! - **Edition-2015 uniform-path semantics are not modeled** — a bare `use
//!   x;` is treated as always-external (2018+ rule); both corpus targets and
//!   this crate itself are 2018+, so this is stated, not measured against
//!   2015 code.
//! - **`tests/*.rs` integration-test binaries are not crate roots.** The
//!   locked algorithm (§8.2) enumerates `src/lib.rs`/`src/main.rs`/
//!   `src/bin/*`/Cargo.toml `[lib]`/`[[bin]]` overrides only — it says
//!   nothing about `[[test]]` targets or Cargo's auto-discovered
//!   `tests/*.rs`. Every such file is therefore orphaned here (§
//!   `rust_modtree.rs`'s Pass B doc): `crate::` fails closed, `self::`
//!   still resolves. Measured, not theoretical: serde's corpus checkout is
//!   dominated by `test_suite/tests/*.rs` (roughly 150 of its 208 `.rs`
//!   files), and this is the largest single contributor to its
//!   `unresolved_unknown` count. In scope for the locked algorithm as
//!   written; named here because it materially affects what the S0.1
//!   recall number will look like.

use crate::metrics::facts::{FileFacts, ImportDetail};
use crate::metrics::resolve::{ResolveOutput, ResolvedEdge, node_file};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

#[path = "rust_modtree.rs"]
mod modtree;

#[derive(serde::Deserialize, Default)]
struct CargoManifest {
    #[serde(default)]
    package: Option<PackageSection>,
    #[serde(default)]
    lib: Option<LibTarget>,
    #[serde(default)]
    bin: Vec<BinTarget>,
}

#[derive(serde::Deserialize, Default)]
struct PackageSection {
    name: Option<String>,
}

#[derive(serde::Deserialize, Default)]
struct LibTarget {
    path: Option<String>,
}

#[derive(serde::Deserialize, Default)]
struct BinTarget {
    path: Option<String>,
}

pub fn resolve(facts: &[FileFacts], root: &Path) -> ResolveOutput {
    let mut manifest_cache: HashMap<PathBuf, bool> = HashMap::new();
    let mut crate_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for f in facts {
        crate_dirs.insert(nearest_manifest_dir(root, &f.file, &mut manifest_cache));
    }

    let mut crate_roots: Vec<PathBuf> = Vec::new();
    // Ident -> that crate's LIB root, never a bin's — a `use <crate>::`
    // path names the library, and a crate can have at most one (§ `build`'s
    // doc in rust_modtree.rs). Keyed by the package name with `-` -> `_`,
    // the identical mangling Rust itself applies at the `use` site.
    let mut crate_idents: HashMap<String, PathBuf> = HashMap::new();
    for dir in &crate_dirs {
        let manifest = read_manifest(root, dir);

        let lib_path = manifest
            .lib
            .as_ref()
            .and_then(|l| l.path.clone())
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new("src").join("lib.rs"));
        let lib_root = dir.join(lib_path);
        crate_roots.push(lib_root.clone());
        crate_roots.push(dir.join(Path::new("src").join("main.rs")));

        for bin in &manifest.bin {
            if let Some(p) = &bin.path {
                crate_roots.push(dir.join(p));
            }
        }

        let bin_dir = dir.join("src").join("bin");
        for f in facts {
            if f.file.parent() == Some(bin_dir.as_path()) {
                crate_roots.push(f.file.clone());
            }
        }

        if let Some(name) = manifest.package.as_ref().and_then(|p| p.name.clone()) {
            crate_idents.insert(name.replace('-', "_"), lib_root);
        }
    }
    crate_roots.sort();
    crate_roots.dedup();

    let tree = modtree::build(facts, &crate_roots, &crate_idents);

    let mut edges: BTreeSet<(String, String)> = BTreeSet::new();
    let mut unresolved_external = 0u32;
    let mut unresolved_unknown = 0u32;

    for (i, f) in facts.iter().enumerate() {
        for imp in &f.imports {
            match &imp.detail {
                ImportDetail::Rust { path, is_glob, .. } => {
                    match tree.resolve_import(i, path, *is_glob) {
                        modtree::Resolution::Edge(target) => {
                            insert_edge(&mut edges, &f.file, tree.path_of(target), root);
                        }
                        modtree::Resolution::External => unresolved_external += 1,
                        modtree::Resolution::Unknown => unresolved_unknown += 1,
                    }
                }
                ImportDetail::RustQualifiedPath { path } => {
                    // Asymmetric on purpose (the D68 recall-gap plan):
                    // `unresolved_external`/`unresolved_unknown` are
                    // per-`use`-STATEMENT error terms whose meaning the
                    // report depends on. A qualified-path fact contributes
                    // an edge on success and is silently DROPPED on
                    // failure — never touching either counter. Every
                    // `std::mem::swap` in the codebase would otherwise
                    // become an "external import", ballooning
                    // `unresolved_external` into meaninglessness.
                    if let modtree::Resolution::Edge(target) = tree.resolve_qualified_path(i, path)
                    {
                        insert_edge(&mut edges, &f.file, tree.path_of(target), root);
                    }
                }
                _ => {}
            }
        }
    }

    ResolveOutput {
        edges: edges
            .into_iter()
            .map(|(from, to)| ResolvedEdge { from, to })
            .collect(),
        unresolved_external,
        unresolved_unknown,
    }
}

/// Record one resolved edge, root-relative on both ends and never a
/// self-edge. Shared by both `ImportDetail::Rust` and
/// `ImportDetail::RustQualifiedPath` handling above — the endpoint and
/// self-edge rules are identical for both, only what counts as "resolved"
/// differs.
fn insert_edge(
    edges: &mut BTreeSet<(String, String)>,
    from_file: &Path,
    to_file: &Path,
    root: &Path,
) {
    // Root-relative endpoints (§4.2): production `file` paths are absolute,
    // and an absolute node here would never match the same file named
    // root-relative by the co-change/clone layers in WP7. Both sides strip
    // root.
    let from = node_file(from_file, root);
    let to = node_file(to_file, root);
    // A crate whose own name resolves back to its own root (e.g. `use
    // own_crate;` declared inside that very crate's lib.rs) is a genuine
    // resolution, not a miss — but D54: a self-edge is not coupling, so it
    // must never land in the graph.
    if from != to {
        edges.insert((from, to));
    }
}

/// Walk up from `file`'s own directory (inclusive of `root` itself) for the
/// nearest ancestor holding a `Cargo.toml` — the workspace-aware grouping
/// that lets a workspace's member crates (each with their own manifest,
/// e.g. `benches/corpus/ripgrep/crates/globset/Cargo.toml`) resolve
/// independently without ever parsing `[workspace] members` (buildless: no
/// need to, every member's own files already name their own manifest).
/// Falls back to `root` itself (no override, default conventions only) if
/// no ancestor has one.
fn nearest_manifest_dir(root: &Path, file: &Path, cache: &mut HashMap<PathBuf, bool>) -> PathBuf {
    let mut dir = file.parent().unwrap_or_else(|| Path::new(""));
    loop {
        if has_manifest(root, dir, cache) {
            return dir.to_path_buf();
        }
        if dir.as_os_str().is_empty() {
            return PathBuf::new();
        }
        dir = dir.parent().unwrap_or_else(|| Path::new(""));
    }
}

fn has_manifest(root: &Path, dir: &Path, cache: &mut HashMap<PathBuf, bool>) -> bool {
    if let Some(&hit) = cache.get(dir) {
        return hit;
    }
    let exists = root.join(dir).join("Cargo.toml").is_file();
    cache.insert(dir.to_path_buf(), exists);
    exists
}

/// Read as TEXT (D-M1/D44: no `cargo metadata`, no dependency resolution) —
/// a missing or unparseable manifest degrades to defaults (`src/lib.rs`,
/// `src/main.rs`, no `[[bin]]` overrides) rather than failing the whole
/// resolve.
fn read_manifest(root: &Path, dir: &Path) -> CargoManifest {
    match std::fs::read_to_string(root.join(dir).join("Cargo.toml")) {
        Ok(text) => toml::from_str(&text).unwrap_or_default(),
        Err(_) => CargoManifest::default(),
    }
}

#[cfg(test)]
#[path = "rust_resolve.test.rs"]
mod rust_resolve_tests;
