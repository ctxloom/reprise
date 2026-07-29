//! S0.1 — Tier-2 resolver accuracy against a toolchain oracle (D-M1: the oracle
//! runs HERE, in a dev-only measurement, never in the shipped binary).
//!
//! Precision = correct emitted edges / emitted edges. Recall = correct emitted
//! edges / oracle edges. Both are computed at the granularity the resolver emits
//! (§8.1): package→package-dir for Go, so our file→dir edges are aggregated to
//! their importing package first — comparing file-level edges against a
//! package-level oracle would be apples-to-oranges. External targets are
//! excluded from both sides.
//!
//! Gate (§8.1): precision >= 0.90 AND recall >= 0.60 ⇒ ship. precision < 0.90 ⇒
//! the resolver does not ship (false edges manufacture coupling). The gate
//! decision is the coordinator's (escalation #1); this harness only measures.
//!
//! Usage: `just s0-resolution <lang> <repo>`. Go has a full-coverage automated
//! oracle (`go list`); C and Rust use committed hand-labelled samples (not this
//! harness); Python's importlib oracle is a sibling mode. `rust-xcrate` is a
//! different shape of report entirely: it measures ONLY Rust's cross-crate
//! edges (D63) against an automated declared-dependency oracle, reporting
//! precision plus a declared-dependency COVERAGE proxy (never called
//! recall) — see `rust_xcrate`'s doc comment.

use reprise::config::Config;
use reprise::lang::Lang;
use reprise::metrics::{lang as mlang, resolve};
use reprise::source::{ContentSource, FsSource};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let lang_arg = args.next().expect("usage: s0_resolution <lang> <repo>");
    let repo = args.next().expect("usage: s0_resolution <lang> <repo>");
    let root = std::fs::canonicalize(&repo)?;
    // `rust-xcrate` measures only the cross-crate slice of the Rust resolver
    // against an automated declared-dependency oracle (D63) — a different shape
    // of report than the whole-repo precision/recall below, so it short-circuits
    // before the shared `lang`/`dump` dispatch rather than distorting it.
    if lang_arg == "rust-xcrate" {
        return rust_xcrate(&root);
    }

    // `<lang>-dump` prints every emitted edge as TSV for hand-labelled precision
    // sampling (C and Rust have no automated oracle — §8.5). The dump is the
    // sampling frame; a human resolves a stratified subset independently.
    let (lang, dump) = match lang_arg.as_str() {
        "go" => (Lang::Go, false),
        "python" => (Lang::Python, false),
        "c-dump" => (Lang::C, true),
        "rust-dump" => (Lang::Rust, true),
        other => anyhow::bail!(
            "s0_resolution: lang `{other}` has no automated oracle here (use c-dump/rust-dump for sampling, rust-xcrate for the cross-crate slice)"
        ),
    };

    let facts = collect_facts(&root, lang)?;
    let out = resolve::resolve(lang, &facts, &root);

    if dump {
        let mut edges: Vec<_> = out.edges.iter().collect();
        edges.sort();
        for e in edges {
            println!("{}\t{}", e.from, e.to);
        }
        eprintln!(
            "# {} edges, {} external, {} unknown",
            out.edges.len(),
            out.unresolved_external,
            out.unresolved_unknown
        );
        return Ok(());
    }
    println!("# S0.1 {lang_arg} — {}", root.display());
    println!(
        "# our resolver: {} edges, {} unresolved_external, {} unresolved_unknown",
        out.edges.len(),
        out.unresolved_external,
        out.unresolved_unknown
    );

    // Every resolver already emits endpoints in the canonical root-relative form
    // (§4.2) — Go as package→package-dir, Python as file→file. Take them as-is;
    // do NOT re-aggregate or canonicalize (canonicalizing a root-relative string
    // against CWD is the bug that zeroed an earlier run).
    let ours: BTreeSet<(String, String)> = out
        .edges
        .iter()
        .map(|e| (e.from.clone(), e.to.clone()))
        .collect();

    match lang {
        Lang::Go => {
            // Two oracles: `go list` (production only) and `go list -test`. Our
            // resolver extracts from every file including `_test.go`, so the gap
            // between them is exactly the test-file question — measured.
            report("go (no -test)", &ours, &go_oracle(&root, false)?);
            report("go -test", &ours, &go_oracle(&root, true)?);
        }
        Lang::Python => report("python (importlib)", &ours, &python_oracle(&root)?),
        _ => unreachable!(),
    }
    Ok(())
}

/// Python oracle: `examples/py_import_oracle.py` resolves every intra-repo
/// import to a file via stdlib path arithmetic (never importing corpus code),
/// emitting root-relative `from<TAB>to` edges — the same file→file granularity
/// our resolver emits.
fn python_oracle(root: &Path) -> anyhow::Result<BTreeSet<(String, String)>> {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/py_import_oracle.py");
    let out = Command::new("python3").arg(script).arg(root).output()?;
    anyhow::ensure!(
        out.status.success(),
        "python oracle failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (a, b) = l.split_once('\t')?;
            Some((a.to_string(), b.to_string()))
        })
        .collect())
}

/// Every file of `lang` under `root`, extracted to Tier-1 facts.
fn collect_facts(
    root: &Path,
    lang: Lang,
) -> anyhow::Result<Vec<reprise::metrics::facts::FileFacts>> {
    let cfg = Config::default();
    let src = FsSource::new(root);
    let mut facts = Vec::new();
    for (path, l) in src.files(&cfg)? {
        if l != lang {
            continue;
        }
        if let Some(text) = src.read(&path) {
            // The SAME generated-file skip the shipped assembly applies
            // (`metrics::report::analyze_with`). Without it this harness
            // measures a superset of what ships and reports accuracy for a
            // file set no user ever scans — measured on etcd: 2064 edges here
            // against 2060 from `reprise metrics`.
            if reprise::walk::is_generated(&text, &cfg) {
                continue;
            }
            facts.push(mlang::extract(&path, &text, lang));
        }
    }
    Ok(facts)
}

/// Go oracle: `go list` gives every package's dir and imports. Intra-repo edges
/// are (package-dir → imported-package-dir) where BOTH dirs sit under the repo
/// root (Standard/external packages live in the module cache, excluded). Emitted
/// root-relative to match our aggregated edges.
fn go_oracle(root: &Path, with_test: bool) -> anyhow::Result<BTreeSet<(String, String)>> {
    // TestImports is a separate field; join it in only for the -test oracle so
    // the difference between the two runs is exactly the test-file edges.
    let fmt = if with_test {
        // XTestImports too: Go's convention for black-box tests is an EXTERNAL
        // test package (`package foo_test`), and `go list` reports its imports
        // in a THIRD field. Joining only Imports+TestImports leaves those edges
        // out of the oracle, so a correct edge we emit reads as a false
        // positive — measured on etcd, where `server/storage/backend`'s tests
        // are all `package backend_test`.
        "{{.ImportPath}}\t{{.Dir}}\t{{join .Imports \" \"}} {{join .TestImports \" \"}} {{join .XTestImports \" \"}}"
    } else {
        "{{.ImportPath}}\t{{.Dir}}\t{{join .Imports \" \"}}"
    };
    // `./...` matches only the CURRENT module's packages, so one run at the
    // repo root leaves every sibling module nothing in the root module imports
    // completely unlisted — measured on etcd: 13 packages listed against the
    // 174 the scan sees, with the whole `cache` module absent. That understates
    // the oracle and turns correct cross-module edges into phantom false
    // positives (it read as precision 0.504). One run per in-repo module,
    // unioned, is what makes this oracle full-coverage on a workspace.
    let mut text = String::new();
    let mut failed: Vec<String> = Vec::new();
    for dir in module_dirs(root) {
        let out = Command::new("go")
            .arg("-C")
            .arg(&dir)
            .args(["list", "-deps", "-f", fmt, "./..."])
            .output()?;
        if out.status.success() {
            text.push_str(&String::from_utf8_lossy(&out.stdout));
        } else {
            // Never skipped silently: an unlistable module is missing oracle
            // coverage, and unreported it looks exactly like a resolver error.
            failed.push(format!(
                "{}: {}",
                dir.display(),
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
            ));
        }
    }
    anyhow::ensure!(
        !text.is_empty(),
        "go list produced nothing (needs network + a resolvable go.mod); failures: {failed:?}"
    );
    if !failed.is_empty() {
        println!(
            "# WARNING: {} module(s) could not be listed, so the oracle is INCOMPLETE and precision is a floor: {:?}",
            failed.len(),
            failed
        );
    }

    // Pass 1: import-path → dir, for every package go saw.
    let mut dir_of = std::collections::HashMap::new();
    for line in text.lines() {
        let mut f = line.split('\t');
        if let (Some(ip), Some(dir)) = (f.next(), f.next()) {
            dir_of.insert(ip.to_string(), PathBuf::from(dir));
        }
    }
    // Pass 2: intra-repo edges only.
    let mut edges = BTreeSet::new();
    for line in text.lines() {
        let mut f = line.split('\t');
        let (Some(_ip), Some(dir), imports) = (f.next(), f.next(), f.next().unwrap_or("")) else {
            continue;
        };
        let Some(from) = rel(root, Path::new(dir)) else {
            continue; // package outside the repo (a dependency)
        };
        for imp in imports.split_whitespace() {
            if let Some(idir) = dir_of.get(imp)
                && let Some(to) = rel(root, idir)
                && to != from
            {
                edges.insert((from.clone(), to));
            }
        }
    }
    Ok(edges)
}

/// D63's cross-crate oracle: measure ONLY the slice of Rust Tier-2 edges whose
/// two endpoints sit in different in-repo crates, against the declared
/// dependency graph (`Cargo.toml` `path = ` entries). D58's Rust figure was
/// measured intra-crate only; D63 added cross-crate resolution with no
/// repeatable harness — this is that harness.
///
/// Ground truth for "may crate A depend on crate B" comes from `cargo metadata
/// --no-deps`, not hand TOML parsing. `--no-deps` restricts the query to the
/// workspace's own manifests (no registry contact, no external resolution —
/// confirmed by running it with `--offline` against both corpora with zero
/// stderr and no cache use), and it hands back each package's dependencies
/// with workspace inheritance ALREADY RESOLVED: a member declaring `foo = {
/// workspace = true }` shows up here with the same `path` field as if it had
/// written the path directly, because cargo resolves the manifest before
/// this JSON exists. Hand-parsing `[workspace.dependencies]` in the root
/// manifest and threading it into every member would reimplement exactly
/// that resolution — cargo already did it, correctly, so this asks cargo
/// (permitted for a dev-only oracle; the shipped resolver still reads
/// `Cargo.toml` as text, D-M1/D44 unaffected).
fn rust_xcrate(root: &Path) -> anyhow::Result<()> {
    let facts = collect_facts(root, Lang::Rust)?;
    let out = resolve::resolve(Lang::Rust, &facts, root);
    println!("# S0.1 rust-xcrate — {}", root.display());
    println!(
        "# our resolver (whole repo): {} edges, {} unresolved_external, {} unresolved_unknown",
        out.edges.len(),
        out.unresolved_external,
        out.unresolved_unknown
    );

    let graph = cargo_metadata_graph(root)?;
    println!(
        "# oracle: cargo metadata --no-deps — {} crates discovered, {} declared path-dependency pairs",
        graph.dir_to_name.len(),
        graph.declared_pairs.len()
    );

    // Classify every emitted edge by its endpoints' OWNING crate directory
    // (nearest ancestor with a Cargo.toml — the same rule
    // `rust_resolve::nearest_manifest_dir` applies, reimplemented here because
    // that function is private to the production resolver). Same-crate edges
    // are out of scope for this slice; only different-crate pairs count.
    let mut dir_cache: HashMap<String, String> = HashMap::new();
    let mut cross: Vec<(String, String)> = Vec::new(); // (from_name, to_name)
    let mut unmapped: BTreeSet<String> = BTreeSet::new();
    for e in &out.edges {
        let from_dir = owning_crate_dir(root, &e.from, &mut dir_cache);
        let to_dir = owning_crate_dir(root, &e.to, &mut dir_cache);
        if from_dir == to_dir {
            continue;
        }
        let from_name = graph
            .dir_to_name
            .get(&from_dir)
            .cloned()
            .unwrap_or_else(|| {
                unmapped.insert(from_dir.clone());
                format!("<unmapped:{from_dir}>")
            });
        let to_name = graph.dir_to_name.get(&to_dir).cloned().unwrap_or_else(|| {
            unmapped.insert(to_dir.clone());
            format!("<unmapped:{to_dir}>")
        });
        cross.push((from_name, to_name));
    }

    let total = cross.len();
    let mut correct = 0usize;
    let mut false_positives: Vec<&(String, String)> = Vec::new();
    let mut covered: BTreeSet<(String, String)> = BTreeSet::new();
    for pair in &cross {
        if graph.declared_pairs.contains(pair) {
            correct += 1;
            covered.insert(pair.clone());
        } else {
            false_positives.push(pair);
        }
    }
    let precision = ratio(correct, total);

    println!("# cross-crate edges emitted: {total} | correct (declared pair): {correct}");
    println!("precision = {precision:.3}  (correct / cross-crate edges emitted)");
    let gate = precision >= 0.90;
    println!(
        "GATE precision>=0.90 (§8.1; precision-only here — see coverage note below, it is NOT recall): {}",
        if gate {
            "PASS"
        } else {
            "FAIL — escalation #1 (coordinator decides ship/kill)"
        }
    );
    if !unmapped.is_empty() {
        println!(
            "# WARNING: {} crate dir(s) had a Cargo.toml but no matching `cargo metadata` package (not a workspace member?) — inspect by hand: {unmapped:?}",
            unmapped.len()
        );
    }
    if !false_positives.is_empty() {
        println!(
            "false positives (cross-crate edge, no declared path-dependency): {} of {total}",
            false_positives.len()
        );
        for (a, b) in false_positives.iter().take(10) {
            println!("  {a} -> {b}");
        }
    }

    // The declared graph is crate-level; our edges are file-level, so "how many
    // real cross-crate edges exist" has no automated ground truth. This is
    // coverage — does each declared pair have >=1 emitted edge — NOT recall,
    // and is reported as such rather than folded into a number called recall.
    let coverage_num = covered.len();
    let coverage_den = graph.declared_pairs.len();
    let coverage = ratio(coverage_num, coverage_den);
    println!(
        "declared-dependency coverage (PROXY, NOT recall) = {coverage:.3}  ({coverage_num}/{coverage_den} declared pairs have >=1 emitted edge)"
    );
    let uncovered: Vec<_> = graph.declared_pairs.difference(&covered).collect();
    if !uncovered.is_empty() {
        println!(
            "uncovered declared pairs ({}) — each is either an unused dependency or a resolver miss; inspect by hand:",
            uncovered.len()
        );
        for (a, b) in &uncovered {
            println!("  {a} -> {b}");
        }
    }

    // ---- cross-crate RECALL over `use`-statement sites -------------------
    //
    // A REAL recall figure for this slice, not the coverage proxy above. The
    // denominator is enumerated independently of the resolver: every
    // `use <ident>::` statement whose leading ident names an in-repo crate
    // OTHER than the one the file belongs to. That is a genuine ground truth
    // and NOT a reimplementation of resolution — it never decides WHICH file in
    // the target crate the import reaches (the resolver's actual job), only
    // that a dependency from this file into that crate exists and should have
    // produced some edge.
    //
    // Two stated limits, so the number is read correctly:
    //  - Line comments are stripped, so doc-comment references do not inflate
    //    the denominator. `use` statements inside `macro_rules!` bodies DO
    //    remain in it, and are invisible to extraction by design (D44), so this
    //    figure is a FLOOR on cross-crate recall, not a ceiling.
    //  - It measures `use`-statement sites only. A dependency spelled solely as
    //    a fully-qualified inline path is a different gap, measured separately.
    let ident_to_name: HashMap<String, String> = graph
        .dir_to_name
        .values()
        .map(|n| (n.replace('-', "_"), n.clone()))
        .collect();
    let mut emitted: BTreeSet<(String, String)> = BTreeSet::new();
    for e in &out.edges {
        let to_dir = owning_crate_dir(root, &e.to, &mut dir_cache);
        if let Some(name) = graph.dir_to_name.get(&to_dir) {
            emitted.insert((e.from.clone(), name.clone()));
        }
    }
    let mut sites: BTreeSet<(String, String)> = BTreeSet::new();
    for f in &facts {
        let rel = resolve::node_file(&f.file, root);
        let own_dir = owning_crate_dir(root, &rel, &mut dir_cache);
        let own_name = graph.dir_to_name.get(&own_dir);
        let Ok(text) = std::fs::read_to_string(&f.file) else {
            continue;
        };
        for line in text.lines() {
            let code = line.split("//").next().unwrap_or("").trim();
            let rest = code
                .strip_prefix("pub use ")
                .or_else(|| code.strip_prefix("use "));
            let Some(rest) = rest else { continue };
            let ident: String = rest
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            if ident.is_empty() || !rest[ident.len()..].starts_with("::") {
                continue;
            }
            if let Some(target) = ident_to_name.get(&ident)
                && Some(target) != own_name
            {
                sites.insert((rel.clone(), target.clone()));
            }
        }
    }
    let found = sites.iter().filter(|s| emitted.contains(s)).count();
    let recall = ratio(found, sites.len());
    println!(
        "cross-crate RECALL over `use`-statement sites = {recall:.3}  ({found}/{} file->crate dependencies emitted an edge)",
        sites.len()
    );
    println!(
        "  (denominator enumerated from source independently of the resolver; `macro_rules!` bodies included, so this is a FLOOR)"
    );
    let missed: Vec<_> = sites.difference(&emitted).collect();
    if !missed.is_empty() {
        println!("  missed sites ({}), inspect by hand:", missed.len());
        for (f, c) in missed.iter().take(12) {
            println!("    {f} -> {c}");
        }
    }
    Ok(())
}

/// The declared in-repo crate graph, from `cargo metadata --no-deps`:
/// root-relative crate directory -> package name, and the set of (dependent,
/// dependency) name pairs carrying a `path = ` key in ANY of
/// `[dependencies]`/`[dev-dependencies]`/`[build-dependencies]`.
struct CrateGraph {
    dir_to_name: HashMap<String, String>,
    declared_pairs: BTreeSet<(String, String)>,
}

fn cargo_metadata_graph(root: &Path) -> anyhow::Result<CrateGraph> {
    // A single `cargo metadata --no-deps` at the repo root only sees ONE
    // workspace's members — precisely the bug that zeroed the Go oracle
    // (D65: `go list ./...` at root covered only the root module). ripgrep's
    // `fuzz/` crate reproduces the identical shape: the root manifest's
    // `[package] exclude` drops it from the main workspace, and `fuzz/Cargo.toml`
    // declares its OWN one-member `[workspace]` — so a root-only query never
    // sees it, even though it carries a real `globset = { path = ".." }`
    // dependency and its `fuzz_targets/fuzz_glob.rs` really does `use
    // globset::Glob`. One run per Cargo.toml-holding directory, unioned by
    // manifest path, is what makes this oracle full-coverage over every
    // in-repo crate regardless of which workspace (if any) it belongs to.
    let mut by_manifest: HashMap<PathBuf, serde_json::Value> = HashMap::new();
    let mut failed: Vec<String> = Vec::new();
    for dir in cargo_manifest_dirs(root) {
        // --no-deps: only the queried workspace's OWN manifests come back —
        // no registry contact, no external dependency resolution. --offline
        // makes that contract explicit rather than relying on --no-deps alone.
        let out = Command::new("cargo")
            .args([
                "metadata",
                "--no-deps",
                "--format-version",
                "1",
                "--offline",
            ])
            .current_dir(&dir)
            .output()?;
        if !out.status.success() {
            failed.push(format!(
                "{}: {}",
                dir.display(),
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
            ));
            continue;
        }
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        for p in v["packages"].as_array().into_iter().flatten() {
            let manifest_path = PathBuf::from(p["manifest_path"].as_str().unwrap_or_default());
            by_manifest
                .entry(manifest_path)
                .or_insert_with(|| p.clone());
        }
    }
    anyhow::ensure!(
        !by_manifest.is_empty(),
        "cargo metadata produced nothing; failures: {failed:?}"
    );
    if !failed.is_empty() {
        // Never silent: an unlistable manifest is missing oracle coverage,
        // and unreported it looks exactly like a resolver error.
        println!(
            "# WARNING: {} manifest(s) could not be queried, so the oracle may be INCOMPLETE: {:?}",
            failed.len(),
            failed
        );
    }
    let packages: Vec<&serde_json::Value> = by_manifest.values().collect();

    let mut dir_to_name = HashMap::new();
    for p in &packages {
        let name = p["name"].as_str().unwrap_or_default().to_string();
        let manifest_path = PathBuf::from(p["manifest_path"].as_str().unwrap_or_default());
        let dir = manifest_path.parent().unwrap_or_else(|| Path::new(""));
        if let Some(r) = rel(root, dir) {
            dir_to_name.insert(r, name);
        }
    }

    let mut declared_pairs = BTreeSet::new();
    for p in &packages {
        let name = p["name"].as_str().unwrap_or_default().to_string();
        for d in p["dependencies"].as_array().into_iter().flatten() {
            // `path` is present precisely for local path dependencies —
            // including workspace-inherited ones, resolved by cargo before
            // this JSON exists (see `rust_xcrate`'s doc comment).
            if d.get("path").and_then(|x| x.as_str()).is_none() {
                continue;
            }
            let dep_name = d["name"].as_str().unwrap_or_default().to_string();
            if dep_name != name {
                declared_pairs.insert((name.clone(), dep_name));
            }
        }
    }

    Ok(CrateGraph {
        dir_to_name,
        declared_pairs,
    })
}

/// Every directory under `root` holding a `Cargo.toml`, vendored/build trees
/// excluded — the Rust analogue of `module_dirs` (Go), and the fix for the
/// same class of bug: querying only the repo-root workspace silently drops
/// any crate that opted out of it (`fuzz/`'s own `[workspace] members =
/// ["."]`, ripgrep's real example — see `cargo_metadata_graph`).
fn cargo_manifest_dirs(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        if dir
            .file_name()
            .is_some_and(|n| n == "vendor" || n == "target")
        {
            return;
        }
        if dir.join("Cargo.toml").is_file() {
            out.push(dir.to_path_buf());
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            {
                walk(&p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

/// `rust_resolve::nearest_manifest_dir`'s rule, reimplemented on root-relative
/// path STRINGS (the shape our own edges use) because that function is
/// private to the production resolver: walk up from `file_rel`'s directory
/// (inclusive of the root itself) for the nearest ancestor holding a
/// `Cargo.toml` on disk. `""` denotes the root crate.
fn owning_crate_dir(root: &Path, file_rel: &str, cache: &mut HashMap<String, String>) -> String {
    if let Some(hit) = cache.get(file_rel) {
        return hit.clone();
    }
    let mut dir = Path::new(file_rel)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let result = loop {
        if root.join(dir).join("Cargo.toml").is_file() {
            break dir.to_string_lossy().replace('\\', "/");
        }
        if dir.as_os_str().is_empty() {
            break String::new();
        }
        dir = dir.parent().unwrap_or_else(|| Path::new(""));
    };
    cache.insert(file_rel.to_string(), result.clone());
    result
}

fn report(
    oracle_name: &str,
    ours: &BTreeSet<(String, String)>,
    oracle: &BTreeSet<(String, String)>,
) {
    let correct = ours.intersection(oracle).count();
    let precision = ratio(correct, ours.len());
    let recall = ratio(correct, oracle.len());
    println!(
        "# oracle ({oracle_name}): {} edges | ours (package-aggregated): {} | correct: {correct}",
        oracle.len(),
        ours.len()
    );
    println!("precision = {precision:.3}  (correct / emitted)");
    println!("recall    = {recall:.3}  (correct / oracle)");
    let gate = precision >= 0.90 && recall >= 0.60;
    println!(
        "GATE precision>=0.90 AND recall>=0.60: {}",
        if gate {
            "PASS"
        } else {
            "FAIL — escalation #1 (coordinator decides ship/kill)"
        }
    );
    // A few misses each way, to make the number auditable rather than opaque.
    let fp: Vec<_> = ours.difference(oracle).take(5).collect();
    let fn_: Vec<_> = oracle.difference(ours).take(5).collect();
    if !fp.is_empty() {
        println!("sample false positives (ours, not oracle): {fp:?}");
    }
    if !fn_.is_empty() {
        println!("sample false negatives (oracle, not ours): {fn_:?}");
    }
}

fn ratio(num: usize, den: usize) -> f64 {
    if den == 0 {
        0.0
    } else {
        num as f64 / den as f64
    }
}

/// Every directory under `root` holding a `go.mod`, vendored trees excluded —
/// the set of independent `go list` universes this repo contains. A
/// single-module repo yields exactly `[root]`, so its measurement is unchanged.
fn module_dirs(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        if dir.file_name().is_some_and(|n| n == "vendor") {
            return;
        }
        if dir.join("go.mod").is_file() {
            out.push(dir.to_path_buf());
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            {
                walk(&p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

fn rel(root: &Path, p: &Path) -> Option<String> {
    let c = std::fs::canonicalize(p).ok()?;
    Some(c.strip_prefix(root).ok()?.to_string_lossy().into_owned())
}
