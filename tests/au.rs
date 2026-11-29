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
    let ir = cfg.normalize.normalizer == reprise::config::Normalizer::Ir
        && reprise::frontend::has_ir_frontend(lang);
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
