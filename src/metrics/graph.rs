//! WP5: the graph engine — Martin metrics, SCC, propagation cost.
//!
//! This module has no dependency on the parser or the language layer, enforced
//! by a colocated test that scans this file's source for the banned import
//! paths. Nodes are opaque ids; this module never learns what a node "is". One
//! graph per language partition, each at its own native granularity, so there
//! is deliberately no aggregation API here — granularity is decided before a
//! graph is built.

use std::collections::{HashMap, HashSet};

/// An opaque node id, interned by the caller. The engine attaches no meaning to
/// it: whether it denotes a file or a package directory is the partition's
/// business, and mixing two partitions' ids in one graph is a bug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

/// A directed dependency: `from` uses/imports `to`. Direction matches import
/// direction, not data flow — the same convention the resolvers (WP4) emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub from: NodeId,
    pub to: NodeId,
}

/// Per-node type-declaration counts, the input to the Martin abstractness
/// metric. A node that declares no types (the default) is neither abstract nor
/// concrete — see [`Graph::martin_metrics`] for how that reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NodeMetadata {
    pub abstract_types: u32,
    pub concrete_types: u32,
}

/// One node's Martin metrics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeMetrics {
    pub node: NodeId,
    /// Afferent coupling: count of distinct OTHER nodes with an edge into this
    /// one. Self-edges are excluded — a node cannot be "depended on" by itself
    /// in the sense this metric measures (see `martin_metrics` doc).
    pub ca: u32,
    /// Efferent coupling: count of distinct OTHER nodes this one has an edge
    /// to. Self-edges excluded, symmetric with `ca`.
    pub ce: u32,
    /// I = Ce / (Ca + Ce), defined as 0 when Ca + Ce = 0 (an isolated node is
    /// defined maximally stable, not undefined — see `martin_metrics` doc).
    pub instability: f64,
    /// A = abstract / (abstract + concrete), defined as 0 when the node
    /// declares no types at all (a structural zero, not "fully concrete").
    pub abstractness: f64,
    /// D = |A + I - 1|, the distance from Martin's main sequence.
    pub distance: f64,
}

/// A dependency graph confined to one language partition, at that partition's
/// native granularity (file, or package-directory for Go). The caller decides
/// granularity before construction; this type never aggregates across it.
pub struct Graph {
    nodes: Vec<NodeId>,
    edges: Vec<Edge>,
    metadata: HashMap<NodeId, NodeMetadata>,
}

impl Graph {
    pub fn new(
        nodes: Vec<NodeId>,
        edges: Vec<Edge>,
        metadata: HashMap<NodeId, NodeMetadata>,
    ) -> Self {
        Graph {
            nodes,
            edges,
            metadata,
        }
    }

    /// The node universe: the explicit node list, union'd with any node
    /// mentioned only as an edge endpoint. This keeps isolated nodes (no
    /// edges at all) visible in the report while never dropping a node whose
    /// only appearance is inside an edge.
    fn universe(&self) -> Vec<NodeId> {
        let mut seen: HashSet<NodeId> = self.nodes.iter().copied().collect();
        for e in &self.edges {
            seen.insert(e.from);
            seen.insert(e.to);
        }
        let mut all: Vec<NodeId> = seen.into_iter().collect();
        all.sort();
        all
    }

    /// Adjacency list, deduplicated per source node, self-edges retained (SCC
    /// and reachability both need them present; `martin_metrics` filters them
    /// out separately since coupling excludes self-loops).
    ///
    /// Neighbor lists are sorted. The final SCC partition and reachability set
    /// are mathematically independent of visitation order, so this is not
    /// needed for correctness — but leaving it to `HashSet`'s iteration order
    /// (randomized per process by `RandomState`) would make the internal DFS
    /// traversal, and therefore which exact code path each edge exercises,
    /// vary run to run. That turns "does this input exercise this line"
    /// into a coin flip, which is untestable and made mutation testing
    /// itself nondeterministic while this was unsorted.
    fn adjacency(&self) -> HashMap<NodeId, Vec<NodeId>> {
        let mut adj: HashMap<NodeId, HashSet<NodeId>> = HashMap::new();
        for e in &self.edges {
            adj.entry(e.from).or_default().insert(e.to);
        }
        adj.into_iter()
            .map(|(k, v)| {
                let mut neighbors: Vec<NodeId> = v.into_iter().collect();
                neighbors.sort();
                (k, neighbors)
            })
            .collect()
    }

    /// Martin metrics (Ca, Ce, I, A, D) for every node in the graph's universe
    /// (the explicit node list, union'd with any node mentioned only in an
    /// edge), sorted by `NodeId` for deterministic output.
    pub fn martin_metrics(&self) -> Vec<NodeMetrics> {
        let mut afferent: HashMap<NodeId, HashSet<NodeId>> = HashMap::new();
        let mut efferent: HashMap<NodeId, HashSet<NodeId>> = HashMap::new();
        for e in &self.edges {
            // Self-edges are not coupling to ANOTHER node: see NodeMetrics doc.
            if e.from == e.to {
                continue;
            }
            efferent.entry(e.from).or_default().insert(e.to);
            afferent.entry(e.to).or_default().insert(e.from);
        }

        let mut out: Vec<NodeMetrics> = self
            .universe()
            .into_iter()
            .map(|node| {
                let ca = afferent.get(&node).map_or(0, HashSet::len) as u32;
                let ce = efferent.get(&node).map_or(0, HashSet::len) as u32;
                let instability = if ca + ce == 0 {
                    0.0
                } else {
                    f64::from(ce) / f64::from(ca + ce)
                };

                let declared = self.metadata.get(&node).copied().unwrap_or_default();
                let total_types = declared.abstract_types + declared.concrete_types;
                let abstractness = if total_types == 0 {
                    0.0
                } else {
                    f64::from(declared.abstract_types) / f64::from(total_types)
                };

                let distance = (abstractness + instability - 1.0).abs();

                NodeMetrics {
                    node,
                    ca,
                    ce,
                    instability,
                    abstractness,
                    distance,
                }
            })
            .collect();
        out.sort_by_key(|m| m.node);
        out
    }

    /// Every strongly connected component of size >= 2 (a dependency cycle),
    /// members sorted ascending, components sorted by their smallest member.
    /// Singleton components — including a single node with only a self-loop —
    /// are NOT cycles in this report; see the module doc for why.
    pub fn sccs(&self) -> Vec<Vec<NodeId>> {
        let universe = self.universe();
        let adj = self.adjacency();
        let mut components = tarjan_scc(&universe, &adj);
        for component in &mut components {
            component.sort();
        }
        components.retain(|c| c.len() >= 2);
        components.sort_by_key(|c| c[0]);
        components
    }

    /// Density of the transitive-closure ("visibility") matrix, diagonal
    /// included: every node counts as reaching itself, whether or not it has
    /// a self-loop edge. An edgeless N-node graph therefore scores N/N^2 =
    /// 1/N. The empty graph (N=0) is defined as 0.0 (no pairs exist to be
    /// dense over).
    pub fn propagation_cost(&self) -> f64 {
        let universe = self.universe();
        let n = universe.len();
        if n == 0 {
            return 0.0;
        }
        let adj = self.adjacency();
        let mut reachable_pairs: u64 = 0;
        for &start in &universe {
            let mut visited: HashSet<NodeId> = HashSet::new();
            // Diagonal: every node reaches itself, unconditionally — this is
            // the convention, not a fact derived from a self-loop edge.
            visited.insert(start);
            let mut stack = vec![start];
            while let Some(v) = stack.pop() {
                if let Some(neighbors) = adj.get(&v) {
                    for &w in neighbors {
                        if visited.insert(w) {
                            stack.push(w);
                        }
                    }
                }
            }
            reachable_pairs += visited.len() as u64;
        }
        reachable_pairs as f64 / (n as u64 * n as u64) as f64
    }
}

/// Iterative Tarjan's algorithm (explicit call stack, not recursion, so the
/// depth is never bounded by the native stack for a large real-world
/// partition). Returns every SCC found, including singletons — callers filter
/// by size for the "is this a reported cycle" question, since the raw
/// partition is also useful internally (e.g. deciding condensation order,
/// were that ever needed).
fn tarjan_scc(universe: &[NodeId], adj: &HashMap<NodeId, Vec<NodeId>>) -> Vec<Vec<NodeId>> {
    struct Frame {
        node: NodeId,
        next_neighbor: usize,
    }

    let empty: Vec<NodeId> = Vec::new();
    let mut index_counter: i64 = 0;
    let mut indices: HashMap<NodeId, i64> = HashMap::new();
    let mut lowlink: HashMap<NodeId, i64> = HashMap::new();
    let mut on_stack: HashSet<NodeId> = HashSet::new();
    let mut tarjan_stack: Vec<NodeId> = Vec::new();
    let mut result: Vec<Vec<NodeId>> = Vec::new();

    for &root in universe {
        if indices.contains_key(&root) {
            continue;
        }

        let mut call_stack: Vec<Frame> = vec![Frame {
            node: root,
            next_neighbor: 0,
        }];
        indices.insert(root, index_counter);
        lowlink.insert(root, index_counter);
        index_counter += 1;
        tarjan_stack.push(root);
        on_stack.insert(root);

        while let Some(frame) = call_stack.last_mut() {
            let v = frame.node;
            let neighbors = adj.get(&v).unwrap_or(&empty);
            if frame.next_neighbor < neighbors.len() {
                let w = neighbors[frame.next_neighbor];
                frame.next_neighbor += 1;
                match indices.get(&w) {
                    None => {
                        indices.insert(w, index_counter);
                        lowlink.insert(w, index_counter);
                        index_counter += 1;
                        tarjan_stack.push(w);
                        on_stack.insert(w);
                        call_stack.push(Frame {
                            node: w,
                            next_neighbor: 0,
                        });
                    }
                    Some(&w_index) if on_stack.contains(&w) => {
                        let v_low = lowlink[&v];
                        if w_index < v_low {
                            lowlink.insert(v, w_index);
                        }
                    }
                    Some(_) => {}
                }
            } else {
                call_stack.pop();
                if let Some(parent) = call_stack.last() {
                    let v_low = lowlink[&v];
                    let p_low = lowlink[&parent.node];
                    if v_low < p_low {
                        lowlink.insert(parent.node, v_low);
                    }
                }
                if lowlink[&v] == indices[&v] {
                    let mut component = Vec::new();
                    loop {
                        let w = tarjan_stack
                            .pop()
                            .expect("v is on the Tarjan stack by invariant");
                        on_stack.remove(&w);
                        component.push(w);
                        if w == v {
                            break;
                        }
                    }
                    result.push(component);
                }
            }
        }
    }

    result
}

#[cfg(test)]
#[path = "graph.test.rs"]
mod graph_tests;
