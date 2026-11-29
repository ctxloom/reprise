use super::*;

#[test]
fn harness_markers_are_test_bodies() {
    for a in [
        "#[test]",
        "#[tokio::test]",
        "#[tokio::test(flavor = \"multi_thread\")]",
        "#[sqlx::test]",
        "#[test_log::test]",
        "#[bench]",
        "#[rstest]",
        "#[test_case(1, 2)]",
    ] {
        assert!(rust_attr_is_test_marker(a), "{a}");
    }
}

#[test]
fn cfg_and_cfg_attr_are_never_harness_markers() {
    for a in [
        "#[cfg(test)]",
        "#[cfg_attr(test, mutants::skip)]",
        "#[cfg(feature = \"test-support\")]",
        "#[allow(dead_code)]",
        "#[must_use]",
        "#[testing::fixture]",
    ] {
        assert!(!rust_attr_is_test_marker(a), "{a}");
    }
}

#[test]
fn cfg_test_predicates() {
    for a in [
        "#[cfg(test)]",
        "#[cfg(all(test, unix))]",
        "#[cfg(any(test, feature = \"test-support\"))]",
        "#![cfg(test)]",
        "#[cfg( test )]",
    ] {
        assert!(rust_attr_is_cfg_test(a), "{a}");
    }
    for a in [
        "#[cfg(not(test))]",
        "#[cfg(all(unix, not(test)))]",
        "#[cfg(feature = \"test\")]",
        "#[cfg(feature = \"test-support\")]",
        "#[cfg_attr(test, mutants::skip)]",
        "#[test]",
        "#[cfg(unix)]",
    ] {
        assert!(!rust_attr_is_cfg_test(a), "{a}");
    }
}

#[test]
fn test_file_names() {
    use std::path::Path;
    assert!(rust_path_is_test_file(Path::new("src/foo.test.rs")));
    assert!(rust_path_is_test_file(Path::new("src/foo/tests.rs")));
    assert!(!rust_path_is_test_file(Path::new("src/foo.rs")));
    assert!(!rust_path_is_test_file(Path::new("src/contest.rs")));
    assert!(!rust_path_is_test_file(Path::new("src/test_util.rs")));
}

#[test]
fn combine_rule() {
    assert_eq!(UnitRole::from_evidence(true, false), UnitRole::TestBody);
    assert_eq!(UnitRole::from_evidence(true, true), UnitRole::TestBody);
    assert_eq!(UnitRole::from_evidence(false, true), UnitRole::TestSupport);
    assert_eq!(UnitRole::from_evidence(false, false), UnitRole::Production);
}

#[test]
fn routes() {
    use UnitRole::*;
    assert!(TestRoute::Body.is_test_finding([TestBody, TestBody]));
    assert!(!TestRoute::Body.is_test_finding([TestBody, TestSupport]));
    assert!(!TestRoute::Body.is_test_finding([TestSupport, TestSupport]));
    assert!(TestRoute::Context.is_test_finding([TestBody, TestSupport]));
    assert!(!TestRoute::Context.is_test_finding([TestBody, Production]));
    assert!(!TestRoute::Body.is_test_finding(std::iter::empty()));
}
