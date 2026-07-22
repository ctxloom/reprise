//! WP5: the graph engine — Martin metrics, SCC, propagation cost.
//!
//! ZERO tree-sitter and zero `crate::lang` imports, enforced by test. Nodes are
//! opaque ids; this module never learns what a node "is". One graph per language
//! partition, each at its own native granularity, so there is deliberately no
//! aggregation API here — granularity is decided before a graph is built.

/// An opaque node id, interned by the caller. The engine attaches no meaning to
/// it: whether it denotes a file or a package directory is the partition's
/// business, and mixing two partitions' ids in one graph is a bug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);
