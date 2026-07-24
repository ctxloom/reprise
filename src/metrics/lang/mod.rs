//! Per-language metrics extraction. One arm per [`Lang`] variant, exhaustively.
//!
//! Resolvers and extractors are per-language BY DESIGN (not by accident, and not
//! pending a refactor). Asking "which language is this?" here is correct; the
//! shared thing is the fact SHAPE and the downstream graph math, never a unified
//! import/edge vocabulary. Forcing one is the failure mode `docs/universal-ir-trap.md`
//! catalogues, and `docs/PLAN.md:347` forbids designing index structures that
//! preserve the cross-language option.
//!
//! Wave 1 (Rust, Python, Go, C) has real arms. Wave 2 (TypeScript, Tsx, Kotlin)
//! has counted stubs: they return empty facts AND increment the unsupported
//! counter, so a TS-heavy repo reports "not yet covered" rather than a fake
//! perfectly-cohesive, zero-coupling score. No `todo!()`, no panic, no silent zero.

use crate::lang::Lang;
use crate::metrics::facts::FileFacts;
use std::path::Path;

pub mod c;
pub mod go;
pub mod kotlin;
pub mod python;
pub mod rust;
pub mod typescript;

pub mod c_resolve;
pub mod go_resolve;
pub mod python_resolve;
pub mod rust_resolve;

/// Whether metrics extraction covers `lang`. Wave-2 languages parse fine but
/// yield no facts yet; callers must count them as unsupported rather than
/// treating an empty `FileFacts` as a measured result.
pub fn is_supported(lang: Lang) -> bool {
    match lang {
        Lang::Rust | Lang::Python | Lang::Go | Lang::C => true,
        Lang::TypeScript | Lang::Tsx | Lang::Kotlin => false,
    }
}

/// Extract one file's Tier-1 facts. `src` must outlive the call only — every
/// string kept in [`FileFacts`] is copied out before returning, so the caller
/// may drop the tree and the source text immediately afterwards.
pub fn extract(path: &Path, src: &str, lang: Lang) -> FileFacts {
    match lang {
        Lang::Rust => rust::extract(path, src),
        Lang::Python => python::extract(path, src),
        Lang::Go => go::extract(path, src),
        Lang::C => c::extract(path, src),
        // Wave 2: counted stubs. The caller increments
        // `MetricsStats::unsupported_files_by_lang` for these.
        Lang::TypeScript | Lang::Tsx => typescript::extract(path, src),
        Lang::Kotlin => kotlin::extract(path, src),
    }
}
