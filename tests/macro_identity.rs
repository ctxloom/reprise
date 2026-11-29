//! Rust macro invocations keep their identity in the IR (D74): the macro's name and the
//! token tree's leaves are lowered, unexpanded (D44), so two different macros — or one macro
//! with different non-literal arguments — anti-unify with holes, and identical invocations
//! align hole-free. Pinned because the rendered template prints a `NativeStmt` by its tag
//! alone (`macro_invocation`), which reads as if the content were erased; it is not.

use reprise::au::anti_unify;
use reprise::config::Config;
use reprise::intern::LabelInterner;
use reprise::lang::Lang;
use std::sync::Arc;

/// Holes (and divergence) of the anti-unification of the first unit of `a` against `b`.
fn au(a: &str, b: &str) -> (usize, f64) {
    let cfg = Config::default();
    let li = Arc::new(LabelInterner::new());
    let ua = reprise::unit::units_from_source_with_interner(a, Lang::Rust, &cfg, &li);
    let ub = reprise::unit::units_from_source_with_interner(b, Lang::Rust, &cfg, &li);
    let o = anti_unify(
        ua[0].tree.expect_resident(),
        ub[0].tree.expect_resident(),
        None,
        true,
        &li,
    );
    (o.holes.len(), o.divergence)
}

/// The shape of ctxloom's `Diagnostic::code` tables, with the arms' macros varied.
fn table(macros: [&str; 4]) -> String {
    format!(
        r#"
fn code(&self) -> Code {{
    match self {{
        Alpha::Missing {{ path, reason }} => {}!("alpha.missing.path", path, reason),
        Alpha::Broken {{ path, reason }} => {}!("alpha.broken.path", path, reason),
        Alpha::Stale {{ path, reason }} => {}!("alpha.stale.path", path, reason),
        Alpha::Locked {{ path, reason }} => {}!("alpha.locked.path", path, reason),
    }}
}}
"#,
        macros[0], macros[1], macros[2], macros[3]
    )
}

#[test]
fn different_macros_do_not_align_hole_free() {
    let (holes, div) = au(
        &table(["code", "code", "code", "code"]),
        &table(["panic", "vec", "format", "todo"]),
    );
    assert_eq!(holes, 4, "each differing macro name is a hole");
    assert!(div > 0.0);
}

#[test]
fn same_macro_with_different_arguments_has_holes() {
    let a = "fn f(a: u32, b: u32) -> String { let s = format!(\"{} {}\", a, b); s }";
    let b = "fn g(a: u32, b: u32) -> String { let s = format!(\"{} {}\", a, total(b)); s }";
    let (holes, _) = au(a, b);
    assert!(holes >= 1, "a different argument token is a hole");
}

#[test]
fn identical_macro_invocations_align_hole_free() {
    let t = table(["code", "code", "code", "code"]);
    assert_eq!(au(&t, &t.replace("fn code", "fn kind")), (0, 0.0));
}

/// Literal arguments are bucketed like every other literal (spec §5.2.5): `code!("a")` vs
/// `code!("b")` aligns hole-free. That is literal normalization, not macro erasure.
#[test]
fn macro_literal_arguments_bucket_like_any_literal() {
    let t = table(["code", "code", "code", "code"]);
    assert_eq!(au(&t, &t.replace("alpha.", "beta.")), (0, 0.0));
}
