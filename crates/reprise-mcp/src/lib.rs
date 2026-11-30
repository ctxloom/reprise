//! reprise as an MCP tool surface (docs/SERVERS.md §5). This module is the
//! `rmcp`-independent core: each MCP tool is a thin wrapper over one of these
//! functions, which call the `reprise` lib and project its report model to
//! JSON (the same model `reprise scan --format json` emits). Keeping the reprise
//! integration separate from the transport/`rmcp` wiring lets it be tested
//! without standing up a server, and keeps the async runtime out of this layer.

use std::path::Path;

/// `reprise_scan` — full-repo scan. Returns the `ScanReport` as pretty JSON.
/// `path` is the scan root; config is loaded from `<path>/reprise.toml` if
/// present, else defaults (reprise runs with zero config).
pub fn scan_json(path: &str) -> anyhow::Result<String> {
    let root = Path::new(path);
    let cfg = reprise::Config::load(root)?;
    let report = reprise::scan(root, &cfg)?;
    Ok(serde_json::to_string_pretty(&report)?)
}

/// `reprise_check` — drift check against a base ref. When `base` is omitted it
/// is resolved by the shared policy (explicit → pinned `reprise.toml` ref →
/// merge-base with the default branch → `HEAD`; docs/SERVERS.md §5). Returns the
/// `CheckReport` as pretty JSON, including the `inconsistent-update` findings and
/// per-group divergence `trend`.
pub fn check_json(path: &str, base: Option<&str>) -> anyhow::Result<String> {
    let root = Path::new(path);
    let cfg = reprise::Config::load(root)?;
    let base = reprise_server_core::resolve_base(root, base, &cfg);
    let report = reprise::check::run(root, &cfg, &base, None)?;
    Ok(serde_json::to_string_pretty(&report)?)
}

/// Cap on returned matches — the most similar existing units, ranked.
const MAX_MATCHES: usize = 20;

#[derive(serde::Serialize)]
struct SimMatch {
    /// Repository-relative path of the existing unit.
    file: String,
    name: String,
    line_span: (u32, u32),
    /// "exact" (identical after rename/literal/loop-form normalization) or "near".
    kind: &'static str,
    /// `1 - divergence`.
    similarity: f64,
    divergence: f64,
    /// Number of divergence holes (0 for exact).
    holes: usize,
    /// Shared-skeleton template with `⟨h…⟩` holes — near matches only.
    #[serde(skip_serializing_if = "Option::is_none")]
    template: Option<String>,
}

/// `reprise_find_similar` — does `snippet` (a complete function/method) duplicate
/// something already in the repo at `path`? Normalizes the snippet to a unit and
/// matches it one-vs-many against every same-language unit: exact by structural
/// fingerprint (Type-1/2 — after rename/literal/loop-form normalization), else
/// anti-unified under reprise's clone thresholds (Type-3). Returns ranked matches
/// as JSON. Report-only — the agent decides whether to call the existing helper.
pub fn find_similar_json(path: &str, snippet: &str, lang: &str) -> anyhow::Result<String> {
    let lang = reprise_server_core::lang_from_str(lang)
        .ok_or_else(|| anyhow::anyhow!("unsupported language: {lang:?}"))?;
    let root = Path::new(path);
    let cfg = reprise::Config::load(root)?;
    let floor = cfg.min_unit_floor();

    // Same-language corpus, via `reprise::corpus_units` — the one sanctioned
    // walk+cache+extract accessor (docs/SERVERS.md §7 M1, DECISIONS.md D46). This
    // reuses the D19 per-file cache (a warm hit is byte-identical to a cold
    // extraction by contract, src/cache.rs), where a hand-rolled walk+extract loop
    // previously always extracted cold; it returns all-language units, so the
    // language filter happens here at the call site.
    //
    // Fetched BEFORE the candidate (interning-id-conversion WP): `corpus.label_interner`
    // is the scan's per-scan interner, and `Label::External`/`LitKept`'s `LSym` ids are
    // relative to it — comparing them (via `au::anti_unify`, below) against an `LSym`
    // minted by a DIFFERENT interner is meaningless. The candidate must therefore be
    // interned into this SAME interner (`units_from_source_with_interner`), not a fresh
    // throwaway one (`units_from_source`, correct only when nothing is ever compared
    // against another extraction's trees).
    let corpus = reprise::corpus_units(root, &cfg)?;

    // Candidate unit from the in-memory snippet (no file on disk). The largest
    // function-like unit is the candidate when the snippet holds several.
    let candidate =
        reprise::unit::units_from_source_with_interner(snippet, lang, &cfg, &corpus.label_interner)
            .into_iter()
            .max_by_key(|u| u.token_count)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no function-like unit found in the snippet for language {}",
                    lang.name()
                )
            })?;

    let ir = reprise::frontend::has_ir_frontend(lang);
    // The historical `LanguageProfile` is anti_unify's structural oracle ONLY for a language
    // without an IR frontend (TypeScript, Kotlin); the IR path answers those predicates from
    // canonical-IR kinds, so it never touches `LanguageProfile`.
    let profile = (!ir).then(|| lang.profile());
    let mut matches: Vec<SimMatch> = Vec::new();
    for u in &corpus.units {
        if u.lang != lang || u.token_count < floor {
            continue; // other-language unit, or below reprise's index floor
        }
        if let Some(m) = compare(
            &candidate,
            u,
            profile,
            ir,
            &cfg,
            root,
            &corpus.label_interner,
        ) {
            matches.push(m);
        }
    }

    // Exact matches (divergence 0) first, then ascending divergence.
    matches.sort_by(|a, b| {
        a.divergence
            .partial_cmp(&b.divergence)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    matches.truncate(MAX_MATCHES);

    let result = serde_json::json!({
        "candidate": {
            "lang": lang.name(),
            "name": candidate.name,
            "token_count": candidate.token_count,
        },
        "match_count": matches.len(),
        "matches": matches,
    });
    Ok(serde_json::to_string_pretty(&result)?)
}

/// One-vs-one verdict: exact structural duplicate, else anti-unify and accept
/// under production's near-tier acceptance. `None` when the pair is not a near clone.
fn compare(
    cand: &reprise::Unit,
    u: &reprise::Unit,
    // The historical `LanguageProfile`, needed ONLY on the historical path (`ir == false`);
    // `None` on the IR path, which anti_unify answers from canonical-IR kinds.
    profile: Option<&dyn reprise::lang::LanguageProfile>,
    ir: bool,
    cfg: &reprise::Config,
    root: &Path,
    label_interner: &reprise::intern::LabelInterner,
) -> Option<SimMatch> {
    let rel = u
        .file
        .strip_prefix(root)
        .unwrap_or(&u.file)
        .display()
        .to_string();

    // Exact after normalization (renames, literals, loop form folded away).
    if u.fingerprint == cand.fingerprint {
        return Some(SimMatch {
            file: rel,
            name: u.name.clone(),
            line_span: u.line_span,
            kind: "exact",
            similarity: 1.0,
            divergence: 0.0,
            holes: 0,
            template: None,
        });
    }

    // Cheap size prefilter before the expensive anti-unification. It IS production's
    // near-tier size gate, not a copy: MCP and the CLI must agree on which pairs are
    // worth anti-unifying, under the same `max_divergence` and machinery-hole slack.
    if !reprise::matchtree::size_gate_passes(cand.token_count, u.token_count, cfg) {
        return None;
    }

    let outcome = reprise::au::anti_unify(
        cand.tree.expect_resident(),
        u.tree.expect_resident(),
        profile,
        ir,
        label_interner,
    );
    // Acceptance IS production's near tier, not a copy: its divergence gate (a pair
    // over `max_divergence` is rejected before the accept/weak split), then
    // `is_accepted` (hole budget AND factorable). A pair production demotes to
    // weak-similarity is not reported here as a near clone.
    if outcome.divergence <= cfg.thresholds.max_divergence
        && reprise::matchtree::is_accepted(&outcome, cfg)
    {
        Some(SimMatch {
            file: rel,
            name: u.name.clone(),
            line_span: u.line_span,
            kind: "near",
            similarity: 1.0 - outcome.divergence,
            divergence: outcome.divergence,
            holes: outcome.holes.len(),
            template: Some(reprise::au::render_template(
                &outcome.template,
                label_interner,
            )),
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A comfortably-over-the-token-floor Python unit, parameterized by one
    /// attribute name. The attribute is `External` (not masked), so changing it
    /// yields a *near* clone (one hole), while changing names/params/locals stays
    /// exact — the two behaviours this module's matching must distinguish.
    fn dup_py(attr: &str) -> String {
        let src = "def report(records):
    lines = []
    total = 0
    count = len(records)
    for record in records:
        if not record.ATTR:
            continue
        total += 1
        label = record.name
        lines.append(label)
    lines.append(str(total))
    lines.append(str(count))
    return sep.join(lines)
";
        src.replace("ATTR", attr)
    }

    fn write(path: std::path::PathBuf, content: &str) {
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(content.as_bytes()).unwrap();
    }

    #[test]
    fn scan_json_projects_the_report_model() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path().join("a.py"), &dup_py("enabled"));
        write(dir.path().join("b.py"), &dup_py("active"));

        let out = scan_json(dir.path().to_str().unwrap()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        // Prove the report model reaches JSON intact (the projection contract).
        // Whether a *specific* group is found is the §8 substrate-parity golden
        // test's job, not this scaffold unit test — assert the shape, not calibration.
        assert!(
            v.get("groups").and_then(|g| g.as_array()).is_some(),
            "report exposes a groups array: {out}"
        );
        assert!(v.get("stats").is_some(), "report exposes stats");
    }

    #[test]
    fn scan_json_groups_carry_prominence() {
        // `reprise_scan` returns each group's report weight (D75) so an agent can
        // weigh a micro finding below a substantial one, as the LSP does.
        let dir = tempfile::tempdir().unwrap();
        write(dir.path().join("a.py"), &dup_py("enabled"));
        write(dir.path().join("b.py"), &dup_py("active"));
        let out = scan_json(dir.path().to_str().unwrap()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let groups = v["groups"].as_array().unwrap();
        assert!(!groups.is_empty(), "the near pair is reported: {out}");
        for g in groups {
            let p = g["prominence"]
                .as_str()
                .expect("every group has a prominence");
            assert!(p == "substantial" || p == "micro", "prominence {p:?}");
        }
    }

    #[test]
    fn find_similar_flags_a_reimplemented_helper() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path().join("existing.py"), &dup_py("enabled"));
        // A reimplementation: renamed function, differing attribute. reprise masks
        // the name but keeps the attribute External, so this is a near clone of the
        // existing helper — exactly the "reimplemented instead of called" case.
        let snippet = dup_py("active").replace("def report(", "def summarize(");

        let out = find_similar_json(dir.path().to_str().unwrap(), &snippet, "python").unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(
            v["match_count"].as_u64().unwrap() >= 1,
            "found the existing helper: {out}"
        );
        let m = &v["matches"][0];
        assert_eq!(m["name"], "report", "names the existing unit: {out}");
        assert!(
            m["similarity"].as_f64().unwrap() > 0.8,
            "high similarity: {out}"
        );
    }

    /// A near clone whose token-count ratio falls between the two gates: outside a
    /// `lo/hi ≥ 0.70` ratio band, inside production's
    /// `hi ≤ lo·(1 + 2·max_divergence + 0.15) + 64` band.
    fn base_py() -> &'static str {
        "def report(records):
    lines = []
    total = 0
    for record in records:
        if not record.enabled:
            continue
        total += 1
        lines.append(record.name)
    return sep.join(lines)
"
    }

    fn extended_py() -> &'static str {
        "def report(records):
    lines = []
    total = 0
    for record in records:
        if not record.enabled:
            continue
        total += 1
        lines.append(record.name)
    lines.append(header.render(total, len(records), banner))
    lines.append(footer.render(total, len(records), banner))
    return sep.join(lines)
"
    }

    #[test]
    fn find_similar_size_prefilter_is_productions_gate() {
        // MCP's pre-AU size prefilter must be production's (`size_gate_passes`), so a
        // pair the CLI's near tier would anti-unify is anti-unified here too. Raising
        // `max_divergence` widens production's gate; it must widen MCP's.
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("reprise.toml"),
            "version = 1\n[thresholds]\nmax_divergence = 0.5\n",
        );
        write(dir.path().join("existing.py"), extended_py());
        let root = dir.path();
        let cfg = reprise::Config::load(root).unwrap();
        let corpus = reprise::corpus_units(root, &cfg).unwrap();
        let li = &corpus.label_interner;
        let existing = corpus
            .units
            .iter()
            .find(|u| u.name == "report")
            .expect("the existing unit is extracted");
        let cand = reprise::unit::units_from_source_with_interner(
            base_py(),
            reprise::lang::Lang::Python,
            &cfg,
            li,
        )
        .into_iter()
        .max_by_key(|u| u.token_count)
        .unwrap();
        let (lo, hi) = (
            cand.token_count.min(existing.token_count),
            cand.token_count.max(existing.token_count),
        );
        // The pair sits where a ratio band and production disagree: outside 0.70, inside
        // production's gate, and anti-unification accepts it under this config.
        assert!(
            f64::from(lo) / f64::from(hi) < 0.70,
            "pair is outside a 0.70 ratio band: {lo} vs {hi}"
        );
        assert!(
            reprise::matchtree::size_gate_passes(cand.token_count, existing.token_count, &cfg),
            "production's size gate admits {lo} vs {hi}"
        );
        let ir = reprise::frontend::has_ir_frontend(reprise::lang::Lang::Python);
        let outcome = reprise::au::anti_unify(
            cand.tree.expect_resident(),
            existing.tree.expect_resident(),
            None,
            ir,
            li,
        );
        assert!(
            outcome.divergence <= cfg.thresholds.max_divergence
                && outcome.holes.len() as u32 <= cfg.thresholds.max_holes,
            "anti-unification accepts the pair: divergence {} holes {}",
            outcome.divergence,
            outcome.holes.len()
        );

        let out = find_similar_json(root.to_str().unwrap(), base_py(), "python").unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v["match_count"].as_u64().unwrap(),
            1,
            "MCP reports the near clone production's gate admits: {out}"
        );
        assert_eq!(v["matches"][0]["kind"], "near", "{out}");
    }

    /// `dup_py`'s shape with one line negating `total` by the unary operator `op`. Two
    /// spellings differing only in that operator anti-unify to one hole at the bare
    /// operator token: within the divergence and hole budgets, but non-factorable.
    fn unary_py(op: &str) -> String {
        dup_py("enabled").replace(
            "        total += 1\n",
            &format!("        total += 1\n        total = {op}total\n"),
        )
    }

    #[test]
    fn find_similar_acceptance_is_productions() {
        // MCP's near-clone acceptance must be production's (`is_accepted`): a pair
        // whose only hole is a bare operator token is not factorable, so the CLI
        // demotes it to weak-similarity, and MCP must not report it as a near clone.
        let dir = tempfile::tempdir().unwrap();
        write(dir.path().join("existing.py"), &unary_py("-"));
        let root = dir.path();
        let snippet = unary_py("~");
        let cfg = reprise::Config::load(root).unwrap();
        let corpus = reprise::corpus_units(root, &cfg).unwrap();
        let li = &corpus.label_interner;
        let existing = corpus
            .units
            .iter()
            .find(|u| u.name == "report")
            .expect("the existing unit is extracted");
        let cand = reprise::unit::units_from_source_with_interner(
            &snippet,
            reprise::lang::Lang::Python,
            &cfg,
            li,
        )
        .into_iter()
        .max_by_key(|u| u.token_count)
        .unwrap();
        let ir = reprise::frontend::has_ir_frontend(reprise::lang::Lang::Python);
        let outcome = reprise::au::anti_unify(
            cand.tree.expect_resident(),
            existing.tree.expect_resident(),
            None,
            ir,
            li,
        );
        assert!(
            outcome.divergence <= cfg.thresholds.max_divergence
                && outcome.holes.len() as u32 <= cfg.thresholds.max_holes
                && !outcome.factorable,
            "within the divergence/hole budgets but non-factorable: divergence {} holes {} factorable {}",
            outcome.divergence,
            outcome.holes.len(),
            outcome.factorable
        );
        assert!(
            !reprise::matchtree::is_accepted(&outcome, &cfg),
            "production does not accept the pair"
        );

        let out = find_similar_json(root.to_str().unwrap(), &snippet, "python").unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v["match_count"].as_u64().unwrap(),
            0,
            "MCP rejects the pair production rejects: {out}"
        );
    }

    #[test]
    fn find_similar_reuses_the_per_file_cache() {
        // §7 M1 / D46: find_similar must go through `reprise::corpus_units`, the
        // same D19-cache-aware accessor scan() uses, instead of hand-rolled cold
        // extraction. Prove both halves of that: the cache actually gets written
        // (reuse is happening, not just theoretically wired), and the warm-cache
        // call returns byte-identical JSON to the cold one (reuse changes speed,
        // never the result).
        let dir = tempfile::tempdir().unwrap();
        write(dir.path().join("existing.py"), &dup_py("enabled"));
        let snippet = dup_py("active").replace("def report(", "def summarize(");
        let root = dir.path().to_str().unwrap();

        let cache_dir = dir.path().join(".reprise").join("cache");
        assert!(!cache_dir.exists(), "no cache before the first (cold) call");

        let cold = find_similar_json(root, &snippet, "python").unwrap();
        let entries_after_cold = std::fs::read_dir(&cache_dir)
            .map(|d| d.count())
            .unwrap_or(0);
        assert!(
            entries_after_cold > 0,
            "the cold call populates the per-file cache: {cold}"
        );

        let warm = find_similar_json(root, &snippet, "python").unwrap();
        assert_eq!(
            entries_after_cold,
            std::fs::read_dir(&cache_dir).unwrap().count()
        );
        assert_eq!(cold, warm, "warm-cache call returns identical results");
    }
}
