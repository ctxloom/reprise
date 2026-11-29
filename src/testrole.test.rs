use super::*;

#[test]
fn combine_rule() {
    assert_eq!(UnitRole::from_evidence(true, false), UnitRole::TestBody);
    assert_eq!(UnitRole::from_evidence(true, true), UnitRole::TestBody);
    assert_eq!(UnitRole::from_evidence(false, true), UnitRole::TestSupport);
    assert_eq!(UnitRole::from_evidence(false, false), UnitRole::Production);
}

#[test]
fn only_all_body_findings_are_test_only() {
    use UnitRole::*;
    assert!(is_test_finding([TestBody, TestBody]));
    assert!(!is_test_finding([TestBody, TestSupport]));
    assert!(!is_test_finding([TestSupport, TestSupport]));
    assert!(!is_test_finding([TestBody, Production]));
    assert!(!is_test_finding(std::iter::empty()));
}
