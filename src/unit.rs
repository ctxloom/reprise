//! Comparison units (spec §5.1): every function-like node, normalized,
//! folded (P4), and fingerprinted. Phase 3 adds inline-expanded variants
//! (spec §5.4): a unit fingerprints at most twice — plain plus one
//! fully-inlined variant (spec §12 cap) — and variants are tagged so the
//! matching tiers can label findings `inline-assisted`.

use crate::config::{Config, Normalizer};
use crate::fingerprint;
use crate::fold::{self, RepeatFinding};
use crate::lang::Lang;
use crate::normalize::{self, RawUnit};
use crate::tree::{Label, NormNode};
use std::path::{Path, PathBuf};

/// Tag on an inline-expanded variant unit (spec §5.4).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VariantTag {
    /// Index of the plain unit this variant derives from.
    pub base: usize,
    /// Callee names expanded, in expansion order (the inline chain).
    pub chain: Vec<String>,
    /// Exact fingerprints of the plain units whose bodies were inlined —
    /// the D3 tautology filter's minimum viable rule keys on these.
    pub expanded_fps: Vec<u128>,
    /// True when a mutual-recursion SCC partner was expanded (spec §5.4).
    pub scc: bool,
    /// Distinct caller-own nodes in the variant tree (`NormNode::distinct_own_tokens`):
    /// everything NOT spliced from a callee. The exact inline tier's caller-own measure.
    pub own_tokens: u32,
}

/// A unit's canonical tree across the memory gate's two residency states
/// (memory architecture P1/P3). Under the gate every tree is `Resident` —
/// today's behavior, zero new work. Over the gate `scan()` spills trees to the
/// scan-scoped content-addressed pack ([`crate::pack::Pack`]) and keeps only
/// the exact-content key; near-tier verify (the one pair-of-trees consumer)
/// materializes through the pack's LRU.
///
/// Everything OUTSIDE `scan()`'s gated pipeline — extraction, the D19 cache,
/// `corpus_units` consumers (reprise-mcp, the frozen-index builder), tests —
/// only ever sees `Resident`: spilling happens strictly after `corpus_units`
/// returns, and `cache::store` runs strictly before it. That invariant is what
/// makes the serialize shim below sound (and [`UnitWire`] always deserializes
/// to `Resident`).
/// A unit's canonical tree across the memory gate's two residency states — the
/// generic [`crate::store::Slot`] at `NormNode`. The alias is the whole point:
/// residency is not a tree-specific question, and `raw_trees` (the LARGER half of
/// the tree mass, at 38% of extraction's peak) can now ride the same store.
pub type TreeSlot = crate::store::Slot<NormNode>;

/// A materialized tree: a borrow (resident) or a shared LRU handle (spilled).
/// `Deref`s to `NormNode` either way, so `anti_unify`'s call sites are
/// residency-agnostic.
pub type TreeRef<'a> = crate::store::Ref<'a, NormNode>;

impl TreeSlot {
    /// The tree, wherever it lives. Retained as an inherent name because 35 call
    /// sites across seven files read trees this way; it forwards to the generic
    /// [`crate::store::Slot::get`].
    #[track_caller]
    pub fn materialize<'a>(&'a self, pack: Option<&crate::pack::Pack<NormNode>>) -> TreeRef<'a> {
        self.get(pack)
    }
}

/// No `Serialize` derive (interning-id-conversion WP: `NormNode`'s `Label::
/// External`/`LitKept` ids can't resolve to strings without the scan's
/// `LabelInterner`, which a context-free derive can't reach) — go through
/// [`Unit::to_wire`] for the write side, [`UnitWire::into_real`] for the read
/// side. `Unit` reaches the wire only via the D19 cache, which stores strictly
/// pre-spill units, so `Resident` is the only encodable state (`to_wire` panics
/// on `Spilled`, matching the prior `tree_slot_wire` shim's behavior).
#[derive(Debug, Clone)]
pub struct Unit {
    pub file: PathBuf,
    pub lang: Lang,
    pub name: String,
    pub byte_span: (u32, u32),
    pub line_span: (u32, u32),
    pub token_count: u32,
    pub parse_degraded: bool,
    /// Production, test body or test support (spec §5.1; [`crate::testrole`]).
    pub role: crate::testrole::UnitRole,
    /// `reprise:accept-drift` pragma (D41, D71): `check`'s inconsistent-update
    /// and `new`/`worsened` gates on this unit report as info instead of failing.
    pub accept_drift: bool,
    pub fingerprint: u128,
    /// The canonical tree (resident, or spilled to the scan pack over the
    /// memory gate). On the D19 wire this is a bare `NormNode`, unchanged.
    pub tree: TreeSlot,
    /// Some for inline-expanded variants; None for plain units.
    pub variant: Option<VariantTag>,
}

impl Unit {
    /// See [`crate::tree::NormNode::to_wire`]. Panics if `tree` was spilled — a
    /// spilled tree reaching the cache wire is a pipeline-ordering bug (units are
    /// cached strictly pre-spill; see the type doc).
    pub fn to_wire(&self, label_interner: &crate::intern::LabelInterner) -> UnitWire {
        let tree = self
            .tree
            .resident()
            .expect("a spilled tree reached the cache wire — units are cached strictly pre-spill")
            .to_wire(label_interner);
        UnitWire {
            file: self.file.clone(),
            lang: self.lang,
            name: self.name.clone(),
            byte_span: self.byte_span,
            line_span: self.line_span,
            token_count: self.token_count,
            parse_degraded: self.parse_degraded,
            role: self.role,
            accept_drift: self.accept_drift,
            fingerprint: self.fingerprint,
            tree,
            variant: self.variant.clone(),
        }
    }
}

/// Wire mirror of [`Unit`] — see [`crate::tree::NormNodeWire`]. `Serialize`
/// (write, via [`Unit::to_wire`]) and `Deserialize` (read, via
/// [`Self::into_real`]) both go through this one shape.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct UnitWire {
    pub file: PathBuf,
    pub lang: Lang,
    pub name: String,
    pub byte_span: (u32, u32),
    pub line_span: (u32, u32),
    pub token_count: u32,
    pub parse_degraded: bool,
    /// Production, test body or test support (spec §5.1; [`crate::testrole`]).
    pub role: crate::testrole::UnitRole,
    pub accept_drift: bool,
    pub fingerprint: u128,
    pub tree: crate::tree::NormNodeWire,
    pub variant: Option<VariantTag>,
}

impl UnitWire {
    pub fn into_real(self, label_interner: &std::sync::Arc<crate::intern::LabelInterner>) -> Unit {
        Unit {
            file: self.file,
            lang: self.lang,
            name: self.name,
            byte_span: self.byte_span,
            line_span: self.line_span,
            token_count: self.token_count,
            parse_degraded: self.parse_degraded,
            role: self.role,
            accept_drift: self.accept_drift,
            fingerprint: self.fingerprint,
            tree: TreeSlot::Resident(self.tree.into_real(label_interner)),
            variant: self.variant,
        }
    }
}

/// Internal duplication inside one unit (spec §5.3 direct finding).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct InternalRepeat {
    pub file: PathBuf,
    pub lang: Lang,
    pub unit_name: String,
    pub line_span: (u32, u32),
    pub count: u32,
    pub template_tokens: u32,
    /// Baseline identity (spec §2): (unit fingerprint, run template hash).
    pub unit_fp: u128,
    pub template_hash: u128,
    /// Sibling nodes per repetition.
    pub period: u32,
    /// What varies across the run's reps: literal values only, or local bindings too
    /// (the report gate's literal-table test, D73).
    pub dominance: crate::litdom::LiteralDominance,
}

/// One file's extraction, keeping the raw (pre-pass) trees alive for the
/// inliner's definition table (spec §5.4: the table is built from raw trees
/// so recursion lowering can fire on SCC-expanded variants).
///
/// No `Serialize` derive — see [`Unit`]'s doc comment; go through
/// [`FileUnits::to_wire`] for the write side, [`FileUnitsWire::into_real`] for the
/// read side (`cache::load`/`cache::store`), re-interning/resolving `Label` text
/// against the current scan's `LabelInterner`.
pub struct FileUnits {
    pub units: Vec<Unit>,
    pub repeats: Vec<InternalRepeat>,
    /// Raw trees, index-aligned with `units`.
    pub raw_trees: Vec<NormNode>,
    /// Units suppressed by the `reprise:ignore` pragma (spec §2, §12: the
    /// count must be visible so suppression can't silently accumulate).
    pub suppressed: usize,
}

impl FileUnits {
    /// See [`Unit::to_wire`].
    pub fn to_wire(&self, label_interner: &crate::intern::LabelInterner) -> FileUnitsWire {
        FileUnitsWire {
            units: self
                .units
                .iter()
                .map(|u| u.to_wire(label_interner))
                .collect(),
            repeats: self.repeats.clone(),
            raw_trees: self
                .raw_trees
                .iter()
                .map(|t| t.to_wire(label_interner))
                .collect(),
            suppressed: self.suppressed,
        }
    }
}

/// Wire mirror of [`FileUnits`] — see [`crate::tree::NormNodeWire`]. `Serialize`
/// (write) and `Deserialize` (read) both go through this one shape.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct FileUnitsWire {
    pub units: Vec<UnitWire>,
    pub repeats: Vec<InternalRepeat>,
    pub raw_trees: Vec<crate::tree::NormNodeWire>,
    pub suppressed: usize,
}

impl FileUnitsWire {
    pub fn into_real(
        self,
        label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
    ) -> FileUnits {
        FileUnits {
            units: self
                .units
                .into_iter()
                .map(|u| u.into_real(label_interner))
                .collect(),
            repeats: self.repeats,
            raw_trees: self
                .raw_trees
                .into_iter()
                .map(|t| t.into_real(label_interner))
                .collect(),
            suppressed: self.suppressed,
        }
    }
}

/// Unit pragmas (spec §2 + D41): a comment containing a marker on the unit's
/// first line or the line above it. Substring match — see DECISIONS.md D21.
/// Single-line attributes / decorators / annotations between the pragma and
/// the `fn`/`def` line are skipped when scanning upward (multi-line attribute
/// arguments remain unhandled).
///
/// - `reprise:ignore` — suppress the unit from ALL tiers.
/// - `reprise:accept-drift` — the unit stays fully covered, but the `check`
///   gates no longer FAIL on it (they report as info): inconsistent-update on a
///   one-sided edit, and the `new`/`worsened` duplication gates. The reviewed,
///   source-located, D40-compatible way to accept deliberate duplication and
///   divergence, where `reprise:ignore` accepts it by going blind to it.
fn pragma_line(lines: &[&str], first_line: u32) -> Option<u32> {
    let has_pragma = |ln: u32| {
        ln >= 1
            && lines
                .get(ln as usize - 1)
                .is_some_and(|l| l.contains("reprise:ignore") || l.contains("reprise:accept-drift"))
    };
    if has_pragma(first_line) {
        return Some(first_line);
    }
    let mut ln = first_line.saturating_sub(1);
    while ln >= 1 {
        let text = lines
            .get(ln as usize - 1)
            .map(|l| l.trim_start())
            .unwrap_or("");
        // Rust `#[...]`; Python/TypeScript decorators and Kotlin annotations `@...`.
        if text.starts_with("#[") || text.starts_with('@') {
            ln -= 1;
            continue;
        }
        return has_pragma(ln).then_some(ln);
    }
    None
}

fn is_suppressed(lines: &[&str], first_line: u32) -> bool {
    pragma_line(lines, first_line)
        .is_some_and(|ln| lines[ln as usize - 1].contains("reprise:ignore"))
}

fn accepts_drift(lines: &[&str], first_line: u32) -> bool {
    pragma_line(lines, first_line)
        .is_some_and(|ln| lines[ln as usize - 1].contains("reprise:accept-drift"))
}

pub fn extract_file_units_keep_raw(
    path: &Path,
    src: &str,
    lang: Lang,
    cfg: &Config,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> FileUnits {
    // Normalizer selector (non-boolean, plugin-extensible — D-IR-3): the "ir" plugin
    // lowers directly to the canonical IR (D-IR-1a) and skips the historical passes.
    // A language without an IR frontend yet (TS, Kotlin) falls back to the historical
    // normalizer so those files still scan (per-language capability gate, §9 P2).
    if cfg.normalize.normalizer == Normalizer::Ir && crate::frontend::has_ir_frontend(lang) {
        return extract_ir_file_units(path, src, lang, cfg, label_interner);
    }
    // `normalizer = "historical"` (or an IR-frontend-less language under `"ir"`, which also
    // falls to this branch) is about to call `lang.profile()` below (via `pass_and_fold`). C
    // has no historical `LanguageProfile` (WP-K1a: IR-frontend-only, CLAUDE.md — the
    // historical per-grammar layer is retired for new languages), so fail loudly here with an
    // actionable message rather than let `profile()` panic deep in the pipeline. The primary
    // production entry point (`corpus_units` in `src/lib.rs`) already checks this earlier and
    // returns a clean `anyhow` error before any file reaches this function; this assert is the
    // belt-and-suspenders guard for the lower-level extraction APIs (`extract_file_units`,
    // `units_from_source`) that bypass `corpus_units`.
    assert!(
        lang.has_historical_profile(),
        "reprise: `normalizer = \"historical\"` does not support {lang:?} ({}) — C is \
         IR-frontend-only; select `normalizer = \"ir\"` (the default) or exclude these files \
         from the scan",
        path.display(),
    );
    let mut out = FileUnits {
        units: Vec::new(),
        repeats: Vec::new(),
        raw_trees: Vec::new(),
        suppressed: 0,
    };
    let lines: Vec<&str> = src.lines().collect();
    for mut raw in normalize::extract_raw_units(src, lang, path) {
        if is_suppressed(&lines, raw.line_span.0) {
            out.suppressed += 1;
            continue;
        }
        let accept_drift = accepts_drift(&lines, raw.line_span.0);
        let raw_tree =
            std::mem::replace(&mut raw.tree, NormNode::new("", None, (0, 0), Vec::new()));
        let (tree, found) = pass_and_fold(raw_tree.clone(), lang, cfg, label_interner);
        let unit = unit_from_tree(path, lang, &raw, tree, accept_drift, label_interner);
        out.repeats.extend(repeat_findings(
            found,
            path,
            src,
            lang,
            &raw.name,
            unit.fingerprint,
            cfg.thresholds.min_seq_tokens,
        ));
        out.units.push(unit);
        out.raw_trees.push(raw_tree);
    }
    out
}

/// An [`InternalRepeat`] for every fold finding whose duplicated mass clears the
/// sequence floor (`template_tokens * count >= min_seq_tokens`) — the report gate both
/// extraction paths share.
fn repeat_findings(
    found: Vec<fold::RepeatFinding>,
    path: &Path,
    src: &str,
    lang: Lang,
    unit_name: &str,
    unit_fp: u128,
    min_seq_tokens: u32,
) -> Vec<InternalRepeat> {
    let mut repeats = Vec::new();
    for f in found {
        if f.template_tokens * f.count >= min_seq_tokens {
            repeats.push(InternalRepeat {
                file: path.to_path_buf(),
                lang,
                unit_name: unit_name.to_string(),
                line_span: (
                    byte_to_line(src, f.byte_span.0),
                    byte_to_line(src, f.byte_span.1),
                ),
                count: f.count,
                template_tokens: f.template_tokens,
                unit_fp,
                template_hash: f.template_hash,
                period: f.period,
                dominance: crate::litdom::LiteralDominance {
                    census: f.census,
                    varying_literals: crate::litdom::varying_from_spans(&f.rep_lit_spans, src)
                        .unwrap_or(0),
                    varies_beyond_literals: f.locals_vary,
                },
            });
        }
    }
    repeats
}

/// The IR-normalizer extraction path (D-IR-1a): each function is lowered directly to
/// canonical IR, sibling-run folded (spec §5.3 / D30, on the canonical kinds via
/// [`crate::ir::FoldRules`]), fingerprinted, and flowed through the same matching back
/// half as the historical path. (Inline variants remain deferred — back-half, §3.)
fn extract_ir_file_units(
    path: &Path,
    src: &str,
    lang: Lang,
    cfg: &Config,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> FileUnits {
    let mut out = FileUnits {
        units: Vec::new(),
        repeats: Vec::new(),
        raw_trees: Vec::new(),
        suppressed: 0,
    };
    let lines: Vec<&str> = src.lines().collect();
    for u in crate::frontend::extract_ir_units(src, lang, path, label_interner) {
        if is_suppressed(&lines, u.line_span.0) {
            out.suppressed += 1;
            continue;
        }
        let accept_drift = accepts_drift(&lines, u.line_span.0);
        // Fold repeat runs (mutates the tree → must precede the fingerprint, like the
        // historical path) and collect the internal-repeat findings.
        let mut found = Vec::new();
        let tree = fold::fold_repeats_with(
            u.tree,
            &crate::ir::FoldRules,
            cfg.thresholds.fold_min_repeats as usize,
            &mut found,
            label_interner,
        );
        let fingerprint = fingerprint::merkle(&tree, label_interner);
        let token_count = tree.token_count();
        out.repeats.extend(repeat_findings(
            found,
            path,
            src,
            lang,
            &u.name,
            fingerprint,
            cfg.thresholds.min_seq_tokens,
        ));
        // Retain the pre-abstraction lowered tree (not the canonical `tree`): the
        // inline phase (spec §5.4) splices callee bodies by name and re-runs the
        // passes on the result, exactly as the historical path keeps pre-`apply_passes`
        // raw trees. (Historical raw trees hold the same pre-normalization form.)
        out.raw_trees.push(u.raw);
        out.units.push(Unit {
            file: path.to_path_buf(),
            lang,
            name: u.name,
            byte_span: u.byte_span,
            line_span: u.line_span,
            token_count,
            parse_degraded: u.parse_degraded,
            role: u.role,
            accept_drift,
            fingerprint,
            tree: TreeSlot::Resident(tree),
            variant: None,
        });
    }
    out
}

/// Public convenience entry point (bypasses `corpus_units`'s per-scan interner
/// plumbing — kept a stable, unchanged public signature per the interning WP's
/// escalation rule: `reprise-mcp` and many tests call this directly). Constructs its
/// own throwaway, single-call-scoped `LabelInterner` — a degenerate one-call "scan",
/// consistent with the per-scan scoping used everywhere else.
pub fn extract_file_units(
    path: &Path,
    src: &str,
    lang: Lang,
    cfg: &Config,
) -> (Vec<Unit>, Vec<InternalRepeat>) {
    let label_interner = crate::intern::LabelInterner::new();
    let f = extract_file_units_keep_raw(path, src, lang, cfg, &label_interner);
    (f.units, f.repeats)
}

/// Like [`extract_file_units`], but against a CALLER-SUPPLIED interner —
/// required whenever the returned units' trees will be compared (fingerprint
/// equality, [`crate::au::anti_unify`], sexpr equality, anything reading
/// `Label::External`/`LitKept`) against units from a DIFFERENT
/// `extract_file_units`-family call. Post interning-id-conversion, an `LSym` is
/// a bare per-scan id (not a self-contained, content-comparable handle): two
/// independently-scoped throwaway interners (as plain [`extract_file_units`]
/// each mints) can assign colliding-but-unrelated ids to unrelated text, so
/// comparing labels across them is a real bug, not just imprecision.
/// `extract_file_units`/`units_from_source` themselves stay signature-stable
/// (single-tree callers, e.g. `reprise-mcp`, are the common case and are
/// unaffected either way).
pub fn extract_file_units_with_interner(
    path: &Path,
    src: &str,
    lang: Lang,
    cfg: &Config,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> (Vec<Unit>, Vec<InternalRepeat>) {
    let f = extract_file_units_keep_raw(path, src, lang, cfg, label_interner);
    (f.units, f.repeats)
}

fn pass_and_fold(
    tree: NormNode,
    lang: Lang,
    cfg: &Config,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> (NormNode, Vec<RepeatFinding>) {
    let tree = normalize::apply_passes(tree, lang, cfg, label_interner);
    let mut found: Vec<RepeatFinding> = Vec::new();
    let tree = fold::fold_repeats(
        tree,
        lang.profile(),
        cfg.thresholds.fold_min_repeats as usize,
        &mut found,
        label_interner,
    );
    (tree, found)
}

/// Whether extraction for `lang` used the IR normalizer (else the historical path,
/// including the TS/Kotlin fallback under `normalizer = "ir"`, §9 P2).
pub(crate) fn is_ir(lang: Lang, cfg: &Config) -> bool {
    cfg.normalize.normalizer == Normalizer::Ir && crate::frontend::has_ir_frontend(lang)
}

/// The IR analog of [`pass_and_fold`] for a spliced inline variant: re-run recursion
/// lowering (an inlined mutual-recursion partner is now direct self-recursion — spec
/// §5.4), then the canonical IR passes and the IR sibling-run fold.
fn ir_pass_and_fold(
    expanded: NormNode,
    root_name: &str,
    lang: Lang,
    cfg: &Config,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> (NormNode, Vec<RepeatFinding>) {
    let expanded = ir_relower_recursion(expanded, root_name, label_interner);
    let tree = crate::frontend::run_passes(
        expanded,
        lang,
        &mut crate::ir::transform::TransformLog::disabled_with(label_interner.clone()),
    );
    let mut found: Vec<RepeatFinding> = Vec::new();
    let tree = fold::fold_repeats_with(
        tree,
        &crate::ir::FoldRules,
        cfg.thresholds.fold_min_repeats as usize,
        &mut found,
        label_interner,
    );
    (tree, found)
}

/// Re-run tail-recursion lowering on a spliced IR unit (mirrors the historical
/// `apply_passes` recursion pass). The frontend runs it inside `lower_function`, so a
/// variant that became self-recursive by inlining its SCC partner needs it re-applied
/// on the lowered body before the passes. Needs the unit's own name + simple param
/// names — both still present as `Raw` labels on the lowered tree.
///
/// Takes the scan's `label_interner` rather than letting the disabled sink mint its own.
/// `TransformLog::disabled()` calls `LabelInterner::new()`, a fresh 128-shard `DashMap`,
/// built and dropped **once per inline variant** — 216,728 throwaway sharded maps at
/// `drivers/` scale. Beyond the churn, a disabled log carrying an *unrelated* interner is
/// the latent panic `pass.rs:950` warns about: `edit::apply` resolves through
/// `log.label_interner()` on several unguarded paths, and a fresh interner holds none of
/// the tree's ids. `lower_tail_recursion` happens not to reach `apply` today — it only
/// `record`s, which a disabled log no-ops — so passing the real interner makes "the log's
/// interner IS the tree's interner" hold structurally rather than by that coincidence.
fn ir_relower_recursion(
    mut unit: NormNode,
    name: &str,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> NormNode {
    let param_field = crate::intern::Field::intern("param");
    let mut params: Vec<Box<str>> = Vec::new();
    for c in &unit.children {
        if c.field == Some(param_field) {
            match &c.label {
                Some(Label::Raw(t)) => params.push(t.clone()),
                _ => return unit, // a non-simple param: the frontend would not lower either
            }
        }
    }
    let body_field = crate::intern::Field::intern("body");
    let Some(idx) = unit
        .children
        .iter()
        .position(|c| c.field == Some(body_field))
    else {
        return unit;
    };
    let body = unit.children.remove(idx);
    let body = crate::ir::pass::lower_tail_recursion(
        name,
        &params,
        body,
        &mut crate::ir::transform::TransformLog::disabled_with(label_interner.clone()),
    );
    unit.children.insert(idx, body);
    unit
}

fn unit_from_tree(
    path: &Path,
    lang: Lang,
    raw: &RawUnit,
    tree: NormNode,
    accept_drift: bool,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> Unit {
    Unit {
        file: path.to_path_buf(),
        lang,
        name: raw.name.clone(),
        byte_span: raw.byte_span,
        line_span: raw.line_span,
        token_count: tree.token_count(),
        parse_degraded: raw.parse_degraded,
        role: raw.role,
        accept_drift,
        fingerprint: fingerprint::merkle(&tree, label_interner),
        tree: TreeSlot::Resident(tree),
        variant: None,
    }
}

/// Run the inline-expanded raw tree through the same passes as the plain unit
/// and fingerprint it as a tagged variant (spec §5.4: "each unit fingerprints
/// twice"). Returns None when the variant converged back onto its own plain
/// form, or onto a callee it inlined (D3 tautology: a pure wrapper's variant
/// IS the callee).
pub fn finish_variant(
    base_idx: usize,
    base: &Unit,
    expanded: NormNode,
    cfg: &Config,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> Option<Unit> {
    // IR-path variants re-run the canonical IR passes (`frontend::run_passes`) rather
    // than the historical `apply_passes`, so a spliced variant converges with the
    // frontend's own canonical form for the equivalent hand-inlined function.
    let (tree, _found) = if is_ir(base.lang, cfg) {
        ir_pass_and_fold(expanded, &base.name, base.lang, cfg, label_interner)
    } else {
        pass_and_fold(expanded, base.lang, cfg, label_interner)
    };
    let fingerprint = fingerprint::merkle(&tree, label_interner);
    if fingerprint == base.fingerprint {
        return None;
    }
    let own_tokens = tree.distinct_own_tokens();
    Some(Unit {
        file: base.file.clone(),
        lang: base.lang,
        name: base.name.clone(),
        byte_span: base.byte_span,
        line_span: base.line_span,
        token_count: tree.token_count(),
        parse_degraded: base.parse_degraded,
        role: base.role,
        accept_drift: base.accept_drift,
        fingerprint,
        tree: TreeSlot::Resident(tree),
        variant: Some(VariantTag {
            base: base_idx,
            chain: Vec::new(),
            expanded_fps: Vec::new(),
            scc: false,
            own_tokens,
        }),
    })
}

impl Unit {
    /// Human-readable inline chain: "caller ⇐ callee1, callee2" (spec §5.4:
    /// the report must show which callees were expanded).
    pub fn chain_line(&self) -> Option<String> {
        let tag = self.variant.as_ref()?;
        let scc = if tag.scc { " (scc)" } else { "" };
        Some(format!("{} ⇐ {}{}", self.name, tag.chain.join(", "), scc))
    }
}

/// The plain unit an index reports as: itself, or a variant's base.
pub fn base_of(units: &[Unit], i: usize) -> usize {
    units[i].variant.as_ref().map(|t| t.base).unwrap_or(i)
}

/// In-memory extraction (tests, future stdin mode). Plain units only.
pub fn units_from_source(src: &str, lang: Lang, cfg: &Config) -> Vec<Unit> {
    extract_file_units(Path::new("memory.in"), src, lang, cfg).0
}

/// Like [`units_from_source`], but against a caller-supplied interner — see
/// [`extract_file_units_with_interner`]'s doc comment for when this is required.
pub fn units_from_source_with_interner(
    src: &str,
    lang: Lang,
    cfg: &Config,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> Vec<Unit> {
    extract_file_units_with_interner(Path::new("memory.in"), src, lang, cfg, label_interner).0
}

pub fn byte_to_line(src: &str, byte: u32) -> u32 {
    let byte = (byte as usize).min(src.len());
    src.as_bytes()[..byte]
        .iter()
        .filter(|&&b| b == b'\n')
        .count() as u32
        + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ir_cfg() -> Config {
        let mut cfg = Config::default();
        cfg.normalize.normalizer = Normalizer::Ir;
        cfg
    }

    #[test]
    fn ir_normalizer_is_the_default() {
        // The canonical IR is the default since the §8 switchover: each function lowers to the
        // `Unit` canonical root (the `Unit` kind is IR-only).
        let cfg = Config::default();
        assert_eq!(cfg.normalize.normalizer, Normalizer::Ir);
        let units = units_from_source("fn add(a: i32) -> i32 { return a + 1; }", Lang::Rust, &cfg);
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].tree.expect_resident().kind.as_str(), "Unit");
    }

    #[test]
    fn historical_normalizer_is_still_selectable() {
        // The per-grammar historical normalizer stays fully supported: selecting it keeps the
        // per-grammar tree (the `Unit` canonical root is IR-only), unchanged from before the flip.
        let mut cfg = Config::default();
        cfg.normalize.normalizer = Normalizer::Historical;
        let units = units_from_source("fn add(a: i32) -> i32 { return a + 1; }", Lang::Rust, &cfg);
        assert_eq!(units.len(), 1);
        assert_ne!(units[0].tree.expect_resident().kind.as_str(), "Unit");
    }

    #[test]
    fn c_has_no_historical_profile_and_ir_is_unaffected() {
        // C is IR-frontend-only (WP-K1a): `normalizer = "ir"` (the default) works normally...
        let units = units_from_source("int add(int a) { return a + 1; }", Lang::C, &ir_cfg());
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].tree.expect_resident().kind.as_str(), "Unit");
    }

    #[test]
    #[should_panic(expected = "does not support")]
    fn c_under_historical_normalizer_fails_loudly_not_silently() {
        // ...but `normalizer = "historical"` has no `LanguageProfile` for C (CLAUDE.md: the
        // historical per-grammar layer is retired for new languages) — this must fail LOUDLY
        // (a clear, actionable panic) rather than silently produce wrong/empty output or let
        // `Lang::profile()` panic with an unrelated message deep in the pipeline. The primary
        // production path (`corpus_units` in `src/lib.rs`) catches this earlier with a clean
        // `anyhow` error instead of a panic — see `c_historical_policy.rs`'s integration test.
        let mut cfg = Config::default();
        cfg.normalize.normalizer = Normalizer::Historical;
        let _ = units_from_source("int add(int a) { return a + 1; }", Lang::C, &cfg);
    }

    #[test]
    fn ir_normalizer_selector_produces_canonical_units() {
        // `normalizer = "ir"` lowers to the canonical `Unit` root (not `function_item`).
        let units = units_from_source(
            "fn add(a: i32) -> i32 { return a + 1; }",
            Lang::Rust,
            &ir_cfg(),
        );
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].tree.expect_resident().kind.as_str(), "Unit");
    }

    #[test]
    fn ir_path_folds_internal_repeats() {
        fn has_repeat(n: &NormNode) -> bool {
            n.kind.as_str() == "REPEAT" || n.children.iter().any(has_repeat)
        }
        let cfg = ir_cfg();
        // A run of ≥3 identical statements folds to a REPEAT (proves fold is wired on the
        // IR path) — the convergence that makes rolled duplication detectable.
        let label_interner = crate::intern::LabelInterner::new();
        let folded = "fn f(a: i32) { g(a); g(a); g(a); g(a); }";
        let fu = extract_file_units_keep_raw(
            std::path::Path::new("m.rs"),
            folded,
            Lang::Rust,
            &cfg,
            &label_interner,
        );
        assert!(
            has_repeat(fu.units[0].tree.expect_resident()),
            "run did not fold to REPEAT"
        );

        // A run of substantial statements also clears the reporting floor → a finding.
        let big = "fn f(a: i32, xs: &[i32]) { let t = a + xs[a] * 7 + xs[a]; let t = a + xs[a] * 7 + xs[a]; let t = a + xs[a] * 7 + xs[a]; let t = a + xs[a] * 7 + xs[a]; }";
        let fb = extract_file_units_keep_raw(
            std::path::Path::new("m.rs"),
            big,
            Lang::Rust,
            &cfg,
            &label_interner,
        );
        assert!(
            !fb.repeats.is_empty(),
            "no internal-repeat finding above the floor"
        );
    }
}
