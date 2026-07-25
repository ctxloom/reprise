use super::*;
use crate::config::Config;
use crate::source::FsSource;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// A repo with two Go packages (one importing the other), a two-file Rust crate,
/// and a TypeScript file. Deliberately multi-language: the partitions must stay
/// separate, and the wave-2 language must be counted rather than scored.
fn multi_lang_repo() -> TempDir {
    let td = TempDir::new().unwrap();
    let r = td.path();

    fs::write(r.join("go.mod"), "module example.com/m\n\ngo 1.22\n").unwrap();
    fs::create_dir_all(r.join("cmd/serve")).unwrap();
    fs::write(
        r.join("cmd/serve/main.go"),
        "package main\n\nimport \"example.com/m/internal/util\"\n\nfunc main() {\n\tutil.Help()\n}\n",
    )
    .unwrap();
    fs::create_dir_all(r.join("internal/util")).unwrap();
    fs::write(
        r.join("internal/util/util.go"),
        "package util\n\nfunc Help() string {\n\treturn \"help\"\n}\n",
    )
    .unwrap();

    fs::write(
        r.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(r.join("src")).unwrap();
    fs::write(
        r.join("src/lib.rs"),
        "mod helper;\n\npub use helper::Helper;\n",
    )
    .unwrap();
    // Two methods over disjoint fields: LCOM4 = 2, the hand-computable answer.
    fs::write(
        r.join("src/helper.rs"),
        "pub struct Helper {\n    a: u32,\n    b: u32,\n}\n\nimpl Helper {\n    pub fn bump_a(&mut self) {\n        self.a += 1;\n    }\n\n    pub fn bump_b(&mut self) {\n        self.b += 1;\n    }\n}\n",
    )
    .unwrap();

    fs::create_dir_all(r.join("web")).unwrap();
    fs::write(
        r.join("web/app.ts"),
        "export function f(): number {\n  return 1;\n}\n",
    )
    .unwrap();

    td
}

fn analyze_fixture(root: &Path) -> MetricsReport {
    let cfg = Config::default();
    analyze(&FsSource::new(root), &cfg).unwrap()
}

fn section<'a>(report: &'a MetricsReport, lang: &str) -> Option<&'a GraphSection> {
    report.graph.iter().find(|s| s.lang == lang)
}

#[test]
fn report_carries_schema_version_one() {
    let td = multi_lang_repo();
    assert_eq!(analyze_fixture(td.path()).schema_version, 1);
}

#[test]
fn go_partition_is_measured_at_package_directory_granularity() {
    // Go's native node is the package DIRECTORY (§4.2), not the file. Stating it
    // in the section is what stops a reader — or WP7's layer comparison — from
    // reading these node names as file paths.
    let td = multi_lang_repo();
    let report = analyze_fixture(td.path());
    let go = section(&report, "go").expect("go partition present");
    assert_eq!(go.node_kind, "package_dir");
    let names: Vec<&str> = go.nodes.iter().map(|n| n.node.as_str()).collect();
    assert!(names.contains(&"cmd/serve"), "nodes: {names:?}");
    assert!(names.contains(&"internal/util"), "nodes: {names:?}");
    assert!(
        !names.contains(&"cmd/serve/main.go"),
        "package-dir partition must not carry file nodes: {names:?}"
    );
}

#[test]
fn go_import_becomes_an_edge_with_afferent_coupling_on_the_target() {
    // cmd/serve imports internal/util: the importer's Ce and the imported
    // package's Ca are the same edge seen from both ends.
    let td = multi_lang_repo();
    let report = analyze_fixture(td.path());
    let go = section(&report, "go").expect("go partition present");
    let importer = go.nodes.iter().find(|n| n.node == "cmd/serve").unwrap();
    let imported = go.nodes.iter().find(|n| n.node == "internal/util").unwrap();
    assert_eq!(importer.ce, 1, "importer efferent coupling");
    assert_eq!(imported.ca, 1, "imported package afferent coupling");
    assert_eq!(go.edge_count, 1);
}

#[test]
fn rust_partition_is_measured_at_file_granularity_with_root_relative_names() {
    // An absolute node name would make the same file a different node in another
    // layer (WP7) — every endpoint is root-relative by §4.2/D58.
    let td = multi_lang_repo();
    let report = analyze_fixture(td.path());
    let rust = section(&report, "rust").expect("rust partition present");
    assert_eq!(rust.node_kind, "file");
    let names: Vec<&str> = rust.nodes.iter().map(|n| n.node.as_str()).collect();
    assert!(names.contains(&"src/lib.rs"), "nodes: {names:?}");
    assert!(names.contains(&"src/helper.rs"), "nodes: {names:?}");
    assert!(
        names.iter().all(|n| !n.starts_with('/')),
        "node names must be root-relative: {names:?}"
    );
}

#[test]
fn partitions_never_pool_across_languages() {
    // One section per language, each its own node space. A pooled section would
    // be the universal-IR trap wearing a report's clothes.
    let td = multi_lang_repo();
    let report = analyze_fixture(td.path());
    let langs: Vec<&str> = report.graph.iter().map(|s| s.lang.as_str()).collect();
    let mut sorted = langs.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        langs.len(),
        "one section per language: {langs:?}"
    );
    assert!(langs.contains(&"go") && langs.contains(&"rust"));
}

#[test]
fn a_wave_two_language_is_counted_unsupported_and_gets_no_graph_section() {
    // The failure this prevents: TypeScript files extract to empty facts, which
    // would render as a perfectly cohesive, zero-coupling partition — a fake
    // clean bill of health. It must appear as "not covered" instead.
    let td = multi_lang_repo();
    let report = analyze_fixture(td.path());
    let ts = report
        .stats
        .unsupported_files_by_lang
        .iter()
        .find(|(l, _)| l == "typescript");
    assert_eq!(ts.map(|(_, n)| *n), Some(1), "typescript file counted");
    assert!(
        section(&report, "typescript").is_none(),
        "an unsupported language must not get a scored graph section"
    );
}

#[test]
fn cohesion_records_carry_file_language_and_the_file_local_scope() {
    let td = multi_lang_repo();
    let report = analyze_fixture(td.path());
    let helper = report
        .cohesion
        .iter()
        .find(|c| c.container == "Helper")
        .expect("Helper cohesion record");
    assert_eq!(helper.file, "src/helper.rs");
    assert_eq!(helper.lang, "rust");
    assert_eq!(helper.scope, "file");
    assert_eq!(helper.methods, 2);
    // bump_a touches only `a`, bump_b only `b`: two disjoint components.
    assert_eq!(helper.lcom4, Some(2));
}

#[test]
fn report_serializes_to_json() {
    let td = multi_lang_repo();
    let json = serde_json::to_string(&analyze_fixture(td.path())).unwrap();
    assert!(json.contains("\"schema_version\":1"));
    assert!(json.contains("package_dir"));
}

#[test]
fn two_runs_over_the_same_tree_produce_identical_reports() {
    // Node ids are interned from hash-map iteration unless something orders
    // them. A report that reshuffles run to run cannot be diffed across
    // commits, which is the entire point of WP6's series.
    let td = multi_lang_repo();
    let a = serde_json::to_string(&analyze_fixture(td.path())).unwrap();
    let b = serde_json::to_string(&analyze_fixture(td.path())).unwrap();
    assert_eq!(a, b);
}

#[test]
fn types_declared_is_visible_so_a_zero_abstractness_reads_as_structural() {
    // Martin's A is 0 both for "declares only concrete types" and for "declares
    // no types at all" (C's normal state). Without the raw count the report
    // cannot tell those apart, and C looks maximally concrete rather than
    // unmeasured.
    let td = multi_lang_repo();
    let report = analyze_fixture(td.path());
    let rust = section(&report, "rust").expect("rust partition present");
    let helper = rust
        .nodes
        .iter()
        .find(|n| n.node == "src/helper.rs")
        .unwrap();
    assert_eq!(
        helper.types_declared,
        helper.abstract_types + helper.concrete_types
    );
    assert!(
        helper.types_declared > 0,
        "Helper struct is a declared type"
    );
}
