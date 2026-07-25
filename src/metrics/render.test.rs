use super::*;
use crate::metrics::history::{CommitSnapshot, HistorySection, PartitionPoint};
use crate::metrics::layers::{LayerComparison, RankedPair};
use crate::metrics::layers_report::LayerReportSection;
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
        history: None,
        layers: None,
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

/// Two-commit history: the child (higher edge count) then its parent
/// (no edges resolved — the n/a-not-a-score rule applies here too).
fn history_section() -> HistorySection {
    HistorySection {
        commits_walked: 2,
        co_change: crate::metrics::cochange::CoChange::default(),
        snapshots: vec![
            CommitSnapshot {
                commit: "cccccccccccccccccccccccccccccccccccccccc".to_string(),
                partitions: vec![PartitionPoint {
                    lang: "rust".to_string(),
                    node_kind: "file",
                    files: 3,
                    nodes: 3,
                    edges: 2,
                    propagation_cost: 0.67,
                    cycles: 0,
                }],
                containers: 2,
                worst_lcom4: Some(3),
            },
            CommitSnapshot {
                commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                partitions: vec![PartitionPoint {
                    lang: "rust".to_string(),
                    node_kind: "file",
                    files: 3,
                    nodes: 3,
                    edges: 0,
                    propagation_cost: 1.0,
                    cycles: 0,
                }],
                containers: 2,
                worst_lcom4: None,
            },
        ],
    }
}

#[test]
fn history_absent_by_default_prints_nothing() {
    // `--history` is off by default (WP-CFG); a report nobody asked a series
    // from must not grow a heading with nothing under it.
    let out = render_terminal(&report(), 10);
    assert!(!out.contains("history"), "{out}");
}

#[test]
fn history_section_renders_one_line_per_commit_newest_first() {
    let mut r = report();
    r.history = Some(history_section());
    let out = render_terminal(&r, 10);
    let history = out
        .split("history")
        .nth(1)
        .expect("history section present");
    let child_at = history
        .find("cccccccccccccccccccccccccccccccccccccccc")
        .expect("child commit shown");
    let parent_at = history
        .find("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        .expect("parent commit shown");
    assert!(child_at < parent_at, "newest-first order:\n{out}");
}

#[test]
fn history_partition_with_no_edges_prints_propagation_as_na() {
    let mut r = report();
    r.history = Some(history_section());
    let out = render_terminal(&r, 10);
    // The parent snapshot resolved zero edges — its diagonal-only propagation
    // cost of 1.00 must not print as a score, same rule as the HEAD-only report.
    assert!(
        out.contains("propagation n/a"),
        "an edgeless snapshot must not print a propagation score:\n{out}"
    );
}

#[test]
fn history_missing_lcom4_prints_na_not_zero() {
    let mut r = report();
    r.history = Some(history_section());
    let out = render_terminal(&r, 10);
    assert!(
        out.contains("worst LCOM4 n/a"),
        "a commit with no defined LCOM4 must not render as a good score:\n{out}"
    );
}

#[test]
fn a_report_with_nothing_measurable_says_so() {
    let empty = MetricsReport {
        schema_version: 1,
        root: "/repo".to_string(),
        stats: StatsSection::default(),
        cohesion: vec![],
        graph: vec![],
        history: None,
        layers: None,
    };
    let out = render_terminal(&empty, 10);
    assert!(!out.trim().is_empty());
    assert!(out.contains("no supported"), "{out}");
}

fn co_change_with_pairs() -> crate::metrics::cochange::CoChange {
    use crate::metrics::cochange::{CoChange, CoChangePair};
    CoChange {
        pairs: vec![
            CoChangePair {
                a: "src/a.rs".into(),
                b: "src/b.rs".into(),
                support: 7,
                confidence_a_to_b: 0.7,
                confidence_b_to_a: 0.5,
            },
            CoChangePair {
                a: "src/c.rs".into(),
                b: "src/d.rs".into(),
                support: 2,
                confidence_a_to_b: 0.2,
                confidence_b_to_a: 0.4,
            },
        ],
        commits_walked: 20,
        commits_dropped_bulk: 3,
        files_seen: 9,
    }
}

#[test]
fn co_change_pairs_are_ranked_by_support_and_the_bulk_drops_are_visible() {
    // A dropped bulk commit is a hole in the matrix. If the count is not
    // rendered, a thin result reads as "these files just don't move together"
    // rather than "three sweeps were excluded".
    let mut r = report();
    let mut h = history_section();
    h.co_change = co_change_with_pairs();
    r.history = Some(h);
    let out = render_terminal(&r, 10);
    let strongest = out.find("src/a.rs").expect("strongest pair listed");
    let weaker = out.find("src/c.rs").expect("weaker pair listed");
    assert!(strongest < weaker, "ranked by support:\n{out}");
    assert!(out.contains("3"), "bulk drops counted:\n{out}");
    assert!(out.contains("co-change"), "{out}");
}

#[test]
fn an_empty_co_change_matrix_reports_the_walked_count_rather_than_nothing() {
    // A shallow clone yields a near-empty matrix that LOOKS like a real answer.
    // Only the walked count tells "nothing co-changed" from "nothing walked".
    let mut r = report();
    let mut h = history_section();
    h.co_change = crate::metrics::cochange::CoChange {
        commits_walked: 1,
        ..Default::default()
    };
    r.history = Some(h);
    let out = render_terminal(&r, 10);
    assert!(out.contains("co-change"), "{out}");
    assert!(
        out.contains("1 commit"),
        "the walked count must be stated even with no pairs:\n{out}"
    );
}

fn layers_section() -> Vec<LayerReportSection> {
    vec![LayerReportSection {
        lang: "rust".to_string(),
        comparison: LayerComparison {
            node_kind: "file",
            agreement: [[3, 1, 2], [1, 5, 0], [2, 0, 4]],
            extraction_candidates: vec![RankedPair {
                a: "src/a.rs".to_string(),
                b: "src/b.rs".to_string(),
                static_weight: None,
                cochange_weight: Some(4.0),
                clone_weight: Some(12.0),
            }],
            dependency_removal_candidates: vec![RankedPair {
                a: "src/c.rs".to_string(),
                b: "src/d.rs".to_string(),
                static_weight: Some(1.0),
                cochange_weight: None,
                clone_weight: None,
            }],
            dropped_cross_language: 6,
            commits_covered: 200,
            cochange_support_floor: 2,
        },
    }]
}

#[test]
fn layers_absent_by_default_prints_nothing() {
    // `--layers` is off by default (WP7 is a hypothesis, never a build gate);
    // a report nobody asked a comparison from must not grow a heading with
    // nothing under it.
    let out = render_terminal(&report(), 10);
    assert!(!out.contains("layers"), "{out}");
}

#[test]
fn layers_section_states_its_partition_granularity_and_commit_window() {
    let mut r = report();
    r.layers = Some(layers_section());
    let out = render_terminal(&r, 10);
    assert!(out.contains("rust"), "{out}");
    assert!(out.contains("file"), "{out}");
    assert!(
        out.contains("200"),
        "the co-change window (commits_covered) must be visible:\n{out}"
    );
    assert!(
        out.contains('6'),
        "the dropped-cross-language count must be visible:\n{out}"
    );
}

#[test]
fn layers_agreement_matrix_prints_every_cell() {
    let mut r = report();
    r.layers = Some(layers_section());
    let out = render_terminal(&r, 10);
    for n in ["3", "1", "2", "5", "0", "4"] {
        assert!(out.contains(n), "matrix cell {n} missing:\n{out}");
    }
}

#[test]
fn extraction_and_dependency_removal_candidates_are_both_named_and_ranked() {
    let mut r = report();
    r.layers = Some(layers_section());
    let out = render_terminal(&r, 10);
    assert!(out.contains("src/a.rs"), "{out}");
    assert!(out.contains("src/b.rs"), "{out}");
    assert!(out.contains("src/c.rs"), "{out}");
    assert!(out.contains("src/d.rs"), "{out}");
    assert!(out.contains("extraction"), "{out}");
    assert!(
        out.contains("dependency") || out.contains("removal"),
        "{out}"
    );
}

#[test]
fn a_partition_with_no_candidates_says_none_rather_than_omitting_the_line() {
    let mut r = report();
    r.layers = Some(vec![LayerReportSection {
        lang: "go".to_string(),
        comparison: LayerComparison {
            node_kind: "package_dir",
            agreement: [[0; 3]; 3],
            extraction_candidates: vec![],
            dependency_removal_candidates: vec![],
            dropped_cross_language: 0,
            commits_covered: 50,
            cochange_support_floor: 2,
        },
    }]);
    let out = render_terminal(&r, 10);
    let section = out.split("layers").nth(1).expect("layers section present");
    assert!(
        section.contains("none"),
        "an absent finding must be stated, not omitted:\n{out}"
    );
}

#[test]
fn the_absent_co_change_layer_is_described_as_a_support_floor_not_as_never() {
    // The co-change layer contains only pairs at or above
    // `cochange_min_support`, so a pair absent from it may have co-changed
    // ONCE — "never co-changing over >= N commits" claims evidence of absence
    // that was never gathered. A reader deleting a dependency on that basis is
    // acting on a stronger statement than the data supports. The floor itself
    // must be visible, since it is what the claim actually rests on.
    let mut r = report();
    r.layers = Some(layers_section());
    let out = render_terminal(&r, 10);
    assert!(
        !out.contains("never co-changing"),
        "must not claim evidence of absence:\n{out}"
    );
    assert!(
        out.contains("support"),
        "the support floor the claim rests on must be stated:\n{out}"
    );
}
