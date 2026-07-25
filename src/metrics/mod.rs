//! Structural code metrics: coupling, cohesion, and graph metrics over the same
//! tree-sitter substrate the clone tiers use. Report-only, like the rest of reprise.
//!
//! # Two invariants that are easy to break and expensive to discover
//!
//! **1. Metrics reads the RAW CST, never a normalized tree.** Normalization
//! abstracts identifiers and buckets literals (`normalize.rs:253-254`), and an
//! import path or a field name IS an identifier — after normalization
//! `crate::foo::Bar` and `self.x` survive only as positional placeholders. This
//! pass therefore parses via `Lang::ts_language` (total over all 7 variants) and
//! reads node text directly. It never calls `Lang::profile()`, which has no
//! implementation for C.
//!
//! **2. No cross-language node space.** Every graph is built and measured inside
//! one language partition at that language's native granularity — Go's node is
//! the package directory, everyone else's is the file. `docs/PLAN.md:347` forbids
//! designing index structures that preserve cross-language comparison.

pub mod cochange;
pub mod cohesion;
pub mod facts;
pub mod graph;
pub mod history;
pub mod lang;
pub mod layers;
pub mod layers_report;
pub mod render;
pub mod report;
pub mod resolve;
