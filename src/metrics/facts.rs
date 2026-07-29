//! Tier-1 fact shapes: what a single file yields before any resolution happens.
//!
//! These are shared SHAPES with per-language CONTENT. That distinction is
//! load-bearing and is not a cross-language vocabulary claim: [`ImportFact::detail`]
//! carries the language's own native spelling and is opaque to every consumer
//! except that language's own resolver. Two languages' imports are never compared,
//! and no node here may be "unified" across languages without passing the
//! promotion gate in CLAUDE.md (2+ languages AND exact equality proven by a
//! real-world corpus test).

use crate::lang::Lang;
use std::path::PathBuf;

/// Everything one source file contributes, extracted in a single CST pass while
/// the parse tree and source text are both still live.
///
/// Every string here is OWNED on purpose. Tree-sitter node text is a borrowed
/// slice of the source buffer (`node.utf8_text(src)` between `start_byte` and
/// `end_byte`), so borrowing would pin both the tree and the whole file text for
/// as long as any fact survives. Copying out what is kept lets the caller drop
/// the tree and the blob per file instead of accumulating them across the scan.
#[derive(Debug, Default, Clone)]
pub struct FileFacts {
    /// Root-relative, matching `ContentSource::root()`.
    pub file: PathBuf,
    pub imports: Vec<ImportFact>,
    pub containers: Vec<ContainerFact>,
    /// Per-language definitions (Martin A-metric input). A language with no
    /// abstract-type construct reports 0, and the report surfaces
    /// `types_declared` alongside so a structural zero reads as structural
    /// rather than as a perfect score.
    pub abstract_types: u32,
    pub concrete_types: u32,
    /// Count of `importlib`/`__import__` CALL spellings found in the file
    /// (Python only, §7.3) — a per-file counter feeding the declared
    /// undercount on dynamically-resolved imports, which the raw
    /// [`ImportFact`] list can never see. Every other language leaves this 0.
    pub dynamic_import_sites: u32,
}

/// One import/use/include site, UNRESOLVED. Resolution is per-language (WP4).
#[derive(Debug, Clone)]
pub struct ImportFact {
    /// 1-based inclusive line span, taken from the node's own
    /// `start_position().row` — tree-sitter computes this at parse time, so
    /// there is no position lookup table and none is needed.
    pub span: (u32, u32),
    pub detail: ImportDetail,
}

/// The native, unresolved spelling of an import. One variant per language; each
/// variant is private in practice to that language's resolver.
#[derive(Debug, Clone)]
pub enum ImportDetail {
    /// e.g. `crate::foo::bar::Baz`, `super::x`, a glob, or a `pub use` re-export.
    Rust {
        path: String,
        is_glob: bool,
        is_reexport: bool,
    },
    /// A dependency named ONLY through a fully-qualified inline path — a
    /// standalone `scoped_identifier`/`scoped_type_identifier` outside any
    /// `use`/`mod`/`extern crate` statement, e.g. `grep_index::Index` used
    /// as a return type with no corresponding `use` (the D68 recall gap:
    /// ripgrep's `crates/grep` facade re-exports 86 references, 85 of them
    /// spelled this way, invisible to the plain `use`-walk above).
    ///
    /// Kept as a SEPARATE variant rather than a new field on `Rust` on
    /// purpose: it lets `rust_resolve.rs` treat the two asymmetrically
    /// without disturbing `Rust`'s existing exhaustive destructuring
    /// everywhere it's already matched. A qualified-path fact contributes
    /// an edge on success and is silently dropped on failure — it must
    /// NEVER touch `unresolved_external`/`unresolved_unknown` (those are
    /// per-`use`-STATEMENT error terms; every `std::mem::swap` in a real
    /// codebase would otherwise inflate `unresolved_external` into
    /// meaninglessness). See `rust_resolve.rs`'s resolve loop for where
    /// that asymmetry is enforced.
    RustQualifiedPath {
        path: String,
    },
    /// Package path as written, e.g. `github.com/x/y/z`. Go imports name a
    /// PACKAGE (a directory), which is why Go's graph node is the package dir.
    Go {
        path: String,
    },
    /// `level` is the leading-dot count: 0 absolute, 1+ relative.
    Python {
        level: u32,
        module: Option<String>,
        is_star: bool,
    },
    /// `#include`. The quoted/system split is structural in the grammar, not a
    /// token guess: `preproc_include`'s required `path` field is a
    /// `string_literal` for `"..."` and a `system_lib_string` for `<...>`.
    /// `Computed` covers the `identifier`/`call_expression` cases the same field
    /// admits (macro-built include paths), which resolve to `unresolved_unknown`.
    C {
        form: CInclude,
    },
    /// Module specifier as written, e.g. `./util`, `../models`, `lodash`.
    TypeScript {
        specifier: String,
    },
    Kotlin {
        path: String,
        is_star: bool,
    },
}

#[derive(Debug, Clone)]
pub enum CInclude {
    Quoted(String),
    System(String),
    Computed,
}

/// A cohesion scope: the thing whose methods and fields form the LCOM4 bipartite
/// graph. Always file-local — no resolution, no cross-file lookup.
#[derive(Debug, Clone)]
pub struct ContainerFact {
    pub name: String,
    pub kind: ContainerKind,
    /// 1-based inclusive line span of the container itself.
    pub span: (u32, u32),
    pub methods: Vec<MethodFact>,
    pub declared_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerKind {
    /// A type/class/impl-aggregate.
    Type,
    /// C's module analog: the translation unit itself, whose "fields" are its
    /// file-scope `static` declarations.
    FileModule,
}

#[derive(Debug, Clone)]
pub struct MethodFact {
    pub name: String,
    pub span: (u32, u32),
    /// Field names this method touches. Receiver-qualified where the language
    /// spells the receiver (`self.x`, `r.field`); matched against the declared
    /// field table minus local shadows where it does not (Kotlin, C).
    pub field_uses: Vec<String>,
    /// Calls to sibling methods on the same receiver: candidate LCOM4 edges.
    pub sibling_calls: Vec<String>,
}

/// Per-language honesty counters. A language with no metrics support must be
/// visibly uncovered, never silently scored as zero-coupling/perfectly-cohesive.
#[derive(Debug, Default, Clone)]
pub struct MetricsStats {
    pub unsupported_files_by_lang: Vec<(Lang, u32)>,
    /// Import resolved outside the scanned root (std lib, registry dep). Not an
    /// error — intra-repo metrics exclude it by definition — but kept visible.
    pub unresolved_external: u32,
    /// Import the resolver should have resolved and could not: the resolver's
    /// own error term, deliberately a separate counter from the above.
    pub unresolved_unknown: u32,
}

/// The WP3 conformance gate every wave-1 extractor's colocated test calls:
/// the referenced constructs (`REFERENCED_KINDS`/`REFERENCED_FIELDS`, one
/// table per `lang/*.rs`) that no longer exist in `lang`'s *actually linked*
/// tree-sitter grammar. Mirrors `frontend::dead_references` (same reflection
/// contract — `id_for_node_kind(_, named = true)` / `field_id_for_name`) but
/// checks the metrics extractors' own tables instead of the IR frontend's
/// dispatch table, so a grammar bump that renames or drops a kind an
/// extractor matches on turns into a loud, localized test failure instead of
/// a silently-dead match arm. Empty result ⇒ conformant.
#[cfg(test)]
pub(crate) fn dead_references(lang: Lang, kinds: &[&str], fields: &[&str]) -> Vec<String> {
    let language = lang.ts_language();
    let mut dead = Vec::new();
    for &k in kinds {
        if language.id_for_node_kind(k, true) == 0 {
            dead.push(format!("node-kind {k:?}"));
        }
    }
    for &f in fields {
        if language.field_id_for_name(f).is_none() {
            dead.push(format!("field {f:?}"));
        }
    }
    dead
}
