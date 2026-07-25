//! WP7 wiring: turns already-computed WP4/WP6/clone-scan output into the
//! per-partition [`LayerPair`](crate::metrics::layers::LayerPair) lists the
//! pure comparison engine (`layers.rs`) consumes. Unlike `layers.rs` itself,
//! this module freely references `resolve`, `cochange`, and `crate::report` —
//! it is the seam where WP4/WP5/WP6/the clone scan meet WP7, not the
//! deletable engine.
//!
//! **The measured hazard this module exists to close:** `Member.file` (from a
//! [`crate::report::ScanReport`]) carries whatever prefix its `ContentSource`
//! produced — `./src/frontend/c.rs` for `FsSource::new(".")` — while
//! `resolve::node_file` yields the stripped `src/frontend/c.rs`. Projecting
//! the clone layer from a raw `Member.file` therefore names every clone node
//! differently from every static/co-change node, and the three layers
//! silently agree on nothing — a result indistinguishable from a genuine
//! finding. Every projection here goes through [`resolve::node_name`] against
//! the SAME root the static layer used, never a raw path string.

use crate::lang::Lang;
use crate::metrics::cochange::CoChange;
use crate::metrics::layers::{self, Layer, LayerPair};
use crate::metrics::resolve;
use crate::report::{Group, ScanReport};
use std::collections::BTreeMap;
use std::path::Path;

/// The languages WP7 runs on: the ones with a shipped resolver
/// (`resolve::resolve`'s real arms, not the wave-2 stub). A language with no
/// resolver has no static layer to compare against, so it gets no partition
/// at all — never a comparison that is trivially "no static coupling
/// anywhere".
const RESOLVED_LANGS: [Lang; 4] = [Lang::Rust, Lang::Python, Lang::Go, Lang::C];

/// One language partition's three-layer comparison, tagged with the language
/// it belongs to (`Lang::name()`'s spelling).
#[derive(Debug, Clone, serde::Serialize)]
pub struct LayerReportSection {
    pub lang: String,
    pub comparison: layers::LayerComparison,
}

/// Build WP7's layer sections: one per [`RESOLVED_LANGS`] entry that actually
/// resolved (i.e. had files in this scan). Static comes straight from
/// `resolved`; co-change and clone are projected into each partition's native
/// node space through [`resolve::node_name`] — the SAME function that
/// produced the static layer's own node names, per-partition, never pooled
/// across languages (`docs/PLAN.md:347`).
pub fn build(
    root: &Path,
    resolved: &BTreeMap<Lang, resolve::ResolveOutput>,
    cochange: &CoChange,
    scan: &ScanReport,
    cochange_support_floor: u32,
) -> anyhow::Result<Vec<LayerReportSection>> {
    let dropped_cross_language = count_cross_language(cochange);
    let commits_covered = cochange.commits_walked;

    let mut sections = Vec::new();
    for lang in RESOLVED_LANGS {
        let Some(resolve_output) = resolved.get(&lang) else {
            continue;
        };
        let kind = resolve::node_kind(lang).as_str();
        let static_pairs = static_pairs(resolve_output);
        let cochange_pairs = project_cochange(cochange, lang, root);
        let clone_pairs = project_clone(&scan.groups, lang, root);

        let comparison = layers::compare(
            Layer {
                kind,
                pairs: &static_pairs,
            },
            Layer {
                kind,
                pairs: &cochange_pairs,
            },
            Layer {
                kind,
                pairs: &clone_pairs,
            },
            dropped_cross_language,
            commits_covered,
            cochange_support_floor,
        )?;

        sections.push(LayerReportSection {
            lang: lang.name().to_string(),
            comparison,
        });
    }
    Ok(sections)
}

/// The static layer is already native (§4.2): `resolve::resolve`'s edges are
/// root-relative at the partition's own granularity, so this is a bare
/// reshape, no projection needed.
fn static_pairs(resolved: &resolve::ResolveOutput) -> Vec<LayerPair> {
    resolved
        .edges
        .iter()
        .map(|e| LayerPair {
            a: e.from.clone(),
            b: e.to.clone(),
            weight: 1.0,
        })
        .collect()
}

/// Co-change is file-level and language-blind (WP6c): keep only pairs whose
/// BOTH files are `lang` (a pair spanning two languages is handled by
/// [`count_cross_language`], never reaching here), then name each endpoint
/// through [`resolve::node_name`] — identity for file-node languages,
/// aggregate-by-parent-package for Go, exactly like the static layer's own
/// node names. Two file-pairs that collapse to the same package pair (Go) are
/// left as two [`LayerPair`]s here; `layers::compare`'s own merge sums their
/// weight, so aggregation is not duplicated in this module.
fn project_cochange(cochange: &CoChange, lang: Lang, root: &Path) -> Vec<LayerPair> {
    cochange
        .pairs
        .iter()
        .filter(|p| {
            Lang::from_path(Path::new(&p.a)) == Some(lang)
                && Lang::from_path(Path::new(&p.b)) == Some(lang)
        })
        .map(|p| LayerPair {
            a: resolve::node_name(lang, Path::new(&p.a), root),
            b: resolve::node_name(lang, Path::new(&p.b), root),
            weight: f64::from(p.support),
        })
        .collect()
}

/// One [`LayerPair`] per distinct pair of projected node names inside a clone
/// group, weight = the group's `token_count`. Node names go through
/// [`resolve::node_name`] against `root` — see the module doc for why a raw
/// `Member.file` is a hazard, not a shortcut. Distinct node names are deduped
/// BEFORE pairing, so two members in the same file — or, for Go, the same
/// package directory — collapse to one node and contribute no self-pair
/// (D54): "members in the same file are not a pair."
fn project_clone(groups: &[Group], lang: Lang, root: &Path) -> Vec<LayerPair> {
    let mut out = Vec::new();
    for g in groups {
        let mut nodes: Vec<String> = g
            .members
            .iter()
            .filter(|m| Lang::from_path(&m.file) == Some(lang))
            .map(|m| resolve::node_name(lang, &m.file, root))
            .collect();
        nodes.sort();
        nodes.dedup();
        for i in 0..nodes.len() {
            for j in (i + 1)..nodes.len() {
                out.push(LayerPair {
                    a: nodes[i].clone(),
                    b: nodes[j].clone(),
                    weight: f64::from(g.token_count),
                });
            }
        }
    }
    out
}

/// Co-change pairs whose two files are in DIFFERENT languages: outside every
/// partition by construction (matching, and this projection, are same-
/// language only). Counted once, globally, and repeated on every partition's
/// own [`layers::LayerComparison::dropped_cross_language`] rather than split
/// among them, since a cross-language pair belongs to none of them.
fn count_cross_language(cochange: &CoChange) -> u32 {
    cochange
        .pairs
        .iter()
        .filter(|p| {
            let a = Lang::from_path(Path::new(&p.a));
            let b = Lang::from_path(Path::new(&p.b));
            matches!((a, b), (Some(a), Some(b)) if a != b)
        })
        .count() as u32
}

#[cfg(test)]
#[path = "layers_report.test.rs"]
mod layers_report_tests;
