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
//! (`lang::path_is_testy`), and the Rust attribute/`cfg` reader. Per language: which syntax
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

/// Which test code the test-only section takes (`[tests] route`; spec §5.1). Applies when
/// `[tests] mode` separates or excludes test findings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TestRoute {
    /// A finding is test-only when every member is a [`UnitRole::TestBody`]. Duplicated test
    /// helpers and fixtures, and any group mixing them with bodies, stay in the main report.
    #[default]
    Body,
    /// A finding is test-only when every member is test code of either kind.
    Context,
}

impl TestRoute {
    /// Does a member with this role count toward a test-only finding?
    pub fn takes(self, role: UnitRole) -> bool {
        match self {
            TestRoute::Body => role == UnitRole::TestBody,
            TestRoute::Context => role.is_test_code(),
        }
    }

    /// Is a finding with these member roles test-only? (Empty: no.)
    pub fn is_test_finding(self, roles: impl IntoIterator<Item = UnitRole>) -> bool {
        let mut any = false;
        for r in roles {
            if !self.takes(r) {
                return false;
            }
            any = true;
        }
        any
    }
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

// ---- Rust: attributes and `cfg` predicates -------------------------------------------------

/// The path of an outer/inner attribute's text (`#[tokio::test(flavor = "x")]` →
/// `tokio::test`), or None when the text is not an attribute.
fn attr_path(text: &str) -> Option<&str> {
    let t = text.trim();
    let t = t.strip_prefix("#!").or_else(|| t.strip_prefix('#'))?;
    let t = t.trim_start().strip_prefix('[')?.trim_start();
    let end = t
        .find(|c: char| c == '(' || c == ']' || c == '=' || c.is_whitespace())
        .unwrap_or(t.len());
    Some(&t[..end])
}

/// Is this attribute a test-harness marker — one that makes the fn a test or benchmark the
/// harness runs? The path's last segment is `test` (`#[test]`, `#[tokio::test]`,
/// `#[sqlx::test]`, `#[test_log::test]`), `bench`, `rstest`, or `test_case`. `cfg`/`cfg_attr`
/// never are: `#[cfg_attr(test, mutants::skip)]` sits on production fns.
pub(crate) fn rust_attr_is_test_marker(text: &str) -> bool {
    let Some(path) = attr_path(text) else {
        return false;
    };
    let last = path.rsplit("::").next().unwrap_or(path);
    matches!(last, "test" | "bench" | "rstest" | "test_case")
}

/// Does this attribute compile its item only in test builds (or as test support)? True for a
/// `cfg` whose predicate mentions the `test` option outside a `not(..)`: `#[cfg(test)]`,
/// `#[cfg(all(test, unix))]`, `#[cfg(any(test, feature = "test-support"))]`. False for
/// `#[cfg(not(test))]`, `#[cfg(feature = "test-support")]` (a string, not the option) and every
/// `cfg_attr`, which changes attributes, not whether the item exists.
pub(crate) fn rust_attr_is_cfg_test(text: &str) -> bool {
    if attr_path(text) != Some("cfg") {
        return false;
    }
    // Tokenize the predicate: identifiers and single punctuation chars; strings are dropped.
    let mut toks: Vec<&str> = Vec::new();
    let mut rest = text.trim();
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            let end = rest[1..].find('"').map_or(rest.len(), |e| e + 2);
            rest = &rest[end..];
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let end = rest
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .unwrap_or(rest.len());
            toks.push(&rest[..end]);
            rest = &rest[end..];
        } else {
            if !c.is_whitespace() {
                toks.push(&rest[..c.len_utf8()]);
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    // Paren levels, each marked by whether it opened a `not(`.
    let mut nots: Vec<bool> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match *t {
            "(" => nots.push(i > 0 && toks[i - 1] == "not"),
            ")" => {
                nots.pop();
            }
            // The `test` option (not a `test = ..` key), inside the cfg's own parens and
            // outside every `not(..)`.
            "test"
                if toks.get(i + 1) != Some(&"=")
                    && !nots.is_empty()
                    && !nots.iter().any(|&n| n) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// The outer attributes directly attached to `node` (its run of preceding `attribute_item`
/// siblings; doc comments in the run are skipped).
pub(crate) fn rust_outer_attrs<'a>(node: tree_sitter::Node<'a>, src: &'a str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut prev = node.prev_named_sibling();
    while let Some(sib) = prev {
        match sib.kind() {
            "attribute_item" => out.push(sib.utf8_text(src.as_bytes()).unwrap_or_default()),
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        prev = sib.prev_named_sibling();
    }
    out
}

/// Is `node` inside a test-only `cfg` scope: an enclosing item (itself included — `mod`,
/// `impl`, `fn`, `trait`) carrying a `cfg(test)`-style outer attribute, or a file whose inner
/// attributes include `#![cfg(test)]`?
pub(crate) fn rust_in_cfg_test(node: tree_sitter::Node, src: &str) -> bool {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if rust_outer_attrs(n, src)
            .iter()
            .any(|a| rust_attr_is_cfg_test(a))
        {
            return true;
        }
        if n.kind() == "source_file" {
            let mut c = n.walk();
            return n.named_children(&mut c).any(|ch| {
                ch.kind() == "inner_attribute_item"
                    && rust_attr_is_cfg_test(ch.utf8_text(src.as_bytes()).unwrap_or_default())
            });
        }
        cur = n.parent();
    }
    false
}

/// Rust file-name conventions for a file that holds only test code: a `foo.test.rs` sibling
/// loaded with `#[cfg(test)] #[path = "foo.test.rs"] mod tests;`, or the `tests.rs` file of a
/// `mod tests;`. The parent's `#[cfg(test)]` is in another file, so the name is the only
/// signal extraction sees.
pub(crate) fn rust_path_is_test_file(path: &std::path::Path) -> bool {
    let fname = path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or_default();
    fname.ends_with(".test.rs") || fname == "tests.rs"
}

#[cfg(test)]
#[path = "testrole.test.rs"]
mod tests;
