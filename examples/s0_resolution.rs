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
//! harness); Python's importlib oracle is a sibling mode.

use reprise::config::Config;
use reprise::lang::Lang;
use reprise::metrics::{lang as mlang, resolve};
use reprise::source::{ContentSource, FsSource};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let lang_arg = args.next().expect("usage: s0_resolution <lang> <repo>");
    let repo = args.next().expect("usage: s0_resolution <lang> <repo>");
    let root = std::fs::canonicalize(&repo)?;
    // `<lang>-dump` prints every emitted edge as TSV for hand-labelled precision
    // sampling (C and Rust have no automated oracle — §8.5). The dump is the
    // sampling frame; a human resolves a stratified subset independently.
    let (lang, dump) = match lang_arg.as_str() {
        "go" => (Lang::Go, false),
        "python" => (Lang::Python, false),
        "c-dump" => (Lang::C, true),
        "rust-dump" => (Lang::Rust, true),
        other => anyhow::bail!(
            "s0_resolution: lang `{other}` has no automated oracle here (use c-dump/rust-dump for sampling)"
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
