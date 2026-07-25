//! Tier-2 resolution: turn a partition's raw [`ImportFact`]s into edges between
//! files (or, for Go, package directories). The edge set is the ONLY shared
//! currency across languages (§4.2) — the resolvers themselves are per-language
//! by design (D-M4), because resolution semantics do not converge (Go is
//! filesystem-literal, Python is package-relative, C is include-suffix, Rust is
//! a mod tree with re-export chains). There is no shared "resolution framework"
//! and no attempt to unify import spellings; that is the universal-IR trap.
//!
//! Granularity is native and per-language (§4.2): Go emits package-directory
//! edges, every other language emits file edges. A resolver emits edges at ONE
//! granularity, and the S0.1 oracle must compare at that same granularity or the
//! accuracy number is apples-to-oranges.
//!
//! **Buildless (D-M1/D44).** No resolver invokes a toolchain. `go.mod`,
//! `Cargo.toml`, `tsconfig.json` are read as TEXT; nothing is compiled, no
//! include-path list is discovered, no macro is expanded. What cannot be
//! resolved without a build is counted, never guessed.

use crate::lang::Lang;
use crate::metrics::facts::FileFacts;
use std::path::Path;

/// One resolved intra-repo dependency edge, at the emitting language's native
/// granularity. Endpoints are root-relative path strings (a file, or for Go a
/// package directory) — interned to graph node ids at graph-build time, per
/// partition, so two languages' path strings never share a node space.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ResolvedEdge {
    pub from: String,
    pub to: String,
}

/// A partition's resolution result. The two unresolved counters are kept
/// distinct on purpose: `external` is a scope decision (the target is a std-lib
/// or registry dependency outside the scanned root — excluded from intra-repo
/// metrics BY DEFINITION, not a failure), while `unknown` is the resolver's own
/// error term (an import it should have resolved and could not). Collapsing them
/// would hide the resolver's accuracy behind legitimate out-of-scope imports.
#[derive(Debug, Default, Clone)]
pub struct ResolveOutput {
    pub edges: Vec<ResolvedEdge>,
    pub unresolved_external: u32,
    pub unresolved_unknown: u32,
}

impl ResolveOutput {
    /// An honest empty result that counts every import as `unknown` rather than
    /// silently emitting zero edges — the stub state for a resolver not yet
    /// built. A zero-edge result that did NOT bump this counter would read as
    /// "no dependencies", indistinguishable from a real answer.
    pub fn unresolved_stub(facts: &[FileFacts]) -> Self {
        let n: u32 = facts
            .iter()
            .map(|f| u32::try_from(f.imports.len()).unwrap_or(u32::MAX))
            .sum();
        ResolveOutput {
            edges: Vec::new(),
            unresolved_external: 0,
            unresolved_unknown: n,
        }
    }
}

/// A file's canonical node name: root-relative, `/`-separated (§4.2). Every
/// layer that names a node — the resolvers, the graph's endpoint interning, and
/// WP7's co-change/clone projections — derives it HERE, because a node name is
/// only meaningful relative to the others it is compared against. Two layers
/// spelling the same file differently (one absolute, one relative) produce a
/// comparison that silently finds nothing rather than an error.
///
/// Production `file` paths are absolute (`FsSource`/`GitSource` hand out
/// `root.join(rel)`); already-relative fixture paths no-op through
/// `strip_prefix` and are used as-is.
pub fn node_file(file: &Path, root: &Path) -> String {
    path_str(file.strip_prefix(root).unwrap_or(file))
}

/// The root-relative directory containing `file` — Go's package-directory node
/// name, and the base for resolving a quoted C `#include`. `""` for a file
/// directly at the scan root: that empty string IS the root package's node
/// name, not a missing value.
pub fn node_dir(file: &Path, root: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    rel.parent().map(path_str).unwrap_or_default()
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// What a node DENOTES in a partition. Carried into the report (§4.2) because a
/// node name alone is ambiguous: `cmd/serve` is a Go package and `cmd/serve.go`
/// is a file, and a comparison that mixed the two would find nothing while
/// looking like it worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    File,
    PackageDir,
}

impl NodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::File => "file",
            NodeKind::PackageDir => "package_dir",
        }
    }
}

/// A language's native node granularity (§4.2). Go's unit of dependency is the
/// package, which is a directory on disk; every other wave-1 language resolves
/// file to file. This is the ONE place the rule lives — the resolvers, the graph
/// builder and WP7's projections all ask here rather than each re-deciding.
pub fn node_kind(lang: Lang) -> NodeKind {
    match lang {
        Lang::Go => NodeKind::PackageDir,
        Lang::Rust | Lang::Python | Lang::C => NodeKind::File,
        // Wave 2 has no resolver; file granularity is the placeholder its future
        // resolver would use, and nothing builds a graph from it yet.
        Lang::TypeScript | Lang::Tsx | Lang::Kotlin => NodeKind::File,
    }
}

/// The node name `file` contributes in `lang`'s partition — the file itself, or
/// the package directory containing it. Pairs with [`node_kind`]: same rule,
/// same place.
pub fn node_name(lang: Lang, file: &Path, root: &Path) -> String {
    match node_kind(lang) {
        NodeKind::File => node_file(file, root),
        NodeKind::PackageDir => node_dir(file, root),
    }
}

/// Resolve one language partition: every [`FileFacts`] for a single language,
/// plus the scan root (resolvers read `go.mod`/`Cargo.toml`/etc. from it as
/// text). Dispatch is per-language and exhaustive; a language with no resolver
/// yet returns the honest unresolved stub, never a bare empty.
pub fn resolve(lang: Lang, facts: &[FileFacts], root: &Path) -> ResolveOutput {
    match lang {
        Lang::Go => crate::metrics::lang::go_resolve::resolve(facts, root),
        Lang::C => crate::metrics::lang::c_resolve::resolve(facts, root),
        Lang::Python => crate::metrics::lang::python_resolve::resolve(facts, root),
        Lang::Rust => crate::metrics::lang::rust_resolve::resolve(facts, root),
        // Wave 2: no resolver, honest stub.
        Lang::TypeScript | Lang::Tsx | Lang::Kotlin => ResolveOutput::unresolved_stub(facts),
    }
}

#[cfg(test)]
#[path = "resolve.test.rs"]
mod resolve_tests;
