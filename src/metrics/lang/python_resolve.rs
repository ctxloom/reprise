//! Tier-2 resolver for python — STUB pending WP4. Returns the honest unresolved
//! result (every import counted as unknown), never a silent zero-edge answer.
//! The real algorithm is locked in the plan §8.2.

use crate::metrics::facts::FileFacts;
use crate::metrics::resolve::ResolveOutput;
use std::path::Path;

pub fn resolve(facts: &[FileFacts], _root: &Path) -> ResolveOutput {
    ResolveOutput::unresolved_stub(facts)
}
