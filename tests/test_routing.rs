//! Test-code routing (spec §5.1; `reprise::testrole`). A finding goes to the test-only section
//! only when every member is a test BODY; duplicated test helpers and fixtures are missing
//! shared helpers and stay in the main report, as does any group mixing them with bodies.
//! Rust test context is a testy path, a `foo.test.rs` / `tests.rs` file, or an enclosing
//! `cfg(test)` item; a test body is a fn carrying a harness attribute.

mod common;

use common::unit_roles;
use reprise::config::Config;
use reprise::lang::Lang;
use reprise::report::ScanReport;
use reprise::testrole::{TestRoute, UnitRole};
use std::fs;
use tempfile::TempDir;

/// A body large enough that two renamed copies form an exact-normalized group.
fn body(name: &str, attrs: &str) -> String {
    format!(
        "{attrs}\nfn {name}(input: &[u32]) -> u32 {{\n    let mut total = 0;\n    for x in input {{\n        if *x % 3 == 0 {{\n            total += x * 2;\n        }} else if *x % 5 == 0 {{\n            total += x + 7;\n        }} else {{\n            total -= 1;\n        }}\n    }}\n    let label = format!(\"total {{}} of {{}}\", total, input.len());\n    println!(\"{{}}\", label);\n    assert!(total < 100_000, \"overflowed: {{}}\", label);\n    total\n}}\n"
    )
}

fn scan_files(files: &[(&str, String)], cfg: &Config) -> ScanReport {
    let dir = TempDir::new().unwrap();
    for (path, src) in files {
        let p = dir.path().join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, src).unwrap();
    }
    reprise::scan(dir.path(), cfg).unwrap()
}

/// Which section holds a group whose member names are exactly `names`.
fn section_of(r: &ScanReport, names: &[&str]) -> &'static str {
    let mut want: Vec<&str> = names.to_vec();
    want.sort_unstable();
    let has = |gs: &[reprise::report::Group]| {
        gs.iter().any(|g| {
            let mut got: Vec<&str> = g.members.iter().map(|m| m.name.as_str()).collect();
            got.sort_unstable();
            got.dedup();
            got == want
        })
    };
    if has(&r.groups) {
        "main"
    } else if has(&r.test_groups) {
        "test"
    } else {
        "absent"
    }
}

fn in_cfg_test_mod(items: &str) -> String {
    format!(
        "pub fn lib_entry() -> u32 {{ 1 }}\n\n#[cfg(test)]\nmod tests {{\n    use super::*;\n{items}}}\n"
    )
}

#[test]
fn duplicated_test_bodies_go_to_the_test_section() {
    let r = scan_files(
        &[
            ("src/a.rs", in_cfg_test_mod(&body("sums_a", "#[test]"))),
            (
                "src/b.rs",
                in_cfg_test_mod(&body("sums_b", "#[tokio::test]")),
            ),
        ],
        &Config::default(),
    );
    assert_eq!(section_of(&r, &["sums_a", "sums_b"]), "test");
}

#[test]
fn duplicated_helpers_in_cfg_test_mods_stay_in_main() {
    let r = scan_files(
        &[
            ("src/a.rs", in_cfg_test_mod(&body("helper_a", ""))),
            ("src/b.rs", in_cfg_test_mod(&body("helper_b", ""))),
        ],
        &Config::default(),
    );
    assert_eq!(section_of(&r, &["helper_a", "helper_b"]), "main");
}

#[test]
fn duplicated_helpers_in_test_rs_siblings_stay_in_main() {
    let r = scan_files(
        &[
            (
                "src/a.test.rs",
                format!("use super::*;\n{}", body("runs_a", "")),
            ),
            (
                "src/b.test.rs",
                format!("use super::*;\n{}", body("runs_b", "")),
            ),
        ],
        &Config::default(),
    );
    assert_eq!(section_of(&r, &["runs_a", "runs_b"]), "main");
}

#[test]
fn duplicated_helpers_under_a_tests_dir_stay_in_main() {
    let r = scan_files(
        &[
            ("tests/a.rs", body("fixture_a", "")),
            ("tests/b.rs", body("fixture_b", "")),
        ],
        &Config::default(),
    );
    assert_eq!(section_of(&r, &["fixture_a", "fixture_b"]), "main");
}

#[test]
fn a_body_duplicating_a_helper_stays_in_main() {
    let r = scan_files(
        &[
            (
                "src/a.rs",
                in_cfg_test_mod(&body("checks_inline", "#[test]")),
            ),
            ("src/b.rs", in_cfg_test_mod(&body("shared_check", ""))),
        ],
        &Config::default(),
    );
    assert_eq!(section_of(&r, &["checks_inline", "shared_check"]), "main");
}

#[test]
fn cfg_attr_test_on_production_code_is_production() {
    let r = scan_files(
        &[
            (
                "src/a.rs",
                body("confirm_a", "#[cfg_attr(test, mutants::skip)]"),
            ),
            (
                "src/b.rs",
                body("confirm_b", "#[cfg_attr(test, mutants::skip)]"),
            ),
        ],
        &Config::default(),
    );
    assert_eq!(section_of(&r, &["confirm_a", "confirm_b"]), "main");
}

#[test]
fn context_route_sends_helpers_to_the_test_section() {
    let mut cfg = Config::default();
    cfg.tests.route = TestRoute::Context;
    let r = scan_files(
        &[
            ("src/a.rs", in_cfg_test_mod(&body("helper_a", ""))),
            ("src/b.rs", in_cfg_test_mod(&body("helper_b", ""))),
        ],
        &cfg,
    );
    assert_eq!(section_of(&r, &["helper_a", "helper_b"]), "test");
}

#[test]
fn rust_roles_in_a_cfg_test_mod() {
    let src = "fn prod() -> u32 { 1 }\n\
        #[cfg_attr(test, mutants::skip)]\nfn prod_skipped() -> u32 { 2 }\n\
        fn test_named_prod() -> u32 { 3 }\n\
        #[cfg(not(test))]\nfn not_test() -> u32 { 4 }\n\
        #[cfg(test)]\nfn cfg_test_helper() -> u32 { 5 }\n\
        #[cfg(test)]\nmod tests {\n    use super::*;\n    fn helper() -> u32 { 6 }\n    #[test]\n    fn body() { assert_eq!(helper(), 6); }\n    /// doc\n    #[tokio::test]\n    async fn tokio_body() { fn nested() {} nested(); }\n}\n\
        #[cfg(any(test, feature = \"test-support\"))]\npub mod fakes {\n    pub fn fake() -> u32 { 7 }\n}\n";
    let roles = unit_roles(src, "src/lib.rs", Lang::Rust);
    let role = |n: &str| roles.iter().find(|(name, _)| name == n).unwrap().1;
    assert_eq!(role("prod"), UnitRole::Production);
    assert_eq!(role("prod_skipped"), UnitRole::Production);
    assert_eq!(role("test_named_prod"), UnitRole::Production);
    assert_eq!(role("not_test"), UnitRole::Production);
    assert_eq!(role("cfg_test_helper"), UnitRole::TestSupport);
    assert_eq!(role("helper"), UnitRole::TestSupport);
    assert_eq!(role("body"), UnitRole::TestBody);
    assert_eq!(role("tokio_body"), UnitRole::TestBody);
    assert_eq!(role("nested"), UnitRole::TestSupport);
    assert_eq!(role("fake"), UnitRole::TestSupport);
}

#[test]
fn rust_roles_from_the_file() {
    let src = "use super::*;\nfn helper() -> u32 { 1 }\n#[test]\nfn body() {}\n";
    for path in ["src/foo.test.rs", "src/foo/tests.rs", "tests/it.rs"] {
        let roles = unit_roles(src, path, Lang::Rust);
        assert_eq!(roles[0], ("helper".into(), UnitRole::TestSupport), "{path}");
        assert_eq!(roles[1], ("body".into(), UnitRole::TestBody), "{path}");
    }
    let inner = "#![cfg(test)]\nfn helper() -> u32 { 1 }\n";
    assert_eq!(
        unit_roles(inner, "src/x.rs", Lang::Rust)[0].1,
        UnitRole::TestSupport
    );
    assert_eq!(
        unit_roles("fn helper() -> u32 { 1 }\n", "src/contest.rs", Lang::Rust)[0].1,
        UnitRole::Production
    );
}

#[test]
fn members_carry_their_role() {
    let r = scan_files(
        &[
            (
                "src/a.rs",
                in_cfg_test_mod(&body("checks_inline", "#[test]")),
            ),
            ("src/b.rs", in_cfg_test_mod(&body("shared_check", ""))),
        ],
        &Config::default(),
    );
    let g = r
        .groups
        .iter()
        .find(|g| g.members.iter().any(|m| m.name == "shared_check"))
        .expect("mixed group in main");
    let role = |n: &str| g.members.iter().find(|m| m.name == n).unwrap().role;
    assert_eq!(role("checks_inline"), UnitRole::TestBody);
    assert_eq!(role("shared_check"), UnitRole::TestSupport);
}
