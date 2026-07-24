//! WP3 hard gate (spec §7.3): on the `benches/corpus` wave-1 repos, the
//! import extractor must process every file without panicking, and total
//! `ImportFact`s must be nonzero per language. A zero here is a wiring bug,
//! not a result — the extractor tables themselves are licensed by the
//! reflection conformance gate colocated with each `src/metrics/lang/*.rs`.
//!
//! `just test` must not require submodules (ground rule 6 of the metrics
//! plan): if none of the wave-1 corpus directories are checked out, this
//! test skips with a message instead of failing.

use reprise::lang::Lang;
use reprise::metrics::lang as metrics_lang;
use std::path::{Path, PathBuf};

/// One wave-1 corpus repo: its checkout dir, `Lang`, and any subpath to
/// exclude (redis's `deps/` is vendored third-party code — §5.1).
struct Corpus {
    dir: &'static str,
    lang: Lang,
    exclude_subdir: Option<&'static str>,
}

/// Both repos per wave-1 language (§8.1's Stage-B "≥2 corpus repos" rule),
/// mirroring `tests/metrics_cohesion_corpus.rs` but including the
/// second-repo additions (§5.1: cobra for Go, curl for C).
const WAVE1_CORPORA: &[Corpus] = &[
    Corpus {
        dir: "benches/corpus/ripgrep",
        lang: Lang::Rust,
        exclude_subdir: None,
    },
    Corpus {
        dir: "benches/corpus/serde",
        lang: Lang::Rust,
        exclude_subdir: None,
    },
    Corpus {
        dir: "benches/corpus/flask",
        lang: Lang::Python,
        exclude_subdir: None,
    },
    Corpus {
        dir: "benches/corpus/click",
        lang: Lang::Python,
        exclude_subdir: None,
    },
    Corpus {
        dir: "benches/corpus/gin",
        lang: Lang::Go,
        exclude_subdir: None,
    },
    Corpus {
        dir: "benches/corpus/cobra",
        lang: Lang::Go,
        exclude_subdir: None,
    },
    Corpus {
        dir: "benches/corpus/redis",
        lang: Lang::C,
        exclude_subdir: Some("deps"),
    },
    Corpus {
        dir: "benches/corpus/curl",
        lang: Lang::C,
        exclude_subdir: None,
    },
];

fn collect_files(root: &Path, lang: Lang, exclude_subdir: Option<&str>, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if Some(name.as_ref()) == exclude_subdir {
                continue;
            }
            collect_files(&path, lang, exclude_subdir, out);
        } else if Lang::from_path(&path) == Some(lang) {
            out.push(path);
        }
    }
}

#[test]
fn wave1_corpus_extracts_without_panicking_and_finds_import_data() {
    let mut any_corpus_present = false;
    let mut imports_by_lang: Vec<(&str, u64)> = Vec::new();

    for corpus in WAVE1_CORPORA {
        let root = Path::new(corpus.dir);
        if !root.is_dir() {
            continue;
        }
        any_corpus_present = true;

        let mut files = Vec::new();
        collect_files(root, corpus.lang, corpus.exclude_subdir, &mut files);
        assert!(
            !files.is_empty(),
            "{} is checked out but yielded zero {:?} files — check the exclude/extension logic",
            corpus.dir,
            corpus.lang
        );

        let mut imports = 0u64;
        for path in &files {
            let Ok(src) = std::fs::read_to_string(path) else {
                continue; // unreadable (binary, permissions) — not this gate's concern
            };
            // The gate: extraction must never panic on real-world input.
            let facts = metrics_lang::extract(path, &src, corpus.lang);
            imports += facts.imports.len() as u64;
        }

        let lang_name = corpus.lang.name();
        if let Some(entry) = imports_by_lang.iter_mut().find(|(n, _)| *n == lang_name) {
            entry.1 += imports;
        } else {
            imports_by_lang.push((lang_name, imports));
        }
    }

    if !any_corpus_present {
        eprintln!(
            "skipping wave1_corpus_extracts_without_panicking_and_finds_import_data: \
             no benches/corpus wave-1 repos are checked out (run `just corpus-fetch` to \
             exercise this gate)"
        );
        return;
    }

    for (lang_name, total) in &imports_by_lang {
        // Visible under `cargo test -- --nocapture`: the denominator this
        // hard gate is checked against, and the number S0.1 will later
        // divide its accuracy claims by.
        eprintln!("{lang_name}: {total} ImportFacts across its checked-out corpus repos");
        assert!(
            *total > 0,
            "{lang_name}: zero imports found across its checked-out corpus repos — \
             a zero here is a wiring bug, not a result (spec §7.3 hard gate)"
        );
    }
}
