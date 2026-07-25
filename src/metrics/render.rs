//! Terminal rendering of a [`MetricsReport`]. JSON carries everything; this
//! carries what a person reads without asking for it.
//!
//! The rendering rules that are not cosmetic:
//!
//! - **Every partition states its node granularity.** `cmd/serve` is a Go
//!   package; `src/lib.rs` is a file. A reader who cannot tell will compare the
//!   two.
//! - **Uncovered languages are printed, not footnoted.** A repo whose
//!   TypeScript nobody measured must not look measured.
//! - **Edge counts print with their resolver's error bar.** Rust resolves ~0.85
//!   of its in-repo import sites by measurement, so its Ce is a floor.
//! - **The absence of a finding is printed too** ("cycles: none"). A missing
//!   line reads as "not checked".

use crate::metrics::history::{CommitSnapshot, HistorySection};
use crate::metrics::layers::{LayerComparison, RankedPair};
use crate::metrics::layers_report::LayerReportSection;
use crate::metrics::report::{CohesionRecord, GraphSection, MetricsReport};
use std::fmt::Write;

/// Render for a terminal. `top` bounds each ranked list; `0` means all.
pub fn render_terminal(report: &MetricsReport, top: usize) -> String {
    let top = if top == 0 { usize::MAX } else { top };
    let mut out = String::new();

    let _ = writeln!(out, "reprise metrics: {}", report.root);
    let _ = writeln!(out, "  {}", coverage_line(report));

    if report.graph.is_empty() && report.cohesion.is_empty() {
        let _ = writeln!(
            out,
            "\n  no supported files found — metrics covers rust, python, go, and c"
        );
        return out;
    }

    render_cohesion(&mut out, &report.cohesion, top);
    for section in &report.graph {
        render_partition(&mut out, section, top);
    }
    if let Some(history) = &report.history {
        render_history(&mut out, history, top);
    }
    if let Some(sections) = &report.layers {
        render_layers(&mut out, sections, top);
    }
    out
}

fn coverage_line(report: &MetricsReport) -> String {
    let s = &report.stats;
    let measured = if s.files_by_lang.is_empty() {
        "none".to_string()
    } else {
        join_counts(&s.files_by_lang)
    };
    let mut line = format!("files measured: {measured}");
    // Only printed when nonzero — but never omitted when it is, because these
    // are the files the numbers below do NOT describe.
    if !s.unsupported_files_by_lang.is_empty() {
        let _ = write!(
            line,
            " | not covered by metrics: {}",
            join_counts(&s.unsupported_files_by_lang)
        );
    }
    if s.files_generated > 0 {
        let _ = write!(line, " | {} generated skipped", s.files_generated);
    }
    if s.files_unreadable > 0 {
        let _ = write!(line, " | {} unreadable", s.files_unreadable);
    }
    line
}

fn join_counts(counts: &[(String, u32)]) -> String {
    counts
        .iter()
        .map(|(name, n)| format!("{name} {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Worst LCOM4 first. Containers with no defined LCOM4 (`methods < 2`) are not
/// ranked: an absent measurement must not be rendered as a good score.
fn render_cohesion(out: &mut String, records: &[CohesionRecord], top: usize) {
    let mut ranked: Vec<&CohesionRecord> = records.iter().filter(|r| r.lcom4.is_some()).collect();
    if ranked.is_empty() {
        return;
    }
    ranked.sort_by(|a, b| {
        b.lcom4
            .cmp(&a.lcom4)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.container.cmp(&b.container))
    });
    let shown = ranked.len().min(top);
    let _ = writeln!(
        out,
        "\ncohesion — LCOM4, worst first ({shown} of {}, file-local scope):",
        ranked.len()
    );
    for r in ranked.iter().take(top) {
        let _ = writeln!(
            out,
            "  LCOM4 {}  {} {} ({} methods, lines {}-{})",
            r.lcom4.unwrap_or_default(),
            r.file,
            r.container,
            r.methods,
            r.span.0,
            r.span.1
        );
    }
}

fn render_partition(out: &mut String, section: &GraphSection, top: usize) {
    let _ = writeln!(
        out,
        "\ncoupling — {} ({} nodes, {} granularity):",
        section.lang,
        section.nodes.len(),
        section.node_kind
    );
    // Propagation cost counts the transitive-closure diagonal by convention
    // (graph.rs), so an edgeless N-node partition scores 1/N — 1.00 for a single
    // file. That is the floor of the definition, not a property of this repo,
    // and printing it as a score reads as "everything depends on everything".
    let propagation = if section.edge_count == 0 {
        "n/a (no edges resolved)".to_string()
    } else {
        format!("{:.2}", section.propagation_cost)
    };
    let _ = writeln!(
        out,
        "  {} files, {} edges, propagation cost {propagation}; unresolved: {} external, {} unknown",
        section.files, section.edge_count, section.unresolved_external, section.unresolved_unknown
    );
    let _ = writeln!(out, "  resolver accuracy: {}", section.resolver_accuracy);

    if section.cyclic_sccs.is_empty() {
        let _ = writeln!(out, "  dependency cycles: none");
    } else {
        let _ = writeln!(
            out,
            "  dependency cycles: {} ({} shown)",
            section.cyclic_sccs.len(),
            section.cyclic_sccs.len().min(top)
        );
        for scc in section.cyclic_sccs.iter().take(top) {
            let _ = writeln!(out, "    {}", scc.join(" <-> "));
        }
    }

    // A node with no edges has `I = 0` BY DEFINITION (graph.rs), so its
    // `D = |A + I - 1|` is mechanically 1.00 — the maximum. Ranking those puts
    // every isolated file at the top and pushes the genuinely distant nodes off
    // the list: an absent measurement rendered as the worst possible score,
    // exactly the failure the `methods < 2` cohesion rule avoids. They are
    // counted rather than hidden, because an unconnected file is its own finding.
    let mut ranked: Vec<_> = section.nodes.iter().filter(|n| n.ca + n.ce > 0).collect();
    let unconnected = section.nodes.len() - ranked.len();
    ranked.sort_by(|a, b| {
        b.distance
            .partial_cmp(&a.distance)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.node.cmp(&b.node))
    });
    if ranked.is_empty() {
        let _ = writeln!(
            out,
            "  no intra-repo dependencies resolved: all {} nodes unconnected",
            section.nodes.len()
        );
        return;
    }
    let _ = writeln!(
        out,
        "  furthest from the main sequence (D; {unconnected} unconnected excluded):"
    );
    for n in ranked.iter().take(top) {
        let _ = writeln!(
            out,
            "    D {:.2}  I {:.2}  A {:.2}  Ca {}  Ce {}  types {}  {}",
            n.distance, n.instability, n.abstractness, n.ca, n.ce, n.types_declared, n.node
        );
    }
}

/// `--history N`'s per-commit series. Ordered NEWEST-FIRST, matching
/// [`HistorySection`]'s own stated order — printed top to bottom in that
/// order rather than re-sorted, so a reader scanning down sees the walk move
/// backwards through time exactly as `git log` would show it.
fn render_history(out: &mut String, section: &HistorySection, top: usize) {
    let _ = writeln!(
        out,
        "\nhistory — {} commits walked ({} shown, newest first):",
        section.commits_walked,
        section.snapshots.len().min(top)
    );
    for snap in section.snapshots.iter().take(top) {
        render_snapshot(out, snap);
    }
    render_co_change(out, &section.co_change, top);
}

/// The raw file-level co-change matrix over the same window. Language-blind and
/// file-level — that is what git yields; WP7 projects it into a partition, this
/// prints it as measured.
///
/// The walked-commit count and the bulk-drop count are printed WITH the pairs,
/// never only when nonzero: a thin matrix from a shallow clone looks exactly
/// like a repo whose files genuinely do not move together, and a matrix with
/// three bulk sweeps excluded has holes a reader must know about.
fn render_co_change(out: &mut String, cc: &crate::metrics::cochange::CoChange, top: usize) {
    let _ = writeln!(
        out,
        "\nco-change — {} commits walked, {} bulk commits dropped, {} files, {} pairs \
         (support >= floor):",
        cc.commits_walked,
        cc.commits_dropped_bulk,
        cc.files_seen,
        cc.pairs.len()
    );
    if cc.pairs.is_empty() {
        return;
    }
    let mut ranked: Vec<_> = cc.pairs.iter().collect();
    ranked.sort_by(|x, y| {
        y.support
            .cmp(&x.support)
            .then_with(|| (x.a.as_str(), x.b.as_str()).cmp(&(y.a.as_str(), y.b.as_str())))
    });
    for p in ranked.iter().take(top) {
        let _ = writeln!(
            out,
            "  support {}  {:.2}/{:.2}  {} <-> {}",
            p.support, p.confidence_a_to_b, p.confidence_b_to_a, p.a, p.b
        );
    }
}

fn render_snapshot(out: &mut String, snap: &CommitSnapshot) {
    // `worst_lcom4` is `None` when every container in the commit had fewer than
    // the two methods LCOM4 requires — an absent measurement, never a
    // synthesized "0" (the same rule `render_cohesion` applies at HEAD).
    let worst = snap
        .worst_lcom4
        .map(|v| v.to_string())
        .unwrap_or_else(|| "n/a".to_string());
    let _ = writeln!(
        out,
        "  {}  containers {}  worst LCOM4 {worst}",
        snap.commit, snap.containers
    );
    for p in &snap.partitions {
        // Same diagonal-only-floor rule as the HEAD report's propagation cost:
        // an edgeless partition's cost is mechanically 1.00 by the metric's own
        // definition, not a measurement of this commit.
        let propagation = if p.edges == 0 {
            "n/a".to_string()
        } else {
            format!("{:.2}", p.propagation_cost)
        };
        let _ = writeln!(
            out,
            "    {} ({}): {} files, {} nodes, {} edges, propagation {propagation}, {} cycles",
            p.lang, p.node_kind, p.files, p.nodes, p.edges, p.cycles
        );
    }
}

/// WP7's `--layers` output: one three-layer comparison per language
/// partition. Explicitly a HYPOTHESIS (CLAUDE.md) — nothing here is a score,
/// only a count and a ranking, so there is nothing to sort partitions by
/// except the order they were built in (already language-name order,
/// `layers_report::RESOLVED_LANGS`).
fn render_layers(out: &mut String, sections: &[LayerReportSection], top: usize) {
    let _ = writeln!(
        out,
        "\nlayers — three-view coupling comparison (WP7, hypothesis, gates nothing):"
    );
    for section in sections {
        render_layer_section(out, section, top);
    }
}

fn render_layer_section(out: &mut String, section: &LayerReportSection, top: usize) {
    let cmp = &section.comparison;
    let _ = writeln!(
        out,
        "\n  {} ({} granularity), {} commits covered, {} cross-language co-change pairs dropped:",
        section.lang, cmp.node_kind, cmp.commits_covered, cmp.dropped_cross_language
    );
    render_agreement_matrix(out, cmp);
    render_candidates(
        out,
        "extraction candidates (clone/co-change coupled, statically independent)",
        &cmp.extraction_candidates,
        top,
    );
    render_candidates(
        out,
        &format!(
            // NOT "never co-changing": the co-change layer holds only pairs at
            // or above the support floor, so a pair missing from it may have
            // co-changed fewer times than that. Stating the floor keeps the
            // claim the size of the evidence behind it.
            "dependency-removal candidates (statically coupled, co-change support < {} over \
             {} commits)",
            cmp.cochange_support_floor, cmp.commits_covered
        ),
        &cmp.dependency_removal_candidates,
        top,
    );
}

/// `agreement[i][i]` is layer i's own distinct-pair count; `agreement[i][j]`
/// is the intersection size. Printed as a plain grid rather than picking a
/// "score" out of it — the matrix IS the finding, not a single number.
fn render_agreement_matrix(out: &mut String, cmp: &LayerComparison) {
    const LABELS: [&str; 3] = ["static", "cochange", "clone"];
    let _ = writeln!(
        out,
        "    agreement matrix (rows/cols: static, cochange, clone):"
    );
    for (i, label) in LABELS.iter().enumerate() {
        let row = cmp.agreement[i]
            .iter()
            .map(|n| format!("{n:>8}"))
            .collect::<Vec<_>>()
            .join(" ");
        let _ = writeln!(out, "      {label:<9}{row}");
    }
}

fn render_candidates(out: &mut String, heading: &str, candidates: &[RankedPair], top: usize) {
    if candidates.is_empty() {
        // An absent finding is stated, never omitted — the same rule
        // `render_partition`'s "dependency cycles: none" follows: a missing
        // line reads as "not checked", not as "checked, found nothing".
        let _ = writeln!(out, "    {heading}: none");
        return;
    }
    let _ = writeln!(
        out,
        "    {heading} — {} of {} shown:",
        candidates.len().min(top),
        candidates.len()
    );
    for c in candidates.iter().take(top) {
        let evidence = [
            c.static_weight.map(|w| format!("static {w:.2}")),
            c.cochange_weight.map(|w| format!("cochange {w:.2}")),
            c.clone_weight.map(|w| format!("clone {w:.2}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("  ");
        let _ = writeln!(out, "      {evidence}  {} <-> {}", c.a, c.b);
    }
}

#[cfg(test)]
#[path = "render.test.rs"]
mod render_tests;
