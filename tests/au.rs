//! Anti-unification soundness (spec §5.6). Regression guard for the
//! address-keyed `node_info` memo in `src/au.rs`: the memo is keyed by node
//! POINTER, sound only while every node it sees is borrowed from one of the two
//! immovable input trees. `flatten_operands` used to `clone` the operands of a
//! commutative chain into a transient `Vec`; once that `Vec` freed, the memo
//! still held entries keyed on the freed addresses, and the allocator handed the
//! same address to the NEXT chain's operands — so a later lookup returned a hash
//! and token-count computed for a DIFFERENT node. The corruption is
//! allocator-nondeterministic (tcache address reuse), hence the loop below.

use reprise::config::Config;
use reprise::lang::Lang;

/// Two 3-operand commutative (`+`) chains in a single unit — the exact trigger:
/// chain 1's flattened operands free, chain 2's reuse their addresses. Chain
/// tails differ (`c`/`f` leaves vs the 4-node `x*y` subtree) so a stale hit is
/// observable as an inflated hole token count.
const A: &str =
    "def g(a, b, c, d, e, f):\n    r = a + b + c\n    s = d + e + f\n    return r + s\n";
const B: &str = "def g(a, b, c, d, e, f, x, y):\n    r = a + b + x * y\n    s = d + e + x * y\n    return r + s\n";

#[test]
fn two_commutative_chains_anti_unify_is_sound_and_stable() {
    // Ground truth (sound memo == no memo): one param-list gap hole plus one
    // `leaf vs x*y` hole per chain. `x*y` is a 4-node subtree (binop + 2 leaves
    // + operator token); the leaf is 1 node. Divergence = 12 / (2*28).
    assert_sound_and_stable(Lang::Python, A, B, &[(0, 2), (1, 4), (1, 4)], 12.0 / 56.0);
}

/// The same trigger in TypeScript, which has no IR frontend, so anti_unify runs with the
/// historical `LanguageProfile` as its structural oracle. Ground truth: the same `leaf vs x*y`
/// hole (1 vs 4 nodes) per chain; the historical param list adds no counted hole. Divergence
/// = (5 + 5) / 2 over a 28-node template (measured on the first, cold iteration).
const TS_HOLES: [(u32, u32); 2] = [(1, 4), (1, 4)];
const TS_DIV: f64 = 5.0 / 28.0;
const TS_A: &str = "function g(a: number, b: number, c: number, d: number, e: number, f: number): number {\n  const r = a + b + c;\n  const s = d + e + f;\n  return r + s;\n}\n";
const TS_B: &str = "function g(a: number, b: number, c: number, d: number, e: number, f: number, x: number, y: number): number {\n  const r = a + b + x * y;\n  const s = d + e + x * y;\n  return r + s;\n}\n";

#[test]
fn two_commutative_chains_anti_unify_is_sound_and_stable_historical_profile() {
    assert_sound_and_stable(Lang::TypeScript, TS_A, TS_B, &TS_HOLES, TS_DIV);
}

fn assert_sound_and_stable(
    lang: Lang,
    a: &str,
    b: &str,
    expected_holes: &[(u32, u32)],
    expected_div: f64,
) {
    let cfg = Config::default();
    // Interning-id-conversion WP: `ua`/`ub` must be interned into the SAME
    // `LabelInterner` — `anti_unify` below compares their `Label`s directly (not
    // just opaque fingerprints), and an `LSym` id is only meaningful relative to
    // the interner that minted it.
    let label_interner = reprise::intern::LabelInterner::new();
    let ua =
        reprise::unit::units_from_source_with_interner(a, lang, &cfg, &label_interner).remove(0);
    let ub =
        reprise::unit::units_from_source_with_interner(b, lang, &cfg, &label_interner).remove(0);
    let ir = reprise::frontend::has_ir_frontend(lang);
    // A profile is required only on the historical path; the IR path passes `None`.
    let profile = (!ir).then(|| lang.profile());

    // The stale-memo corruption is nondeterministic in the allocator; loop so a
    // corrupting layout is hit with overwhelming probability on the old code.
    for iter in 0..500 {
        let o = reprise::au::anti_unify(
            ua.tree.expect_resident(),
            ub.tree.expect_resident(),
            profile,
            ir,
            &label_interner,
        );

        let mut holes: Vec<(u32, u32)> = o.holes.iter().map(|h| (h.tokens_a, h.tokens_b)).collect();
        holes.sort_unstable();
        assert_eq!(
            holes, expected_holes,
            "iter {iter}: hole token counts corrupted (stale address-keyed memo). \
             div={:.4}",
            o.divergence,
        );
        assert!(
            (o.divergence - expected_div).abs() < 1e-9,
            "iter {iter}: divergence {:.6} != expected {expected_div:.6}",
            o.divergence,
        );
        assert!(o.factorable, "iter {iter}: factorable flipped");
    }
}

// ---------- Local↔Local holes are zero-cost only when CONSISTENT (D14) ----------
//
// D14 exempts "consistent Local↔Local leaf pairs" — alpha-renaming — from divergence and the hole
// budget. A swap of two locals' roles (`total < count` vs `count < total`, which is also what A1
// orientation makes of `total > count`) is NOT a renaming: the same locals align as themselves
// everywhere else in the unit. Opposite comparisons must cost a counted hole. The check
// (`au::count_inconsistent_renames`) counts a use-site rename hole unless the aligned use-site
// locals form a bijection; it needs locals numbered per binding (D87).

/// AU of the single units of `a` and `b` under the default config: `(divergence, counted holes)`.
fn au_cost(lang: Lang, a: &str, b: &str) -> (f64, usize) {
    let cfg = Config::default();
    let li = reprise::intern::LabelInterner::new();
    let ua = reprise::unit::units_from_source_with_interner(a, lang, &cfg, &li).remove(0);
    let ub = reprise::unit::units_from_source_with_interner(b, lang, &cfg, &li).remove(0);
    let ir = reprise::frontend::has_ir_frontend(lang);
    let profile = (!ir).then(|| lang.profile());
    let o = reprise::au::anti_unify(
        ua.tree.expect_resident(),
        ub.tree.expect_resident(),
        profile,
        ir,
        &li,
    );
    (o.divergence, o.holes.len())
}

fn py_cmp(cmp: &str) -> String {
    format!(
        "def check(records, count):\n    total = 0\n    for r in records:\n        total += r.size\n    ok = {cmp}\n    log(total, count)\n    return ok\n"
    )
}

fn rs_unit(stmt: &str) -> String {
    format!(
        "fn check(records: &[Rec], count: usize) -> bool {{\n    let mut total = 0;\n    let record = records[0];\n    for r in records {{\n        total += r.size;\n    }}\n    {stmt}\n    log(total, count, record);\n    ok\n}}\n"
    )
}

fn assert_diverges(lang: Lang, a: &str, b: &str) {
    let (div, holes) = au_cost(lang, a, b);
    assert!(
        div > 0.0 && holes >= 1,
        "opposite code anti-unified as identical: div {div:.4}, {holes} counted holes\n--- a\n{a}--- b\n{b}"
    );
}

#[test]
fn python_opposite_comparison_is_a_counted_hole() {
    assert_diverges(
        Lang::Python,
        &py_cmp("total < count"),
        &py_cmp("total > count"),
    );
}

#[test]
fn python_swapped_comparison_operands_are_a_counted_hole() {
    // No `>` anywhere: the swap alone, without A1 orientation, is the trigger.
    assert_diverges(
        Lang::Python,
        &py_cmp("total < count"),
        &py_cmp("count < total"),
    );
}

#[test]
fn rust_opposite_comparison_is_a_counted_hole() {
    assert_diverges(
        Lang::Rust,
        &rs_unit("let ok = total < count;"),
        &rs_unit("let ok = total > count;"),
    );
}

/// A shared and a mutable borrow are different operators (D86): `&x` lowers to `Unop{&, x}` and
/// `&mut x` to `Unop{&mut, x}`, so the difference costs one hole. (The `get`/`get_mut`
/// duplication is the usual real case: same body, different borrow.)
#[test]
fn rust_shared_vs_mutable_borrow_is_a_counted_hole() {
    assert_diverges(
        Lang::Rust,
        &rs_unit("let ok = &record;"),
        &rs_unit("let ok = &mut record;"),
    );
}

/// The plan's own invariant, at the AU level: the SAME comparison spelled two ways is identical.
#[test]
fn python_same_comparison_two_spellings_stays_zero_cost() {
    assert_eq!(
        au_cost(
            Lang::Python,
            &py_cmp("total > count"),
            &py_cmp("count < total")
        ),
        (0.0, 0)
    );
}

/// D14's purpose survives: a positional-index cascade (one extra local declared up front shifts
/// every later local's index) is a CONSISTENT renaming and costs only the inserted statement.
#[test]
fn python_positional_cascade_renames_stay_zero_cost() {
    let a = py_cmp("total < count");
    let b = a.replace("    total = 0\n", "    seen = 0\n    total = 0\n");
    let (_, holes) = au_cost(Lang::Python, &a, &b);
    assert_eq!(holes, 1, "only the inserted `seen = 0` may cost a hole");
}

/// The shadowing case D87's binding numbering exists for, at the AU level: a rebinding of the
/// same name (`let text = …; let text = text.join(…)`) against a fresh name (`let block = …;
/// let text = block.join(…)`) is a consistent rename and costs nothing. Per-name numbering
/// gave the two `text` bindings one index, so the consistency check saw that local mapped to
/// two (ctxloom's `message_vars`, dogfood g31).
#[test]
fn rust_shadowed_rebinding_vs_fresh_name_is_a_free_rename() {
    let a = rs_unit(
        "let text = records.to_vec();\n    let text = text.join(\",\");\n    let ok = text.len() < count;",
    );
    let b = a
        .replace("let text = records", "let block = records")
        .replace("let text = text.join", "let text = block.join");
    assert_eq!(au_cost(Lang::Rust, &a, &b), (0.0, 0));
}

/// The bijection catches a swap with NO exact anchor: an offset of two leading parameters
/// shifts every index, so no local aligns with itself, and `put(a, b); put(b, a)` against
/// `put(c, d); put(c, d)` maps each local to two. The consistent counterpart costs only the
/// parameter gap.
#[test]
fn python_swap_under_a_positional_cascade_is_counted() {
    let a = "def f(a, b):\n    put(a, b)\n    put(b, a)\n";
    let swapped = "def f(z, w, c, d):\n    put(c, d)\n    put(c, d)\n";
    let renamed = "def f(z, w, c, d):\n    put(c, d)\n    put(d, c)\n";
    let (_, consistent) = au_cost(Lang::Python, a, renamed);
    let (_, swap) = au_cost(Lang::Python, a, swapped);
    assert_eq!(
        consistent, 1,
        "a consistent rename costs only the parameter gap"
    );
    assert!(
        swap > consistent,
        "the swap must cost more than the gap: {swap}"
    );
}
