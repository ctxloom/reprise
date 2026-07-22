//! Oracles are hand-derived in comments, not backed out of the implementation —
//! each non-obvious expected value states WHY it is correct.

use super::*;

fn meta(abstract_types: u32, concrete_types: u32) -> NodeMetadata {
    NodeMetadata {
        abstract_types,
        concrete_types,
    }
}

fn edge(from: u32, to: u32) -> Edge {
    Edge {
        from: NodeId(from),
        to: NodeId(to),
    }
}

fn find(metrics: &[NodeMetrics], id: u32) -> &NodeMetrics {
    metrics
        .iter()
        .find(|m| m.node == NodeId(id))
        .unwrap_or_else(|| panic!("no metrics for node {id}"))
}

// ---------------------------------------------------------------------------
// Enforcement: this module must never learn what a node denotes.
// ---------------------------------------------------------------------------

/// The whole point of the graph engine is that it is buildable, testable, and
/// correct with ZERO knowledge of tree-sitter or the language layer. This is a
/// mechanical, cheap check so a future edit can't reintroduce the coupling
/// silently (the "instrument so the next person cannot repeat this" rule).
#[test]
fn graph_module_imports_nothing_from_tree_sitter_or_lang() {
    let src = include_str!("graph.rs");
    for banned in ["tree_sitter", "crate::lang", "crate::frontend"] {
        assert!(
            !src.contains(banned),
            "src/metrics/graph.rs must not reference `{banned}` — the graph engine is opaque to what a NodeId denotes"
        );
    }
}

// ---------------------------------------------------------------------------
// Empty / single-node edge cases.
// ---------------------------------------------------------------------------

#[test]
fn empty_graph_has_no_nodes_no_sccs_and_defined_zero_propagation_cost() {
    let g = Graph::new(Vec::new(), Vec::new(), HashMap::new());
    assert!(g.martin_metrics().is_empty());
    assert!(g.sccs().is_empty());
    // N=0 makes N/N^2 = 0/0, undefined. Defined here as 0.0 (no pairs exist to
    // be dense over) rather than panicking or returning NaN, so a partition
    // with zero files degrades to "no signal" instead of a crash.
    assert_eq!(g.propagation_cost(), 0.0);
}

#[test]
fn single_isolated_node_has_zero_denominator_instability_and_abstractness() {
    // A alone: no edges, no declared types.
    let g = Graph::new(vec![NodeId(1)], Vec::new(), HashMap::new());
    let m = &g.martin_metrics()[0];
    assert_eq!(m.ca, 0);
    assert_eq!(m.ce, 0);
    // Ca + Ce = 0: defined as I = 0 (not NaN, not panic) — an isolated node is
    // defined maximally stable rather than undefined, since instability
    // measures how much OTHER code is exposed to this node's change; with no
    // relationships at all there is nothing to be unstable about.
    assert_eq!(m.instability, 0.0);
    // No metadata entry => abstract=0, concrete=0: defined as A = 0 (a
    // structural zero — "declares no types" — not "fully concrete", which
    // would misleadingly claim knowledge the node doesn't have).
    assert_eq!(m.abstractness, 0.0);
    // D = |A + I - 1| = |0 + 0 - 1| = 1: the formula applied mechanically to
    // the two defined zeros above.
    assert_eq!(m.distance, 1.0);
    assert!(g.sccs().is_empty());
    // A single node always reaches itself (diagonal convention): 1 reachable
    // pair out of 1^2 possible = 1.0.
    assert_eq!(g.propagation_cost(), 1.0);
}

// ---------------------------------------------------------------------------
// Self-edge.
// ---------------------------------------------------------------------------

#[test]
fn self_edge_does_not_count_as_coupling_and_is_not_reported_as_a_cycle() {
    let mut metadata = HashMap::new();
    metadata.insert(NodeId(1), meta(1, 1)); // abstractness = 1/2 = 0.5
    let g = Graph::new(vec![NodeId(1)], vec![edge(1, 1)], metadata);
    let m = &g.martin_metrics()[0];
    // A self-edge is not coupling to ANOTHER node — Ca/Ce count distinct
    // OTHER nodes only, by definition (see NodeMetrics doc). If self-edges
    // counted, a node could inflate its own instability by "importing
    // itself", which is not a real dependency relationship.
    assert_eq!(m.ca, 0);
    assert_eq!(m.ce, 0);
    assert_eq!(m.instability, 0.0);
    assert_eq!(m.abstractness, 0.5);
    // D = |0.5 + 0 - 1| = 0.5
    assert_eq!(m.distance, 0.5);
    // A lone node with only a self-loop forms a Tarjan SCC of size 1. This
    // engine's cycle report is size >= 2 only (see module/sccs doc) — a
    // single node "depending on itself" is not the actionable dependency
    // cycle this report exists to surface.
    assert!(g.sccs().is_empty());
    // Diagonal is unconditional (always counted), so the self-loop edge is a
    // no-op for propagation cost: still 1/1 = 1.0.
    assert_eq!(g.propagation_cost(), 1.0);
}

// ---------------------------------------------------------------------------
// Disconnected components.
// ---------------------------------------------------------------------------

#[test]
fn disconnected_components_do_not_interact() {
    // A -> B, and separately C -> D. Two components sharing nothing.
    let nodes = vec![NodeId(1), NodeId(2), NodeId(3), NodeId(4)];
    let edges = vec![edge(1, 2), edge(3, 4)];
    let g = Graph::new(nodes, edges, HashMap::new());

    let metrics = g.martin_metrics();
    let a = find(&metrics, 1);
    let b = find(&metrics, 2);
    let c = find(&metrics, 3);
    let d = find(&metrics, 4);
    assert_eq!((a.ca, a.ce), (0, 1));
    assert_eq!((b.ca, b.ce), (1, 0));
    assert_eq!((c.ca, c.ce), (0, 1));
    assert_eq!((d.ca, d.ce), (1, 0));

    assert!(g.sccs().is_empty());

    // Reachability (diagonal included): A->{A,B}=2, B->{B}=1, C->{C,D}=2,
    // D->{D}=1. Total reachable pairs = 6. N=4, N^2=16. PC = 6/16 = 0.375.
    assert_eq!(g.propagation_cost(), 0.375);
}

// ---------------------------------------------------------------------------
// A pure cycle.
// ---------------------------------------------------------------------------

#[test]
fn a_pure_three_cycle_is_one_scc_with_propagation_cost_one() {
    // A -> B -> C -> A.
    let nodes = vec![NodeId(1), NodeId(2), NodeId(3)];
    let edges = vec![edge(1, 2), edge(2, 3), edge(3, 1)];
    let g = Graph::new(nodes, edges, HashMap::new());

    let sccs = g.sccs();
    assert_eq!(sccs.len(), 1);
    assert_eq!(sccs[0], vec![NodeId(1), NodeId(2), NodeId(3)]);

    // Every node reaches every node (it's one strongly connected cycle), so
    // ALL 9 (i,j) pairs including the diagonal are reachable: PC = 9/9 = 1.0.
    assert_eq!(g.propagation_cost(), 1.0);

    // Every node has exactly one predecessor and one successor around the
    // ring: Ca=1, Ce=1, I = 1/2 for all three.
    let metrics = g.martin_metrics();
    for id in [1u32, 2, 3] {
        let m = find(&metrics, id);
        assert_eq!((m.ca, m.ce), (1, 1));
        assert_eq!(m.instability, 0.5);
    }
}

// ---------------------------------------------------------------------------
// A DAG (chain) — the plan's PC = 6/9 oracle.
// ---------------------------------------------------------------------------

#[test]
fn a_three_node_chain_has_propagation_cost_six_ninths_and_only_singleton_sccs() {
    // A -> B -> C, no back edge: a DAG.
    let nodes = vec![NodeId(1), NodeId(2), NodeId(3)];
    let edges = vec![edge(1, 2), edge(2, 3)];
    let g = Graph::new(nodes, edges, HashMap::new());

    // A DAG has no cycles: every SCC is a singleton, and singletons are not
    // reported (size >= 2 only).
    assert!(g.sccs().is_empty());

    // Reachability (diagonal included): A reaches {A,B,C}=3 (via the chain);
    // B reaches {B,C}=2; C reaches {C}=1 (no outgoing edges, diagonal only).
    // Total = 3+2+1 = 6. N=3, N^2=9. PC = 6/9.
    assert_eq!(g.propagation_cost(), 6.0 / 9.0);
}

// ---------------------------------------------------------------------------
// Nested / overlapping cycle shapes collapse to the maximal SCC.
// ---------------------------------------------------------------------------

#[test]
fn overlapping_cycles_collapse_to_one_maximal_scc_and_a_disjoint_cycle_stays_separate() {
    // A <-> B is a 2-cycle by itself; B -> C -> A extends it so A, B, and C
    // are ALL mutually reachable (A->B->C->A, and B->A directly). Tarjan's
    // SCCs are maximal, so the correct answer is ONE component {A,B,C}, not
    // two overlapping ones ({A,B} and {A,B,C}) — SCCs partition the graph and
    // never nest or overlap by construction; this test pins that a graph with
    // multiple cycle-looking edge patterns still collapses to the single
    // maximal partition.
    //
    // D <-> E is a second, fully disjoint 2-cycle, proving multiple SCCs in
    // one graph are each found and neither merges with nor is swallowed by
    // the other.
    let nodes = vec![NodeId(1), NodeId(2), NodeId(3), NodeId(4), NodeId(5)];
    let edges = vec![
        edge(1, 2),
        edge(2, 1),
        edge(2, 3),
        edge(3, 1),
        edge(4, 5),
        edge(5, 4),
    ];
    let g = Graph::new(nodes, edges, HashMap::new());

    let mut sccs = g.sccs();
    sccs.sort_by_key(|c| c[0]);
    assert_eq!(
        sccs,
        vec![
            vec![NodeId(1), NodeId(2), NodeId(3)],
            vec![NodeId(4), NodeId(5)]
        ]
    );
}

#[test]
fn an_edge_into_an_already_finished_node_does_not_manufacture_a_cycle() {
    // A -> B, A -> C, C -> B. Node ids are chosen so B < C, and adjacency
    // lists are sorted (see `Graph::adjacency`), so DFS from A visits B
    // first: B has no outgoing edges, so it finishes and comes OFF the
    // Tarjan stack before C is even discovered. When C is then visited and
    // follows its edge to B, B is a "cross edge" target — already indexed,
    // but no longer on the stack. Tarjan's algorithm must NOT treat that as
    // a back-edge into the current DFS path (the `on_stack` check exists
    // exactly to distinguish a real back-edge from a cross-edge to an
    // already-closed component). There is no cycle here at all: A->B, A->C,
    // C->B is a DAG (B has no outgoing edges, so nothing points back to A or
    // C). Every node must therefore end up in its own singleton SCC, and the
    // size->=2 report must be empty.
    let nodes = vec![NodeId(1), NodeId(2), NodeId(3)];
    let edges = vec![edge(1, 2), edge(1, 3), edge(3, 2)];
    let g = Graph::new(nodes, edges, HashMap::new());
    assert!(g.sccs().is_empty());
}

#[test]
fn a_two_cycle_hanging_off_a_root_is_reported_without_absorbing_the_root() {
    // A -> B -> C -> B. B and C form a genuine 2-cycle (B->C->B); A merely
    // points INTO the cycle and is not reachable FROM the cycle, so A is not
    // part of it. The correct SCC partition is exactly {B, C} (one
    // component, size 2) plus A as an untouched singleton — never {A,B,C}
    // (A is not on any cycle) and never three singletons (B and C really do
    // reach each other).
    let nodes = vec![NodeId(1), NodeId(2), NodeId(3)];
    let edges = vec![edge(1, 2), edge(2, 3), edge(3, 2)];
    let g = Graph::new(nodes, edges, HashMap::new());
    assert_eq!(g.sccs(), vec![vec![NodeId(2), NodeId(3)]]);
}

// ---------------------------------------------------------------------------
// A known-by-hand Martin worked example.
// ---------------------------------------------------------------------------

#[test]
fn hand_computed_martin_metrics_on_a_five_node_graph() {
    // Edges: A->B, A->C, B->C, D->C, E->A.
    //
    // Efferent (Ce, distinct OTHER targets) / Afferent (Ca, distinct OTHER
    // sources), read directly off the edge list:
    //   A: efferent {B,C} => Ce=2; afferent {E} => Ca=1; I = 2/3
    //   B: efferent {C}   => Ce=1; afferent {A} => Ca=1; I = 1/2
    //   C: efferent {}    => Ce=0; afferent {A,B,D} => Ca=3; I = 0/3 = 0
    //   D: efferent {C}   => Ce=1; afferent {}  => Ca=0; I = 1/1 = 1
    //   E: efferent {A}   => Ce=1; afferent {}  => Ca=0; I = 1/1 = 1
    //
    // Metadata (abstract, concrete) => A = abstract/(abstract+concrete):
    //   A: (1,1) => 0.5      B: (0,2) => 0        C: (2,0) => 1
    //   D: (0,0) => 0 (structural zero, no metadata entry)
    //   E: (1,0) => 1
    //
    // D = |A + I - 1|:
    //   A: |0.5 + 2/3 - 1|      = 1/6
    //   B: |0   + 0.5 - 1|      = 0.5
    //   C: |1   + 0   - 1|      = 0
    //   D: |0   + 1   - 1|      = 0
    //   E: |1   + 1   - 1|      = 1
    let nodes = vec![NodeId(1), NodeId(2), NodeId(3), NodeId(4), NodeId(5)];
    let edges = vec![edge(1, 2), edge(1, 3), edge(2, 3), edge(4, 3), edge(5, 1)];
    let mut metadata = HashMap::new();
    metadata.insert(NodeId(1), meta(1, 1)); // A
    metadata.insert(NodeId(2), meta(0, 2)); // B
    metadata.insert(NodeId(3), meta(2, 0)); // C
    // D (NodeId 4) gets no entry: structural zero.
    metadata.insert(NodeId(5), meta(1, 0)); // E
    let g = Graph::new(nodes, edges, metadata);

    let metrics = g.martin_metrics();

    let a = find(&metrics, 1);
    assert_eq!((a.ca, a.ce), (1, 2));
    assert!((a.instability - 2.0 / 3.0).abs() < 1e-12);
    assert_eq!(a.abstractness, 0.5);
    assert!((a.distance - 1.0 / 6.0).abs() < 1e-12);

    let b = find(&metrics, 2);
    assert_eq!((b.ca, b.ce), (1, 1));
    assert_eq!(b.instability, 0.5);
    assert_eq!(b.abstractness, 0.0);
    assert_eq!(b.distance, 0.5);

    let c = find(&metrics, 3);
    assert_eq!((c.ca, c.ce), (3, 0));
    assert_eq!(c.instability, 0.0);
    assert_eq!(c.abstractness, 1.0);
    assert_eq!(c.distance, 0.0);

    let d = find(&metrics, 4);
    assert_eq!((d.ca, d.ce), (0, 1));
    assert_eq!(d.instability, 1.0);
    assert_eq!(d.abstractness, 0.0); // structural zero: D declares no types
    assert_eq!(d.distance, 0.0);

    let e = find(&metrics, 5);
    assert_eq!((e.ca, e.ce), (0, 1));
    assert_eq!(e.instability, 1.0);
    assert_eq!(e.abstractness, 1.0);
    assert_eq!(e.distance, 1.0);

    // A->B->C plus D->C, E->A: no back edges anywhere, so this is a DAG —
    // zero SCCs of size >= 2.
    assert!(g.sccs().is_empty());
}

// ---------------------------------------------------------------------------
// Two partitions computed independently (no shared/global state).
// ---------------------------------------------------------------------------

#[test]
fn two_structurally_identical_partitions_yield_identical_non_interacting_results() {
    // Partition 1: ids 1,2,3, edges 1->2->3->1 (a cycle).
    let g1 = Graph::new(
        vec![NodeId(1), NodeId(2), NodeId(3)],
        vec![edge(1, 2), edge(2, 3), edge(3, 1)],
        HashMap::new(),
    );
    // Partition 2: same SHAPE, disjoint ids (as if a different language
    // partition's NodeId space) — 101,102,103, same cycle structure.
    let g2 = Graph::new(
        vec![NodeId(101), NodeId(102), NodeId(103)],
        vec![edge(101, 102), edge(102, 103), edge(103, 101)],
        HashMap::new(),
    );

    // Compute g1, then g2, then g1 AGAIN — if any shared/global state (a
    // cache, a static counter) leaked between instances, computing g2 in
    // between would perturb the second g1 read.
    let g1_metrics_first = g1.martin_metrics();
    let g1_pc_first = g1.propagation_cost();
    let g2_metrics = g2.martin_metrics();
    let g2_pc = g2.propagation_cost();
    let g1_metrics_second = g1.martin_metrics();
    let g1_pc_second = g1.propagation_cost();

    assert_eq!(g1_metrics_first, g1_metrics_second);
    assert_eq!(g1_pc_first, g1_pc_second);

    // Same shape => same Ca/Ce/I/A/D values, just on different ids. Compare
    // by structural position (ring order), since a HashMap-backed graph makes
    // no id-ordering promise between the two partitions.
    for (id1, id2) in [(1u32, 101u32), (2, 102), (3, 103)] {
        let m1 = find(&g1_metrics_first, id1);
        let m2 = find(&g2_metrics, id2);
        assert_eq!(m1.ca, m2.ca);
        assert_eq!(m1.ce, m2.ce);
        assert_eq!(m1.instability, m2.instability);
        assert_eq!(m1.abstractness, m2.abstractness);
        assert_eq!(m1.distance, m2.distance);
    }
    assert_eq!(g1_pc_first, g2_pc);
}

// ---------------------------------------------------------------------------
// Property tests: bounded ranges, relabeling invariance.
// ---------------------------------------------------------------------------

/// I, A, and D are all algebraically bounded to [0, 1] by construction (I and
/// A are ratios of nonnegative counts or defined as exactly 0; D = |A+I-1|
/// with A,I in [0,1] puts A+I in [0,2], so A+I-1 in [-1,1] and the absolute
/// value is in [0,1]). This sweeps a range of hand-built shapes — deliberately
/// NOT randomized (no `rand` dependency; determinism keeps failures
/// reproducible) — to catch an implementation that violates the algebra
/// (e.g. an off-by-one denominator) rather than to "fuzz" for surprises.
#[test]
fn instability_abstractness_and_distance_stay_within_unit_interval() {
    let shapes: Vec<(Vec<NodeId>, Vec<Edge>)> = vec![
        (vec![NodeId(1)], vec![]),
        (vec![NodeId(1)], vec![edge(1, 1)]),
        (vec![NodeId(1), NodeId(2)], vec![edge(1, 2)]),
        (vec![NodeId(1), NodeId(2)], vec![edge(1, 2), edge(2, 1)]),
        (
            vec![NodeId(1), NodeId(2), NodeId(3), NodeId(4)],
            vec![
                edge(1, 2),
                edge(1, 3),
                edge(1, 4),
                edge(2, 3),
                edge(3, 4),
                edge(4, 1),
            ],
        ),
    ];
    for (nodes, edges) in shapes {
        for a in 0..3u32 {
            for c in 0..3u32 {
                let mut metadata = HashMap::new();
                for &n in &nodes {
                    metadata.insert(n, meta(a, c));
                }
                let g = Graph::new(nodes.clone(), edges.clone(), metadata);
                for m in g.martin_metrics() {
                    assert!(
                        (0.0..=1.0).contains(&m.instability),
                        "I out of range: {m:?}"
                    );
                    assert!(
                        (0.0..=1.0).contains(&m.abstractness),
                        "A out of range: {m:?}"
                    );
                    assert!((0.0..=1.0).contains(&m.distance), "D out of range: {m:?}");
                }
            }
        }
    }
}

#[test]
fn propagation_cost_is_invariant_under_node_relabeling() {
    // A -> B -> C, same shape as the chain oracle above, PC = 6/9.
    let base = Graph::new(
        vec![NodeId(1), NodeId(2), NodeId(3)],
        vec![edge(1, 2), edge(2, 3)],
        HashMap::new(),
    );
    // Same structure, arbitrary disjoint ids, non-monotonic on purpose (999 <
    // no relation to 7 or 50) so the test can't pass by accident from id
    // ordering matching graph structure.
    let relabeled = Graph::new(
        vec![NodeId(50), NodeId(7), NodeId(999)],
        vec![edge(50, 7), edge(7, 999)],
        HashMap::new(),
    );
    assert_eq!(base.propagation_cost(), relabeled.propagation_cost());
}
