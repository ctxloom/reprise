//! Assembly: one pass over a [`ContentSource`], out the far side a
//! [`MetricsReport`].
//!
//! Two structural rules this module exists to enforce, both of them the kind
//! that fail silently rather than loudly:
//!
//! **One graph per language partition, at that language's native granularity.**
//! Node names come from [`resolve::node_name`], never re-derived here, and two
//! partitions' node spaces never meet. A pooled graph would be the universal-IR
//! trap (`docs/PLAN.md:347`) arriving through the report instead of the index.
//!
//! **A language without a resolver gets counted, not scored.** Wave-2 languages
//! extract to empty facts, which would render as a perfectly cohesive,
//! zero-coupling partition — a clean bill of health for code nothing looked at.
//! They appear in `unsupported_files_by_lang` and get no graph section at all.

use crate::config::Config;
use crate::lang::Lang;
use crate::metrics::cohesion;
use crate::metrics::facts::{ContainerKind, FileFacts};
use crate::metrics::graph::{Edge, Graph, NodeId, NodeMetadata};
use crate::metrics::lang as metrics_lang;
use crate::metrics::resolve::{self, node_name};
use crate::source::ContentSource;
use crate::walk;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

/// The measured accuracy of each wave-1 resolver's edge set (DECISIONS.md D58's
/// S0.1 table). Carried into the report because an edge count with no error bar
/// invites being read as ground truth: Rust in particular resolves ~0.85 of its
/// in-repo import sites (glob re-exports are deliberately not guessed), so a
/// Rust Ce is a floor, not a census.
fn resolver_accuracy(lang: Lang) -> &'static str {
    match lang {
        Lang::Go => {
            "precision 0.92-1.00 recall 1.00 single-module (gin, cobra); precision 0.99 recall \
             0.95 multi-module (etcd) — oracle: go list -test"
        }
        Lang::Python => {
            "precision 1.00, recall 1.00 (oracle: importlib path arithmetic; measured on flask, \
             click)"
        }
        Lang::C => {
            "precision 1.00 (sampled, n=100), recall 1.00 (sampled, n=78); measured on redis, curl"
        }
        Lang::Rust => {
            "intra-crate precision ~1.00 recall ~0.83-0.91 (hand-labelled, n=25; glob re-exports \
             unresolved); cross-crate precision 1.00 recall 0.94-1.00 (oracle: cargo metadata + \
             use-site enumeration) — measured on serde, ripgrep"
        }
        Lang::TypeScript | Lang::Tsx | Lang::Kotlin => "no resolver",
    }
}

/// A structural-metrics report for one tree. `schema_version` is bumped whenever
/// a consumer-visible field changes shape.
#[derive(Debug, Clone, Serialize)]
pub struct MetricsReport {
    pub schema_version: u32,
    pub root: String,
    pub stats: StatsSection,
    pub cohesion: Vec<CohesionRecord>,
    /// One section per language partition WITH a resolver, ordered by language.
    /// Never a pooled cross-language graph.
    pub graph: Vec<GraphSection>,
    /// Present only when `--history N` was requested (WP6b). `analyze`/
    /// `analyze_with` never populate this themselves — the CLI attaches it
    /// after a separate `metrics::history::walk`, because a per-commit walk is
    /// a different (and far more expensive) operation than a HEAD-only report.
    pub history: Option<crate::metrics::history::HistorySection>,
    /// Present only when `--layers` was requested (WP7): one three-layer
    /// coupling comparison per language partition with a shipped resolver.
    /// Like `history`, never populated by `analyze`/`analyze_with` themselves —
    /// the CLI attaches it after a separate co-change walk plus a full clone
    /// scan, neither of which a HEAD-only structural report pays for by
    /// default. A hypothesis feature (CLAUDE.md): its absence must never be
    /// read as "no coupling disagreements", only as "not asked for".
    pub layers: Option<Vec<crate::metrics::layers_report::LayerReportSection>>,
}

/// Coverage honesty: what was measured, and what was skipped and why. Every
/// counter here exists so an empty result can be told apart from a clean one.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StatsSection {
    /// Files whose facts were extracted, per language.
    pub files_by_lang: Vec<(String, u32)>,
    /// Files in languages metrics does not cover yet — parsed by the clone
    /// tiers, invisible to this report's numbers.
    pub unsupported_files_by_lang: Vec<(String, u32)>,
    /// Listed but not readable as UTF-8.
    pub files_unreadable: u32,
    /// Skipped by the same generated-file rule the clone scan uses
    /// (`walk::is_generated`): generated code's coupling is its generator's
    /// property, not the repo's.
    pub files_generated: u32,
}

/// One container's LCOM4 finding, addressed by file so the report can be read
/// without the facts that produced it.
#[derive(Debug, Clone, Serialize)]
pub struct CohesionRecord {
    pub file: String,
    pub lang: String,
    pub container: String,
    pub kind: String,
    /// 1-based inclusive line span.
    pub span: (u32, u32),
    pub methods: usize,
    /// `None` below two methods — LCOM4 has no reading there, and a synthesized
    /// `Some(1)` would be a number nobody measured.
    pub lcom4: Option<u32>,
    /// Always `"file"` in v1: cohesion is file-local by construction. Carried as
    /// data so the limitation is in the output, not only in the source.
    pub scope: &'static str,
}

/// One language partition's dependency graph and its Martin metrics.
#[derive(Debug, Clone, Serialize)]
pub struct GraphSection {
    pub lang: String,
    /// `"file"` or `"package_dir"` — what a node name in this section DENOTES.
    /// Stated per section because comparing a file-node layer against a
    /// package-node layer silently compares nothing.
    pub node_kind: &'static str,
    /// Measured resolver precision/recall for this language, sampling stated.
    pub resolver_accuracy: &'static str,
    pub files: u32,
    pub edge_count: u32,
    /// Imports resolved outside the scanned root (std lib, registry deps) — a
    /// scope decision, not a failure.
    pub unresolved_external: u32,
    /// Imports the resolver should have resolved and could not — its own error
    /// term. Kept separate from `unresolved_external` on purpose.
    pub unresolved_unknown: u32,
    pub propagation_cost: f64,
    /// Strongly-connected components of size > 1: the dependency cycles. A
    /// single node is trivially its own component and says nothing.
    pub cyclic_sccs: Vec<Vec<String>>,
    pub nodes: Vec<NodeRecord>,
}

/// One node's Martin metrics, plus the raw type counts behind `abstractness`.
#[derive(Debug, Clone, Serialize)]
pub struct NodeRecord {
    pub node: String,
    pub ca: u32,
    pub ce: u32,
    pub instability: f64,
    pub abstractness: f64,
    pub distance: f64,
    pub abstract_types: u32,
    pub concrete_types: u32,
    /// `abstract + concrete`. Visible because A = 0 means two different things —
    /// "declares only concrete types" and "declares no types at all" (C's normal
    /// state) — and the ratio alone cannot tell them apart.
    pub types_declared: u32,
}

/// [`analyze_full`]'s extra output alongside the [`MetricsReport`] itself:
/// each partition's resolved edges, keyed by language. WP7 (`layers_report`)
/// needs these to build the static layer of its comparison and would
/// otherwise have to re-extract and re-resolve every file a second time —
/// this just keeps what `analyze_full` already computed rather than
/// discarding it.
#[derive(Debug, Clone, Default)]
pub struct Extracted {
    pub resolved: BTreeMap<Lang, resolve::ResolveOutput>,
}

/// Extract, resolve, and measure one tree.
pub fn analyze(source: &dyn ContentSource, cfg: &Config) -> anyhow::Result<MetricsReport> {
    analyze_with(source, cfg, &mut |p, s, l| metrics_lang::extract(p, s, l))
}

/// Same pipeline, with the per-file extraction step supplied by the caller.
/// `analyze` passes the plain extractor; the WP6a facts memo
/// (`metrics::history`) passes a closure that consults a blob-OID-keyed cache
/// before falling through to it — the pipeline itself (filter → extract →
/// resolve → graph) is written once and never copied for that purpose.
pub fn analyze_with(
    source: &dyn ContentSource,
    cfg: &Config,
    extract: &mut dyn FnMut(&Path, &str, Lang) -> FileFacts,
) -> anyhow::Result<MetricsReport> {
    analyze_full(source, cfg, extract).map(|(report, _)| report)
}

/// Same pipeline as [`analyze_with`], additionally returning the per-partition
/// resolved edges ([`Extracted`]) that `build_section` computes internally and
/// would otherwise drop. Only WP7's `--layers` wiring needs the extra output;
/// every other caller uses [`analyze`]/[`analyze_with`].
pub fn analyze_full(
    source: &dyn ContentSource,
    cfg: &Config,
    extract: &mut dyn FnMut(&Path, &str, Lang) -> FileFacts,
) -> anyhow::Result<(MetricsReport, Extracted)> {
    let root = source.root();
    let mut stats = StatsSection::default();
    let mut unsupported: BTreeMap<Lang, u32> = BTreeMap::new();
    let mut by_lang: BTreeMap<Lang, Vec<FileFacts>> = BTreeMap::new();

    for (path, lang) in source.files(cfg)? {
        if !metrics_lang::is_supported(lang) {
            *unsupported.entry(lang).or_default() += 1;
            continue;
        }
        let Some(src) = source.read(&path) else {
            stats.files_unreadable += 1;
            continue;
        };
        if walk::is_generated(&src, cfg) {
            stats.files_generated += 1;
            continue;
        }
        by_lang
            .entry(lang)
            .or_default()
            .push(extract(&path, &src, lang));
    }

    stats.unsupported_files_by_lang = unsupported
        .into_iter()
        .map(|(l, n)| (l.name().to_string(), n))
        .collect();
    stats.files_by_lang = by_lang
        .iter()
        .map(|(l, f)| (l.name().to_string(), f.len() as u32))
        .collect();

    let cohesion = cohesion_records(&by_lang, root);
    let mut resolved = BTreeMap::new();
    let graph = by_lang
        .iter()
        .map(|(lang, facts)| {
            let (section, edges) = build_section(*lang, facts, root);
            resolved.insert(*lang, edges);
            section
        })
        .collect();

    let report = MetricsReport {
        schema_version: 1,
        root: root.to_string_lossy().into_owned(),
        stats,
        cohesion,
        graph,
        history: None,
        layers: None,
    };
    Ok((report, Extracted { resolved }))
}

fn cohesion_records(
    by_lang: &BTreeMap<Lang, Vec<FileFacts>>,
    root: &std::path::Path,
) -> Vec<CohesionRecord> {
    let mut out = Vec::new();
    for (lang, files) in by_lang {
        for file in files {
            let name = resolve::node_file(&file.file, root);
            for container in &file.containers {
                let finding = cohesion::analyze(container);
                out.push(CohesionRecord {
                    file: name.clone(),
                    lang: lang.name().to_string(),
                    container: finding.container,
                    kind: match finding.kind {
                        ContainerKind::Type => "type".to_string(),
                        ContainerKind::FileModule => "file_module".to_string(),
                    },
                    span: finding.span,
                    methods: finding.methods,
                    lcom4: finding.lcom4,
                    scope: finding.scope,
                });
            }
        }
    }
    out
}

/// Build one partition's graph, returning both the [`GraphSection`] and the
/// raw [`resolve::ResolveOutput`] that produced it — `analyze_full` keeps the
/// latter for WP7's static layer rather than re-resolving. Node ids are
/// assigned over the SORTED name set (the partition's files, union'd with
/// every edge endpoint), so both the ids and the report's node order are a
/// function of the tree alone — not of hash-map iteration order. A report
/// that reshuffles run to run cannot be diffed across commits, which is
/// exactly what WP6's series needs of it.
fn build_section(
    lang: Lang,
    facts: &[FileFacts],
    root: &std::path::Path,
) -> (GraphSection, resolve::ResolveOutput) {
    let resolved = resolve::resolve(lang, facts, root);

    let mut names: Vec<String> = facts
        .iter()
        .map(|f| node_name(lang, &f.file, root))
        .collect();
    for edge in &resolved.edges {
        names.push(edge.from.clone());
        names.push(edge.to.clone());
    }
    names.sort_unstable();
    names.dedup();
    let id_of: BTreeMap<&str, NodeId> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), NodeId(i as u32)))
        .collect();

    // Type counts aggregate to the NODE, which for Go means summing every file
    // in a package directory.
    let mut metadata: BTreeMap<NodeId, NodeMetadata> = BTreeMap::new();
    for f in facts {
        let id = id_of[node_name(lang, &f.file, root).as_str()];
        let entry = metadata.entry(id).or_default();
        entry.abstract_types += f.abstract_types;
        entry.concrete_types += f.concrete_types;
    }

    let edges: Vec<Edge> = resolved
        .edges
        .iter()
        .map(|e| Edge {
            from: id_of[e.from.as_str()],
            to: id_of[e.to.as_str()],
        })
        .collect();
    let edge_count = edges.len() as u32;

    let graph = Graph::new(
        (0..names.len() as u32).map(NodeId).collect(),
        edges,
        metadata.iter().map(|(k, v)| (*k, *v)).collect(),
    );

    let name_of = |id: NodeId| names[id.0 as usize].clone();
    let nodes = graph
        .martin_metrics()
        .into_iter()
        .map(|m| {
            let meta = metadata.get(&m.node).copied().unwrap_or_default();
            NodeRecord {
                node: name_of(m.node),
                ca: m.ca,
                ce: m.ce,
                instability: m.instability,
                abstractness: m.abstractness,
                distance: m.distance,
                abstract_types: meta.abstract_types,
                concrete_types: meta.concrete_types,
                types_declared: meta.abstract_types + meta.concrete_types,
            }
        })
        .collect();

    // No size filter here: `Graph::sccs` already reports only components of two
    // or more, because a single node is trivially its own component and says
    // nothing. Re-filtering would be a second copy of that invariant, free to
    // drift from the one that actually decides.
    let cyclic_sccs = graph
        .sccs()
        .into_iter()
        .map(|c| c.into_iter().map(name_of).collect())
        .collect();

    let section = GraphSection {
        lang: lang.name().to_string(),
        node_kind: resolve::node_kind(lang).as_str(),
        resolver_accuracy: resolver_accuracy(lang),
        files: facts.len() as u32,
        edge_count,
        unresolved_external: resolved.unresolved_external,
        unresolved_unknown: resolved.unresolved_unknown,
        propagation_cost: graph.propagation_cost(),
        cyclic_sccs,
        nodes,
    };
    (section, resolved)
}

#[cfg(test)]
#[path = "report.test.rs"]
mod report_tests;
