//! The rendered template (`au::render_template`) shows every compared position. A labelled node
//! with a subtree — a Rust `NativeStmt[macro_invocation]`, a pattern, a typed call — renders its
//! label AND its children, so holes inside it are visible. Presentation only: the template's
//! fingerprint is the merkle hash of the tree, never of this string.

use reprise::au::{anti_unify, render_template};
use reprise::config::Config;
use reprise::intern::LabelInterner;
use reprise::lang::Lang;
use std::sync::Arc;

/// Rendered template of the first unit of `a` anti-unified against the first unit of `b`.
fn template(a: &str, b: &str, lang: Lang) -> (String, usize) {
    let cfg = Config::default();
    let li = Arc::new(LabelInterner::new());
    let ua = reprise::unit::units_from_source_with_interner(a, lang, &cfg, &li);
    let ub = reprise::unit::units_from_source_with_interner(b, lang, &cfg, &li);
    let o = anti_unify(
        ua[0].tree.expect_resident(),
        ub[0].tree.expect_resident(),
        None,
        true,
        &li,
    );
    (render_template(&o.template, &li), o.holes.len())
}

#[test]
fn macro_invocation_argument_hole_renders() {
    let a = "fn f(a: u32, b: u32) -> String { let s = format!(\"{} {}\", a, b); s }";
    let b = "fn g(a: u32, b: u32) -> String { let s = format!(\"{} {}\", a, total(b)); s }";
    let (t, holes) = template(a, b, Lang::Rust);
    eprintln!("{t}");
    assert!(holes >= 1);
    assert!(t.contains("format"), "the macro's name renders: {t}");
    assert!(
        t.contains("⟨h"),
        "the argument hole inside the macro renders: {t}"
    );
}

#[test]
fn macro_name_hole_renders() {
    let a = "fn f(p: u32) { code!(\"x\", p); }";
    let b = "fn g(p: u32) { panic!(\"x\", p); }";
    let (t, holes) = template(a, b, Lang::Rust);
    eprintln!("{t}");
    assert_eq!(holes, 1);
    assert!(
        t.contains("⟨h1⟩"),
        "the differing macro name is a visible hole: {t}"
    );
}

#[test]
fn every_hole_in_the_tree_appears_in_the_rendering() {
    // Match arms with struct patterns and macro bodies: every hole the AU records renders.
    let a = r#"
fn code(&self) -> Code {
    match self {
        Alpha::Missing { path, reason } => code!("alpha.missing", path, reason),
        Alpha::Broken { path, reason } => code!("alpha.broken", path, reason),
    }
}
"#;
    let b = r#"
fn code(&self) -> Code {
    match self {
        Alpha::Missing { path, reason } => panic!("alpha.missing", path, reason),
        Alpha::Broken { path, reason } => vec!["alpha.broken", path, reason],
    }
}
"#;
    let (t, holes) = template(a, b, Lang::Rust);
    eprintln!("{t}");
    assert!(holes >= 2);
    for h in 1..=holes {
        assert!(t.contains(&format!("⟨h{h}⟩")), "hole h{h} is rendered: {t}");
    }
    assert!(
        t.contains("path") && t.contains("reason"),
        "pattern fields render: {t}"
    );
}
