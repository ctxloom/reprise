//! WP1: a generalized LCOM4 (Hitz-Montazeri form) over `ContainerFact`.
//!
//! Vertices are the container's methods, already filtered to the
//! receiver-bearing set by the per-language extractor (`lang/*.rs`) — C's
//! `FileModule` container is the one case where that filter is the identity
//! (every function in a translation unit is a vertex; see `lang/c.rs`).
//! Two methods connect iff (a) they touch a common field, or (b) one's
//! `sibling_calls` names the other's declared method name. LCOM4 is the
//! number of connected components in that graph: 1 means cohesive, k>=2
//! means k interleaved responsibilities.
//!
//! Language-agnostic on purpose (checked by a source-scan test colocated with
//! this module): it consumes only the shared `ContainerFact`/`MethodFact`
//! shapes and knows nothing about the parsing substrate or any specific
//! language.

use crate::metrics::facts::{ContainerFact, ContainerKind};

/// The LCOM4 finding for one container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CohesionFinding {
    pub container: String,
    pub kind: ContainerKind,
    /// 1-based inclusive line span of the container, carried through from
    /// `ContainerFact::span` for report rendering.
    pub span: (u32, u32),
    pub methods: usize,
    /// `None` when `methods < 2`: LCOM4 has no defined reading there (not a
    /// real count of interleaved responsibilities), so a bogus `Some(1)` or
    /// `Some(0)` must never be synthesized. `methods` stays visible on the
    /// finding either way, so `methods < 2` is data, not a silent drop.
    pub lcom4: Option<u32>,
    /// Always `"file"` in v1: cohesion is computed file-local by
    /// construction — no cross-file Rust `impl` aggregation, no cross-file Go
    /// package merge. Carried as data so the scope limitation shows up in
    /// report output rather than being an undocumented assumption.
    pub scope: &'static str,
}

/// Analyze one container's bipartite method/field graph.
pub fn analyze(container: &ContainerFact) -> CohesionFinding {
    let n = container.methods.len();
    let lcom4 = if n < 2 {
        None
    } else {
        Some(components(container))
    };
    CohesionFinding {
        container: container.name.clone(),
        kind: container.kind.clone(),
        span: container.span,
        methods: n,
        lcom4,
        scope: "file",
    }
}

fn find(parent: &mut [usize], x: usize) -> usize {
    if parent[x] != x {
        parent[x] = find(parent, parent[x]);
    }
    parent[x]
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        parent[ra] = rb;
    }
}

/// Union-find over method indices, then count distinct roots.
fn components(container: &ContainerFact) -> u32 {
    let methods = &container.methods;
    let n = methods.len();
    let mut parent: Vec<usize> = (0..n).collect();

    // Field-use edges: any two methods sharing at least one field name.
    // O(n^2 * avg_fields) is fine — containers are file-local method counts,
    // not corpus-scale.
    for i in 0..n {
        for j in (i + 1)..n {
            let shares_a_field = methods[i]
                .field_uses
                .iter()
                .any(|f| methods[j].field_uses.contains(f));
            if shares_a_field {
                union(&mut parent, i, j);
            }
        }
    }

    // Sibling-call edges: a call naming another method's declared name.
    // A call naming nothing in this container (external call, or a name the
    // extractor recorded defensively) is inert — no matching vertex, no
    // edge. A method calling itself unions a vertex with itself, a no-op.
    for i in 0..n {
        for callee in &methods[i].sibling_calls {
            if let Some(j) = methods.iter().position(|m| &m.name == callee) {
                union(&mut parent, i, j);
            }
        }
    }

    let mut roots: Vec<usize> = (0..n).map(|i| find(&mut parent, i)).collect();
    roots.sort_unstable();
    roots.dedup();
    roots.len() as u32
}

#[cfg(test)]
#[path = "cohesion.test.rs"]
mod cohesion_tests;
