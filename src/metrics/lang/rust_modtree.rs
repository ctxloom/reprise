//! The Rust mod tree: per-file submodule directories, `mod` declarations
//! turned into a child map, `pub use` facts turned into a re-export
//! candidate table, and the segment-by-segment `use`-path walk that
//! consumes both. Split out of `rust_resolve.rs` (which owns crate/manifest
//! discovery) purely for the 500-line cap — same algorithm, same caller.
//!
//! # Two passes, deliberately independent of each other
//!
//! **Pass A** (`build`'s per-file loop) computes every file's submodule
//! directory and literal-child map from a PURE function of that file's own
//! path plus the discovered crate-root set — no graph traversal needed,
//! because the "does `mod foo;` in `bar.rs` mean `bar/foo.rs` or
//! `bar/../foo.rs`" question only ever depends on `bar.rs` itself (is it a
//! crate root, a `mod.rs`, or a ordinary file?), never on how `bar.rs` was
//! reached. This is also why a `mod` declaration in an unreachable
//! (orphaned) file still produces a correct edge (§ below).
//!
//! **Pass B** (`build`'s BFS) walks the children maps Pass A produced,
//! starting from every discovered crate root, to assign each REACHED file a
//! crate root (for `crate::`). A file no crate root's `mod` chain ever
//! reaches stays absent from that map — honestly: we have no idea where
//! such a file sits in the tree (dead code, or reachable only through a
//! `#[path]` this data model can't see, § rust_resolve.rs's honesty note),
//! so `crate::` facts in it fail closed as `Unknown` rather than guessing a
//! position. `self::` still works even there, because it only needs the
//! file's OWN (Pass-A-built) children map, never its place in someone
//! else's tree. `super::` is never attempted at all, for either kind of
//! file — see `ModTree::walk`'s doc comment for why a FILE-level parent
//! (the only unit this pass has) is unsound evidence for it.
//!
//! # Why a bare, unprefixed single segment is resolved by file existence
//!
//! `ImportDetail::Rust` carries no discriminator between `mod x;`, a bare
//! `use x;`, and `extern crate x;` — WP3 gives all three the identical
//! `{path, is_glob, is_reexport}` shape (confirmed by reading
//! `rust_imports.rs::collect_imports`; there is no "kind" field to add
//! without touching that owned-elsewhere file). All three ALSO only ever
//! appear as a single, unqualified identifier (Rust's grammar disallows
//! `mod a::b;`, and edition-2018+ path uniformity means a bare `use x;`
//! can only name an extern-prelude crate, never a local sibling module).
//! Given that, "does a submodule file actually exist at the position this
//! file's `mod` children would occupy" is sound, non-guessing evidence: in
//! any code that actually compiles, a file cannot carry BOTH `mod x;` and a
//! same-named bare `use x;` in the one file (that is a name collision
//! rustc rejects), so a real match can only mean one thing. The converse
//! failure mode — a bare external crate name that happens to collide with
//! an unrelated, unreferenced sibling `.rs` file — is a real but narrow
//! precision gap, named in `rust_resolve.rs`'s honesty note.

use crate::metrics::facts::FileFacts;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

pub(crate) type FileId = usize;

pub(crate) enum Resolution {
    Edge(FileId),
    External,
    Unknown,
}

struct ModNode {
    path: PathBuf,
    /// Declared-name -> child FileId, populated ONLY from bare
    /// single-segment facts that matched a real file (§ module doc).
    children: HashMap<String, FileId>,
    /// `(bound_name, target_path, is_glob)` from this file's own
    /// pub-flagged, non-glob `use` facts — the re-export fallback table a
    /// failed child lookup consults. Glob re-exports are never candidates:
    /// `pub use a::*;` binds no single name, so it cannot answer "what does
    /// the identifier X refer to here".
    reexports: Vec<(String, String)>,
}

pub(crate) struct ModTree {
    nodes: Vec<ModNode>,
    crate_root: HashMap<FileId, FileId>,
    /// Rust path identifier (package name, `-` -> `_`) -> that IN-REPO
    /// crate's lib root FileId. Populated only for crates whose lib root
    /// is itself among the scanned `facts` (§ `build`'s doc) — a crate with
    /// no `src/lib.rs`/`[lib]` override present contributes no entry, same
    /// "silently absent" policy `crate_root` already uses for a missing
    /// root. Consulted by `resolve_import` ONLY after a local-scope lookup
    /// misses, so a same-named local module always shadows an in-repo
    /// crate of the same name.
    crate_idents: HashMap<String, FileId>,
}

impl ModTree {
    pub(crate) fn path_of(&self, id: FileId) -> &Path {
        &self.nodes[id].path
    }

    /// Resolve one already-parsed `use`/`mod`/`extern crate` fact declared
    /// in file `from`. `path` is the fact's native, unresolved spelling
    /// (e.g. `"crate::a::Foo"`, `"serde"`, `"x"`); `is_glob` is whether the
    /// fact is a `use ...::*` (which walks every segment as a module — no
    /// trailing item to drop).
    pub(crate) fn resolve_import(&self, from: FileId, path: &str, is_glob: bool) -> Resolution {
        let segments: Vec<&str> = path.split("::").collect();
        let Some(&first) = segments.first() else {
            return Resolution::Unknown;
        };
        let is_prefixed = matches!(first, "crate" | "self" | "super");
        if segments.len() == 1 && !is_prefixed {
            // A bare, unqualified single segment: a `mod`/`use`/`extern
            // crate` fact indistinguishable at this data model (§ module
            // doc). Pass A already resolved every such candidate that
            // matched a real file into `children` — tried FIRST, so a
            // local module always shadows an in-repo crate of the same
            // name. Only on a miss do we ask whether `first` instead names
            // an in-repo crate (no further segments to walk: the fact
            // names the crate itself, so the target IS its root).
            return match self.nodes[from].children.get(first) {
                Some(&child) => Resolution::Edge(child),
                None => match self.crate_idents.get(first) {
                    Some(&root) => Resolution::Edge(root),
                    None => Resolution::External,
                },
            };
        }
        if !is_prefixed {
            // Multi-segment and not crate/self/super-rooted: an
            // edition-2018+ `use` path's leading segment is always an
            // extern-prelude crate name in this shape (locked algorithm) —
            // but "extern-prelude" includes crates living IN this repo
            // (a Cargo workspace path dependency), not only registry ones.
            // If `first` names one, walk the remaining segments as a
            // module chain from ITS root — the identical walk `crate::`
            // already does, just rooted at another crate's FileId instead
            // of `start_ctx`'s own. A walk that can't complete (a
            // re-export chain this resolver can't follow) is `Unknown`,
            // never `External` — the whole point of this arm is that an
            // in-repo target is never filed as "external".
            return match self.crate_idents.get(first) {
                Some(&root) => {
                    let mut visiting = HashSet::new();
                    match self.walk_from(root, &segments[1..], is_glob, 0, &mut visiting) {
                        Some(target) => Resolution::Edge(target),
                        None => Resolution::Unknown,
                    }
                }
                None => Resolution::External,
            };
        }
        let mut visiting = HashSet::new();
        match self.walk(from, &segments, is_glob, 0, &mut visiting) {
            Some(target) => Resolution::Edge(target),
            None => Resolution::Unknown,
        }
    }

    /// Consume a `crate::`/`self::` prefix from `start_ctx`'s position,
    /// then walk the remaining segments as a module chain. `walk_all`:
    /// false drops the trailing segment (treated as the imported item, the
    /// common `use a::b::Item;` shape); true walks every remaining segment
    /// (globs, and — always, regardless of the ORIGINAL fact's own
    /// glob-ness — re-export target paths being chased by `lookup_child`,
    /// because a re-export candidate is only consulted when we need
    /// segment X to BE a module, never an item).
    ///
    /// `super::` NEVER resolves — a MEASURED refusal, not a gap left
    /// unhandled (§ rust_resolve.rs's honesty note). WP3's `ImportFact`
    /// carries a file's use-sites flat, with no record of which INLINE
    /// `mod { .. }` block, if any, contains one. `#[cfg(test)] mod tests {
    /// use super::*; }` is ubiquitous in real Rust (confirmed on both
    /// corpus targets, and NOT only in test modules — e.g. `serde_core`'s
    /// `ser/impls.rs` nests `use super::SerializeStruct;` inside ordinary
    /// impl-organization submodules too) and is indistinguishable here
    /// from a genuine top-level `super::`. Resolving by FILE-level parent
    /// (this module's only unit of position) climbs one hop too far for
    /// the nested case — and because `super::` needs no name match to
    /// "succeed", just a parent that exists, it silently manufactures a
    /// real edge to the wrong file every time the containing file happens
    /// to have one, not merely on rare misses. An honest, bounded recall
    /// loss (every legitimate top-level `super::` goes uncounted too)
    /// beats a systematic precision violation the locked algorithm's
    /// plain text didn't anticipate.
    fn walk(
        &self,
        start_ctx: FileId,
        segments: &[&str],
        walk_all: bool,
        depth: u32,
        visiting: &mut HashSet<FileId>,
    ) -> Option<FileId> {
        let cur = match segments.first().copied()? {
            "crate" => *self.crate_root.get(&start_ctx)?,
            "self" => start_ctx,
            _ => return None,
        };
        // Both remaining prefixes are exactly one segment (unlike the
        // rejected `super::super::..` chaining this used to also handle).
        self.walk_from(cur, &segments[1..], walk_all, depth, visiting)
    }

    /// Walk `rest` as a module chain starting AT an already-positioned
    /// `cur` — the resolved `crate::`/`self::` position (`walk`'s only
    /// caller until now), or another IN-REPO crate's root when
    /// `resolve_import`'s cross-crate arm matched `rest`'s leading segment
    /// to a workspace member. One walk, two entry points — the module-chain
    /// logic itself doesn't know or care which.
    fn walk_from(
        &self,
        mut cur: FileId,
        rest: &[&str],
        walk_all: bool,
        depth: u32,
        visiting: &mut HashSet<FileId>,
    ) -> Option<FileId> {
        // Non-glob: the trailing segment is the imported ITEM, never
        // walked (`crate::a::Foo` walks only "a"; `crate::Foo` walks
        // nothing at all — target is the prefix position itself).
        // `saturating_sub` also covers the empty-`rest` case (a bare
        // `crate`/`self` path with nothing after it) without a separate
        // branch: 0.saturating_sub(1) == 0.
        let walk_len = if walk_all {
            rest.len()
        } else {
            rest.len().saturating_sub(1)
        };
        for seg in &rest[..walk_len] {
            cur = self.lookup_child(cur, seg, depth, visiting)?;
        }
        // Non-glob dropped the trailing segment as "the item" — but a bare
        // module import (`use crate::private;`, `use crate::{bound, dummy}`)
        // has a MODULE as its trailing segment, and at file granularity that
        // resolves to the module's own file, not the crate root. If the trailing
        // segment is a literal `mod`-declared child, descend into it. Only the
        // direct children map is consulted (never the re-export chase), so a
        // trailing ITEM re-export can't be mistaken for a module.
        if !walk_all
            && let Some(last) = rest.last()
            && let Some(&child) = self.nodes[cur].children.get(*last)
        {
            cur = child;
        }
        Some(cur)
    }

    /// Resolve a qualified-path FACT that is NOT a `use` statement (the D68
    /// recall-gap construct, § `rust_imports.rs`'s `qualified_path_candidate`
    /// doc). Deliberately NOT the same algorithm as `resolve_import`'s
    /// multi-segment `!is_prefixed` arm: ordinary code paths and `use` paths
    /// are NOT symmetric in Rust. Edition-2018+ makes a bare multi-segment
    /// `use x::y;` always name an extern-prelude crate (measured and locked
    /// for THAT shape) — but a bare `x::y` written as ordinary code resolves
    /// against the enclosing module's own item scope FIRST, which includes
    /// any sibling module this file's own `mod x;` declared. So the local
    /// children map is tried first here, exactly like the bare
    /// single-segment case in `resolve_import` already does, before falling
    /// back to an in-repo crate of the same name — the same
    /// local-shadows-crate precedence, applied to a path with more than one
    /// segment.
    ///
    /// The caller only ever asks for `Resolution::Edge`; whether a miss
    /// reports `External` or `Unknown` here is immaterial; two-crate-ident
    /// misses currently return `Unknown` for a "we tried and it wasn't
    /// there" object without needing a third variant.
    pub(crate) fn resolve_qualified_path(&self, from: FileId, path: &str) -> Resolution {
        let segments: Vec<&str> = path.split("::").collect();
        let Some(&first) = segments.first() else {
            return Resolution::Unknown;
        };
        let mut visiting = HashSet::new();
        if let Some(&child) = self.nodes[from].children.get(first) {
            return match self.walk_from(child, &segments[1..], false, 0, &mut visiting) {
                Some(target) => Resolution::Edge(target),
                None => Resolution::Unknown,
            };
        }
        match self.crate_idents.get(first) {
            Some(&root) => match self.walk_from(root, &segments[1..], false, 0, &mut visiting) {
                Some(target) => Resolution::Edge(target),
                None => Resolution::Unknown,
            },
            None => Resolution::Unknown,
        }
    }

    /// A literal `mod`-declared child wins outright. Failing that, fall
    /// back to `cur`'s re-export table (depth-capped, cycle-guarded, and
    /// refusing an ambiguous multiple match — "never guess among
    /// candidates" applies here exactly as it does to the C resolver's
    /// suffix match).
    fn lookup_child(
        &self,
        cur: FileId,
        seg: &str,
        depth: u32,
        visiting: &mut HashSet<FileId>,
    ) -> Option<FileId> {
        if let Some(&child) = self.nodes[cur].children.get(seg) {
            return Some(child);
        }
        if depth >= 8 {
            return None;
        }
        let mut candidates = self.nodes[cur]
            .reexports
            .iter()
            .filter(|(bound_name, _)| bound_name == seg);
        let (_, target) = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        if !visiting.insert(cur) {
            return None; // cycle: `cur` is already mid-chase for this fact.
        }
        let target_segments: Vec<&str> = target.split("::").collect();
        let result = self.walk(cur, &target_segments, true, depth + 1, visiting);
        visiting.remove(&cur);
        result
    }
}

/// `crate_roots` are root-relative paths (as they'd appear in a
/// [`FileFacts::file`]) of every discovered `src/lib.rs`/`src/main.rs`/
/// `src/bin/*.rs`/Cargo.toml-overridden root, across every crate the scan
/// touched. A root that doesn't correspond to any actually-scanned file
/// (an override pointing nowhere, or a package with no lib/main at all) is
/// silently absent from the resulting tree — nothing to build.
///
/// `crate_idents` maps each in-repo crate's Rust path identifier (package
/// name, `-` -> `_`) to that crate's LIB root path — the one root a `use
/// <crate>::` names (never a `[[bin]]`, which is never nameable from a
/// `use` path). Resolved to a [`FileId`] here, the same "absent if not
/// among `facts`" policy as `crate_roots` itself.
pub(crate) fn build(
    facts: &[FileFacts],
    crate_roots: &[PathBuf],
    crate_idents: &HashMap<String, PathBuf>,
) -> ModTree {
    let by_path: HashMap<&Path, FileId> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.file.as_path(), i))
        .collect();
    let root_set: HashSet<&PathBuf> = crate_roots.iter().collect();

    let mut nodes: Vec<ModNode> = facts
        .iter()
        .map(|f| ModNode {
            path: f.file.clone(),
            children: HashMap::new(),
            reexports: Vec::new(),
        })
        .collect();

    for (i, f) in facts.iter().enumerate() {
        let sub_dir = submodule_dir(&f.file, &root_set);
        for imp in &f.imports {
            let crate::metrics::facts::ImportDetail::Rust {
                path,
                is_glob,
                is_reexport,
            } = &imp.detail
            else {
                continue;
            };
            let segments: Vec<&str> = path.split("::").collect();
            if segments.len() == 1 && !matches!(segments[0], "crate" | "self" | "super") {
                let name = segments[0];
                let as_file = sub_dir.join(format!("{name}.rs"));
                let as_dir_mod = sub_dir.join(name).join("mod.rs");
                match (
                    by_path.get(as_file.as_path()),
                    by_path.get(as_dir_mod.as_path()),
                ) {
                    (Some(&child), None) | (None, Some(&child)) => {
                        nodes[i].children.insert(name.to_string(), child);
                    }
                    // Neither, or both (an on-disk ambiguity a real build
                    // could never have) — no tree edge; `resolve_import`
                    // falls back to `External` for this bare segment.
                    _ => {}
                }
            } else if *is_reexport && !*is_glob {
                // `pub use path::to::name;` — bound name is the path's own
                // last segment. An `as alias` rename is NOT recoverable
                // (WP3 keeps only the source path), so an aliased
                // re-export never becomes a candidate here — it fails
                // closed for whoever would have looked it up, never a
                // false edge (§ rust_resolve.rs honesty note).
                if let Some(&last) = segments.last() {
                    nodes[i].reexports.push((last.to_string(), path.clone()));
                }
            }
        }
    }

    let mut crate_root = HashMap::new();
    for root_path in crate_roots {
        let Some(&root_id) = by_path.get(root_path.as_path()) else {
            continue;
        };
        if crate_root.contains_key(&root_id) {
            continue; // reached by an earlier root already (rare overlap).
        }
        crate_root.insert(root_id, root_id);
        let mut queue = VecDeque::from([root_id]);
        while let Some(cur) = queue.pop_front() {
            let children: Vec<FileId> = nodes[cur].children.values().copied().collect();
            for child in children {
                if crate_root.contains_key(&child) {
                    continue;
                }
                crate_root.insert(child, root_id);
                queue.push_back(child);
            }
        }
    }

    let idents: HashMap<String, FileId> = crate_idents
        .iter()
        .filter_map(|(ident, path)| by_path.get(path.as_path()).map(|&id| (ident.clone(), id)))
        .collect();

    ModTree {
        nodes,
        crate_root,
        crate_idents: idents,
    }
}

/// Where `file`'s OWN `mod x;` declarations resolve `x` relative to:
/// - a discovered crate root (`src/lib.rs`, `src/main.rs`, or a
///   Cargo.toml-overridden `[lib]`/`[[bin]]` path): its own containing
///   directory — `mod a;` in `src/lib.rs` means `src/a.rs`.
/// - a `mod.rs`: same rule, same reason (it already IS "the file for this
///   directory's module").
/// - any other file `foo.rs`: a `foo/` subdirectory sibling to itself.
///
/// Simplification, stated once: an IMPLICIT (no Cargo.toml `[[bin]]` entry)
/// `src/bin/x.rs` with its own submodules technically needs `src/bin/x/`
/// (it shares `src/bin/` with sibling binaries, so it can't claim that
/// directory as its own) — this function treats it as a same-dir root like
/// every other discovered root instead. Rare in practice (a multi-file
/// `src/bin` binary); neither corpus sanity target exercises it.
fn submodule_dir(file: &Path, roots: &HashSet<&PathBuf>) -> PathBuf {
    let dir = file.parent().unwrap_or_else(|| Path::new(""));
    if roots.iter().any(|r| r.as_path() == file) {
        return dir.to_path_buf();
    }
    if file.file_stem().and_then(|s| s.to_str()) == Some("mod") {
        return dir.to_path_buf();
    }
    match file.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dir.join(stem),
        None => dir.to_path_buf(),
    }
}

#[cfg(test)]
#[path = "rust_modtree.test.rs"]
mod rust_modtree_tests;
