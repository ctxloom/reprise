use super::*;
use crate::metrics::report::{
    CohesionRecord, GraphSection, MetricsReport, NodeRecord, StatsSection,
};

fn node(name: &str, ca: u32, ce: u32, distance: f64) -> NodeRecord {
    NodeRecord {
        node: name.to_string(),
        ca,
        ce,
        instability: 0.5,
        abstractness: 0.0,
        distance,
        abstract_types: 0,
        concrete_types: 1,
        types_declared: 1,
    }
}

fn cohesion(container: &str, lcom4: Option<u32>, methods: usize) -> CohesionRecord {
    CohesionRecord {
        file: format!("src/{}.rs", container.to_lowercase()),
        lang: "rust".to_string(),
        container: container.to_string(),
        kind: "type".to_string(),
        span: (1, 20),
        methods,
        lcom4,
        scope: "file",
    }
}

fn report() -> MetricsReport {
    MetricsReport {
        schema_version: 1,
        root: "/repo".to_string(),
        stats: StatsSection {
            files_by_lang: vec![("go".into(), 2), ("rust".into(), 3)],
            unsupported_files_by_lang: vec![("typescript".into(), 4)],
            files_unreadable: 0,
            files_generated: 1,
        },
        cohesion: vec![
            cohesion("Tangled", Some(5), 9),
            cohesion("Middling", Some(2), 4),
            cohesion("Tiny", None, 1),
        ],
        graph: vec![
            GraphSection {
                lang: "go".to_string(),
                node_kind: "package_dir",
                resolver_accuracy: "precision 0.92-1.00, recall 1.00 (oracle: go list)",
                files: 2,
                edge_count: 1,
                unresolved_external: 3,
                unresolved_unknown: 0,
                propagation_cost: 0.75,
                cyclic_sccs: vec![vec!["a".into(), "b".into()]],
                nodes: vec![
                    node("cmd/serve", 0, 1, 0.5),
                    node("internal/util", 1, 0, 1.0),
                ],
            },
            GraphSection {
                lang: "rust".to_string(),
                node_kind: "file",
                resolver_accuracy: "precision ~1.00 (sampled, n=25), recall ~0.83-0.91",
                files: 3,
                edge_count: 2,
                unresolved_external: 1,
                unresolved_unknown: 2,
                propagation_cost: 0.5,
                cyclic_sccs: vec![],
                nodes: vec![
                    node("src/lib.rs", 2, 0, 0.9),
                    // No edges at either end: I is DEFINED as 0 there, so D is
                    // mechanically 1.00 — the maximum.
                    node("src/orphan.rs", 0, 0, 1.0),
                ],
            },
        ],
    }
}

#[test]
fn every_partition_states_its_node_granularity() {
    // A reader seeing `cmd/serve` must know it is a package, not a file — the
    // same ambiguity that would make WP7's layer comparison silently empty.
    let out = render_terminal(&report(), 10);
    assert!(out.contains("go"), "{out}");
    assert!(out.contains("package_dir"), "{out}");
    assert!(out.contains("file"), "{out}");
}

#[test]
fn uncovered_languages_are_named_in_the_output() {
    // Not a footnote in the JSON: a TS-heavy repo reading this report must see
    // that its TypeScript was never measured.
    let out = render_terminal(&report(), 10);
    assert!(out.contains("typescript"), "{out}");
    assert!(out.contains("4"), "{out}");
}

#[test]
fn resolver_error_bars_are_rendered_next_to_the_edge_counts() {
    // An edge count with no error bar gets read as a census. Rust's recall is
    // ~0.85 by measurement, so its Ce is a floor.
    let out = render_terminal(&report(), 10);
    assert!(out.contains("sampled, n=25"), "{out}");
}

#[test]
fn cohesion_offenders_are_ranked_worst_first() {
    let out = render_terminal(&report(), 10);
    let tangled = out.find("Tangled").expect("worst offender listed");
    let middling = out.find("Middling").expect("second offender listed");
    assert!(tangled < middling, "worst LCOM4 first:\n{out}");
}

#[test]
fn containers_with_no_defined_lcom4_are_not_ranked_as_offenders() {
    // `methods < 2` has no LCOM4 reading. Printing it in a "worst first" list
    // would present an absent measurement as a good score.
    let out = render_terminal(&report(), 10);
    assert!(!out.contains("Tiny"), "{out}");
}

#[test]
fn top_bounds_each_ranked_list() {
    let out = render_terminal(&report(), 1);
    assert!(out.contains("Tangled"), "{out}");
    assert!(
        !out.contains("Middling"),
        "top=1 shows one offender:\n{out}"
    );
}

#[test]
fn top_zero_shows_everything() {
    let out = render_terminal(&report(), 0);
    assert!(out.contains("Tangled") && out.contains("Middling"), "{out}");
}

#[test]
fn dependency_cycles_are_reported_and_their_absence_is_stated() {
    // "no cycles" must be printed, not inferred from a missing section — an
    // absent line reads as "not checked".
    let out = render_terminal(&report(), 10);
    assert!(out.contains("cycle"), "{out}");
    assert!(
        out.contains("none"),
        "the rust partition has no cycles:\n{out}"
    );
}

#[test]
fn unconnected_nodes_are_excluded_from_the_distance_ranking_and_counted() {
    // `I = Ce/(Ca+Ce)` is defined as 0 when a node has no edges, so `D = |A+I-1|`
    // collapses to 1.00 for EVERY isolated file — the maximum. Ranked naively,
    // "furthest from the main sequence" becomes a list of files nothing measured,
    // and the genuinely distant nodes fall off the bottom. Same rule as the
    // `methods < 2` cohesion case: an absent measurement is not a bad score.
    // They are counted, not hidden — an unconnected file is itself a finding.
    let out = render_terminal(&report(), 10);
    // The rust partition is the one holding the orphan.
    let ranking = out.split("coupling — rust").nth(1).unwrap();
    assert!(
        !ranking.contains("src/orphan.rs"),
        "isolated node must not be ranked as distant:\n{out}"
    );
    assert!(ranking.contains("src/lib.rs"), "{out}");
    assert!(
        out.contains("1 unconnected"),
        "the excluded node is counted:\n{out}"
    );
}

#[test]
fn a_partition_where_nothing_resolved_says_so_instead_of_ranking_nothing() {
    // Every node unconnected means the resolver found no intra-repo edges at
    // all. An empty ranking section would read as "nothing notable"; this is
    // "nothing was measured".
    let mut r = report();
    r.graph[1].nodes = vec![node("src/a.rs", 0, 0, 1.0)];
    r.graph[1].edge_count = 0;
    let out = render_terminal(&r, 10);
    assert!(out.contains("no intra-repo dependencies resolved"), "{out}");
}

#[test]
fn propagation_cost_is_not_printed_as_a_score_when_no_edges_resolved() {
    // Propagation cost includes the diagonal by convention (graph.rs), so an
    // edgeless N-node partition scores 1/N — which is 1.00 for a single file and
    // reads as "everything depends on everything". That number is the floor of
    // the definition, not a measurement of this repo.
    let mut r = report();
    r.graph[1].nodes = vec![node("src/a.rs", 0, 0, 1.0)];
    r.graph[1].edge_count = 0;
    r.graph[1].propagation_cost = 1.0;
    let out = render_terminal(&r, 10);
    let rust = out.split("coupling — rust").nth(1).unwrap();
    assert!(
        !rust.contains("propagation cost 1.00"),
        "the diagonal-only floor must not print as a score:\n{out}"
    );
    assert!(rust.contains("propagation cost n/a"), "{out}");
}

#[test]
fn a_report_with_nothing_measurable_says_so() {
    let empty = MetricsReport {
        schema_version: 1,
        root: "/repo".to_string(),
        stats: StatsSection::default(),
        cohesion: vec![],
        graph: vec![],
    };
    let out = render_terminal(&empty, 10);
    assert!(!out.trim().is_empty());
    assert!(out.contains("no supported"), "{out}");
}
