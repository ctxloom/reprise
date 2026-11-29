//! What a unit is for — production code, a test body, or test support (spec §5.1 test-code
//! policy). One classification, computed once at extraction from syntax and path alone, and
//! read by the report router (`lib.rs`), the api-profile tier and the stats.
//!
//! The split matters because the two kinds of test code are different findings. A duplicated
//! test **body** is arrange-act-assert repetition: expected, and reported in the test-only
//! section. A duplicated test **helper or fixture** is a missing shared helper — the same
//! refactor a production clone asks for — so it stays in the main report.
//!
//! Shared here: the enum, the combine rule ([`UnitRole::from_evidence`]), the path convention
//! (`lang::path_is_testy`) and the routing predicate ([`is_test_finding`]). Per language: which syntax
//! marks a body and which marks a test context. Every language computes the role from its raw
//! CST node, so the IR and historical extraction paths share one classifier per language.

use serde::{Deserialize, Serialize};

/// The role of one extracted unit. Serialized kebab-case (`production`, `test-support`,
/// `test-body`) in the JSON report's `members[].role` and in the extraction cache.
/// Ordered `Production < TestSupport < TestBody`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum UnitRole {
    /// Code outside any test context.
    #[default]
    Production,
    /// Test-only code that is not itself a test the harness runs: helpers, fixtures, fakes,
    /// builders, skip guards — anything in a test context without a test-harness marker.
    TestSupport,
    /// A function the test harness runs as a test or benchmark (`#[test]`, `TestX(t
    /// *testing.T)`, …).
    TestBody,
}

impl UnitRole {
    /// The combine rule every language shares: a harness marker makes a body; otherwise a test
    /// context makes support; otherwise production. A marker that is only meaningful inside a
    /// test context (Go's `TestX` outside `_test.go`) is the frontend's to gate before calling.
    pub fn from_evidence(body_marker: bool, test_context: bool) -> UnitRole {
        match (body_marker, test_context) {
            (true, _) => UnitRole::TestBody,
            (false, true) => UnitRole::TestSupport,
            (false, false) => UnitRole::Production,
        }
    }

    /// Whether the unit is test code of either kind.
    pub fn is_test_code(self) -> bool {
        self != UnitRole::Production
    }
}

/// Is a finding with these member roles test-only (spec §5.1)? Only when every member is a
/// [`UnitRole::TestBody`]: a duplicated test body is arrange-act-assert repetition, while a
/// duplicated helper or fixture (or any group mixing one with bodies) is a missing shared
/// helper and stays in the main report. An empty member set is not test-only.
pub fn is_test_finding(roles: impl IntoIterator<Item = UnitRole>) -> bool {
    let mut any = false;
    for r in roles {
        if r != UnitRole::TestBody {
            return false;
        }
        any = true;
    }
    any
}

/// Per-role unit counts for `Stats::unit_roles`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct RoleCounts {
    pub production: usize,
    pub test_support: usize,
    pub test_body: usize,
}

impl RoleCounts {
    pub fn of(roles: impl IntoIterator<Item = UnitRole>) -> RoleCounts {
        let mut c = RoleCounts::default();
        for r in roles {
            match r {
                UnitRole::Production => c.production += 1,
                UnitRole::TestSupport => c.test_support += 1,
                UnitRole::TestBody => c.test_body += 1,
            }
        }
        c
    }
}

#[cfg(test)]
#[path = "testrole.test.rs"]
mod tests;
