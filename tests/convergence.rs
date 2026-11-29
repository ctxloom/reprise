//! Phase-1 convergence contract (spec §5.2 steps 1/4/5, §5.5.1):
//! Type-1/Type-2 variants must produce equal exact structural hashes;
//! genuinely different code must not.

use reprise::lang::Lang;

mod common;
use common::fp;

// ---------- Type-1: whitespace + comments ----------

#[test]
fn rust_type1_comments_and_whitespace_converge() {
    let a = r#"
fn total(xs: &[i64], floor: i64) -> i64 {
    let mut acc = 0;
    for x in xs {
        if *x > floor {
            acc += x;
        }
    }
    acc
}
"#;
    let b = r#"
// Computes a running total.
fn total(xs: &[i64], floor: i64) -> i64 {

    let mut acc = 0; // accumulator

    for x in xs {
        /* skip small values */
        if *x > floor {
            acc += x;
        }
    }
    acc
}
"#;
    assert_eq!(fp(a, Lang::Rust), fp(b, Lang::Rust));
}

#[test]
fn python_type1_comments_and_whitespace_converge() {
    let a = "def total(xs, floor):\n    acc = 0\n    for x in xs:\n        if x > floor:\n            acc += x\n    return acc\n";
    let b = "def total(xs, floor):\n    # accumulator\n    acc = 0\n\n    for x in xs:\n\n        if x > floor:  # skip small values\n            acc += x\n    return acc\n";
    assert_eq!(fp(a, Lang::Python), fp(b, Lang::Python));
}

// ---------- Type-2: identifier renames (incl. unit name) ----------

#[test]
fn rust_type2_rename_converges() {
    let a = r#"
fn total(xs: &[i64], floor: i64) -> i64 {
    let mut acc = 0;
    for x in xs {
        if *x > floor {
            acc += x;
        }
    }
    acc
}
"#;
    let b = r#"
fn sum_above(values: &[i64], cutoff: i64) -> i64 {
    let mut result = 0;
    for v in values {
        if *v > cutoff {
            result += v;
        }
    }
    result
}
"#;
    assert_eq!(fp(a, Lang::Rust), fp(b, Lang::Rust));
}

#[test]
fn python_type2_rename_converges() {
    let a = "def total(xs, floor):\n    acc = 0\n    for x in xs:\n        if x > floor:\n            acc += x\n    return acc\n";
    let b = "def sum_above(values, cutoff):\n    result = 0\n    for v in values:\n        if v > cutoff:\n            result += v\n    return result\n";
    assert_eq!(fp(a, Lang::Python), fp(b, Lang::Python));
}

// ---------- Type-2: literal changes (non-keep-list) ----------

#[test]
fn rust_type2_literals_converge() {
    let a = r#"fn label(n: i64) -> &'static str { if n > 90 { "hot" } else { "cold" } }"#;
    let b = r#"fn label(n: i64) -> &'static str { if n > 40 { "warm" } else { "chilly" } }"#;
    assert_eq!(fp(a, Lang::Rust), fp(b, Lang::Rust));
}

#[test]
fn python_type2_literals_converge() {
    let a = "def label(n):\n    if n > 90:\n        return \"hot\"\n    return \"cold\"\n";
    let b = "def label(n):\n    if n > 40:\n        return \"warm\"\n    return \"chilly\"\n";
    assert_eq!(fp(a, Lang::Python), fp(b, Lang::Python));
}

// ---------- Keep-list literals ARE structural (spec §5.2.5) ----------

#[test]
fn keep_list_literal_change_diverges() {
    // 0 vs 1 as the accumulator seed: keep-list identity must survive abstraction.
    let a = "def f(xs):\n    acc = 0\n    for x in xs:\n        acc += x\n    return acc\n";
    let b = "def f(xs):\n    acc = 1\n    for x in xs:\n        acc += x\n    return acc\n";
    assert_ne!(fp(a, Lang::Python), fp(b, Lang::Python));
}

// ---------- External call names are semantic (spec §5.2.4 exception) ----------

#[test]
fn external_callee_change_diverges() {
    let a = "def f(xs):\n    out = []\n    for x in xs:\n        out.append(parse(x))\n    return out\n";
    let b = "def f(xs):\n    out = []\n    for x in xs:\n        out.append(render(x))\n    return out\n";
    assert_ne!(fp(a, Lang::Python), fp(b, Lang::Python));
}

// ---------- Different structure diverges ----------

#[test]
fn structural_change_diverges() {
    let a = r#"
fn f(xs: &[i64]) -> i64 {
    let mut acc = 0;
    for x in xs {
        acc += x;
    }
    acc
}
"#;
    let b = r#"
fn f(xs: &[i64]) -> i64 {
    let mut acc = 0;
    for x in xs {
        if *x > 0 {
            acc += x;
        }
    }
    acc
}
"#;
    assert_ne!(fp(a, Lang::Rust), fp(b, Lang::Rust));
}

// ---------- Operators are structural ----------

#[test]
fn operator_change_diverges() {
    let a = "def f(a, b):\n    if a > b:\n        return a - b\n    return b - a\n";
    let b = "def f(a, b):\n    if a < b:\n        return a - b\n    return b - a\n";
    assert_ne!(fp(a, Lang::Python), fp(b, Lang::Python));
}

// ---------- Loop lowering: `while cond` and `loop { if !cond break }` converge (Rust) ----------

#[test]
fn rust_while_and_loop_break_converge() {
    let a = r#"
fn drain(n: i64) -> i64 {
    let mut k = n;
    let mut steps = 0;
    while k > 0 {
        k -= 2;
        steps += 1;
    }
    steps
}
"#;
    let b = r#"
fn drain(n: i64) -> i64 {
    let mut k = n;
    let mut steps = 0;
    loop {
        if !(k > 0) {
            break;
        }
        k -= 2;
        steps += 1;
    }
    steps
}
"#;
    assert_eq!(fp(a, Lang::Rust), fp(b, Lang::Rust));
}

#[test]
fn rust_while_stays_distinct_from_do_while_loop() {
    // `while cond { body }` synthesizes the break-guard at the TOP of the loop body; the
    // do-while equivalent `loop { body; if !cond { break } }` guards at the BOTTOM (the body
    // always runs at least once). Identical bodies — the guard position must survive, so they
    // stay distinct (a normalizer that canonicalized guard position would wrongly collapse them).
    let while_top = r#"
fn drain(n: i64) -> i64 {
    let mut k = n;
    let mut steps = 0;
    while k > 0 {
        k -= 2;
        steps += 1;
    }
    steps
}
"#;
    let loop_bottom = r#"
fn drain(n: i64) -> i64 {
    let mut k = n;
    let mut steps = 0;
    loop {
        k -= 2;
        steps += 1;
        if !(k > 0) {
            break;
        }
    }
    steps
}
"#;
    assert_ne!(
        fp(while_top, Lang::Rust),
        fp(loop_bottom, Lang::Rust),
        "while (guard-first) must stay distinct from the do-while loop (guard-last, historical)"
    );
    assert_ne!(
        fp(while_top, Lang::Rust),
        fp(loop_bottom, Lang::Rust),
        "while (guard-first) must stay distinct from the do-while loop (guard-last, IR default)"
    );
}

// ---------- Python: `while cond` and `while True: if not cond: break` converge ----------

#[test]
fn python_while_forms_converge() {
    let a = "def drain(n):\n    k = n\n    steps = 0\n    while k > 0:\n        k -= 2\n        steps += 1\n    return steps\n";
    let b = "def drain(n):\n    k = n\n    steps = 0\n    while True:\n        if not (k > 0):\n            break\n        k -= 2\n        steps += 1\n    return steps\n";
    assert_eq!(fp(a, Lang::Python), fp(b, Lang::Python));
}

// ---------- Counter-loop iteration rewrite (IR path, spec §5.2.2) ----------
//
// The C-style counter loop (`i = 0; while i < len(coll) { … coll[i] …; i += 1 }`) is the
// same iteration as `for x in coll`. Under the IR normalizer, Go counter ≡ Go range ≡ Rust
// foreach ≡ Rust while-index all converge to one canonical iteration-protocol form.

const RUST_FOREACH: &str =
    "fn total(xs: &[i64]) -> i64 { let mut acc = 0; for x in xs { acc += x; } acc }";

#[test]
fn rust_while_index_converges_with_foreach_ir() {
    let while_index = "fn total(xs: &[i64]) -> i64 { let mut acc = 0; let mut i = 0; while i < xs.len() { acc += xs[i]; i += 1; } acc }";
    assert_eq!(
        fp(while_index, Lang::Rust),
        fp(RUST_FOREACH, Lang::Rust),
        "Rust while-index loop must converge with the foreach form",
    );
}

#[test]
fn rust_range_index_converges_with_foreach_ir() {
    let range = "fn total(xs: &[i64]) -> i64 { let mut acc = 0; for i in 0..xs.len() { acc += xs[i]; } acc }";
    assert_eq!(
        fp(range, Lang::Rust),
        fp(RUST_FOREACH, Lang::Rust),
        "Rust range-index loop must converge with the foreach form",
    );
}

#[test]
fn go_counter_loop_converges_with_rust_foreach_ir() {
    // Cross-language: a Go C-style counter loop and a Rust foreach lower to the SAME
    // canonical iteration-protocol tree (same fingerprint). Both use an explicit `return`
    // so the block tails match (Go has no implicit tail-expression form — a pre-existing
    // return-modeling gap, orthogonal to the loop rewrite).
    let go_counter = "package main\nfunc total(xs []int64) int64 {\n\tacc := 0\n\tfor i := 0; i < len(xs); i++ {\n\t\tacc += xs[i]\n\t}\n\treturn acc\n}\n";
    let rust_foreach =
        "fn total(xs: &[i64]) -> i64 { let mut acc = 0; for x in xs { acc += x; } return acc; }";
    assert_eq!(
        fp(go_counter, Lang::Go),
        fp(rust_foreach, Lang::Rust),
        "Go counter loop must converge cross-language with the Rust foreach",
    );
}

#[test]
fn rust_while_index_near_misses_stay_distinct_ir() {
    // Precision: a mutated index, a non-unit stride, or an index used beyond `xs[i]` must
    // NOT collapse to the foreach form.
    let mutated = "fn total(xs: &[i64]) -> i64 { let mut acc = 0; let mut i = 0; while i < xs.len() { i = i + 3; acc += xs[i]; i += 1; } acc }";
    let stride = "fn total(xs: &[i64]) -> i64 { let mut acc = 0; let mut i = 0; while i < xs.len() { acc += xs[i]; i += 2; } acc }";
    let use_index = "fn total(xs: &[i64]) -> i64 { let mut acc = 0; let mut i = 0; while i < xs.len() { acc += xs[i] + (i as i64); i += 1; } acc }";
    assert_ne!(
        fp(mutated, Lang::Rust),
        fp(RUST_FOREACH, Lang::Rust),
        "mutated index",
    );
    assert_ne!(
        fp(stride, Lang::Rust),
        fp(RUST_FOREACH, Lang::Rust),
        "non-unit stride",
    );
    assert_ne!(
        fp(use_index, Lang::Rust),
        fp(RUST_FOREACH, Lang::Rust),
        "index used for its own sake",
    );
}

#[test]
fn python_counter_used_after_block_does_not_rewrite_ir() {
    // oozy-rover minor c: Python names are FUNCTION-scoped, so a counter `i` used AFTER its
    // enclosing block is still live. The old block-scoped liveness check only saw the `if`
    // body's siblings, so it wrongly rewrote the loop to foreach — dropping the `i = 0` init
    // and the index binding the later `print(i)` reads. The whole-unit scan must see that
    // post-loop use and keep the loop distinct (NO CounterIter edit).
    let live = "def f(xs, cond):\n    if cond:\n        i = 0\n        while i < len(xs):\n            g(xs[i])\n            i += 1\n    print(i)\n";
    let (ir, log) = reprise::frontend::lower_python_source(live).unwrap();
    assert!(
        reprise::ir::detect_counter_iter(&ir, log.label_interner()).is_empty(),
        "a counter used after its enclosing block must NOT be rewritten to foreach",
    );
    // Control: the SAME loop with the index DEAD after the block still rewrites (one edit) —
    // the whole-unit scan must not stop legitimate rewrites (guards against an over-eager fix).
    let dead = "def f(xs, cond):\n    if cond:\n        i = 0\n        while i < len(xs):\n            g(xs[i])\n            i += 1\n    print(0)\n";
    let (ir2, log2) = reprise::frontend::lower_python_source(dead).unwrap();
    assert_eq!(
        reprise::ir::detect_counter_iter(&ir2, log2.label_interner()).len(),
        1,
        "a counter dead after its block should still rewrite to foreach",
    );
}

// ---------- Self-referential assignment is a mutation (IR path, cross-language) ----------
//
// A target read in its own RHS (`i = i + 1`) is provably a mutation of an already-bound
// variable, so its target takes `@place` — the same model Go/Rust use for `=`/`op=`.
// Python's `i = i + 1` / `i += 1` now converge within Python AND cross-language with the
// Go/Rust equivalents (one canonical fingerprint under the IR normalizer).

#[test]
fn self_referential_assignment_converges_cross_language_ir() {
    let py_explicit = "def f(i):\n    i = i + 1\n    return i\n";
    let py_aug = "def f(i):\n    i += 1\n    return i\n";
    let go_explicit = "package main\nfunc f(i int64) int64 {\n\ti = i + 1\n\treturn i\n}\n";
    let go_aug = "package main\nfunc f(i int64) int64 {\n\ti += 1\n\treturn i\n}\n";
    let rust_explicit = "fn f(mut i: i64) -> i64 { i = i + 1; return i; }";
    let rust_aug = "fn f(mut i: i64) -> i64 { i += 1; return i; }";

    let target = fp(py_explicit, Lang::Python);
    // Within Python: explicit self-assign ≡ aug-assign.
    assert_eq!(
        fp(py_aug, Lang::Python),
        target,
        "python i += 1 vs i = i + 1"
    );
    // Cross-language: Go and Rust, both spellings, all converge to the same fingerprint.
    assert_eq!(fp(go_explicit, Lang::Go), target, "go i = i + 1");
    assert_eq!(fp(go_aug, Lang::Go), target, "go i += 1");
    assert_eq!(fp(rust_explicit, Lang::Rust), target, "rust i = i + 1");
    assert_eq!(fp(rust_aug, Lang::Rust), target, "rust i += 1");
}

#[test]
fn accumulator_idiom_converges_cross_language_ir() {
    // The accumulator (`total = total + x`) is the same self-referential mutation as the
    // counter — Python's explicit and augmented forms converge with the Go/Rust equivalents.
    let py = "def f(total, x):\n    total = total + x\n    return total\n";
    let py_aug = "def f(total, x):\n    total += x\n    return total\n";
    let go = "package main\nfunc f(total int64, x int64) int64 {\n\ttotal = total + x\n\treturn total\n}\n";
    let rust = "fn f(mut total: i64, x: i64) -> i64 { total = total + x; return total; }";

    let t = fp(py, Lang::Python);
    assert_eq!(fp(py_aug, Lang::Python), t, "python total += x");
    assert_eq!(fp(go, Lang::Go), t, "go accumulator");
    assert_eq!(fp(rust, Lang::Rust), t, "rust accumulator");
}

#[test]
fn fresh_binding_stays_distinct_from_mutation_ir() {
    // Precision: a genuine fresh binding (`x = 5`, non-self-referential → `@target`) must NOT
    // be mislabeled as a mutation, so it stays distinct from the self-referential `i = i + 1`.
    let fresh = "def f():\n    x = 5\n    return x\n";
    let mutation = "def f(i):\n    i = i + 1\n    return i\n";
    assert_ne!(
        fp(fresh, Lang::Python),
        fp(mutation, Lang::Python),
        "a fresh binding must not converge with a self-referential mutation",
    );
}

// ---------- Parallel multi-assign decomposition (IR path, spec §13 multi-assign rung) ----------
//
// A parallel multi-target assignment (`a, b = X, Y`) decomposes to a canonical **sequence of
// single assigns** with minimal temps: an INDEPENDENT assign needs none (byte-identical to the
// two adjacent single assigns), a COUPLED one (the gcd swap) gets exactly one cycle-breaking
// temp. Tail-rec reassignment lowers to the same parallel `Assign`, so it converges too.

#[test]
fn independent_multi_assign_converges_with_two_adjacent_assigns_ir() {
    // No cross-dependency ⇒ no temp ⇒ the decomposition IS the two adjacent single assigns.
    let py_parallel = "def f(x, y):\n    x, y = x + 1, y * 2\n    return x\n";
    let py_adjacent = "def f(x, y):\n    x = x + 1\n    y = y * 2\n    return x\n";
    assert_eq!(
        fp(py_parallel, Lang::Python),
        fp(py_adjacent, Lang::Python),
        "independent `x, y = x+1, y*2` must be identical to `x = x+1; y = y*2`",
    );
    // Same in Rust (tuple assignment `(x, y) = (x+1, y*2)`).
    let rs_parallel = "fn f(mut x: i64, mut y: i64) -> i64 { (x, y) = (x + 1, y * 2); return x; }";
    let rs_adjacent = "fn f(mut x: i64, mut y: i64) -> i64 { x = x + 1; y = y * 2; return x; }";
    assert_eq!(
        fp(rs_parallel, Lang::Rust),
        fp(rs_adjacent, Lang::Rust),
        "Rust independent tuple assign must equal the two adjacent assigns",
    );
}

#[test]
fn coupled_multi_assign_converges_cross_language_ir() {
    // The gcd swap `a, b = b, a%b` gets one cycle-breaking temp and converges across all three
    // IR frontends (Python / Go / Rust) to ONE canonical fingerprint.
    let py = "def f(a, b):\n    a, b = b, a % b\n    return a\n";
    let go = "package main\nfunc f(a int64, b int64) int64 {\n\ta, b = b, a%b\n\treturn a\n}\n";
    let rs = "fn f(mut a: i64, mut b: i64) -> i64 { (a, b) = (b, a % b); return a; }";
    let t = fp(py, Lang::Python);
    assert_eq!(fp(go, Lang::Go), t, "go coupled multi-assign");
    assert_eq!(fp(rs, Lang::Rust), t, "rust coupled multi-assign");
}

#[test]
fn gcd_multi_assign_converges_with_tail_recursion_ir() {
    // The driving case: iterative gcd (`while b != 0 { a, b = b, a%b }`) ≡ tail-rec gcd
    // (`return gcd(b, a%b)`), because the tail-rec reassignment lowers to the SAME parallel
    // `Assign` the iterative form has — both decompose to `t=a; a=b; b=t%b`.
    let py_iter = "def gcd(a, b):\n    while b != 0:\n        a, b = b, a % b\n    return a\n";
    let py_tail = "def gcd(a, b):\n    if b == 0:\n        return a\n    return gcd(b, a % b)\n";
    assert_eq!(
        fp(py_iter, Lang::Python),
        fp(py_tail, Lang::Python),
        "Python iterative gcd must converge with tail-rec gcd on the IR path",
    );
    let go_iter = "package main\nfunc gcd(a int, b int) int {\n\tfor b != 0 {\n\t\ta, b = b, a%b\n\t}\n\treturn a\n}\n";
    let go_tail = "package main\nfunc gcd(a int, b int) int {\n\tif b == 0 {\n\t\treturn a\n\t}\n\treturn gcd(b, a%b)\n}\n";
    assert_eq!(
        fp(go_iter, Lang::Go),
        fp(go_tail, Lang::Go),
        "Go iterative gcd must converge with tail-rec gcd on the IR path",
    );
}

#[test]
fn sequential_assigns_stay_distinct_from_parallel_ir() {
    // Discrimination: the semantically-DIFFERENT sequential `a = b; b = a%b` (b reads the NEW a)
    // must NOT converge with the parallel `a, b = b, a%b` (b reads the OLD a, hence the temp).
    let sequential = "def f(a, b):\n    a = b\n    b = a % b\n    return a\n";
    let parallel = "def f(a, b):\n    a, b = b, a % b\n    return a\n";
    assert_ne!(
        fp(sequential, Lang::Python),
        fp(parallel, Lang::Python),
        "sequential `a=b; b=a%b` must stay distinct from parallel `a, b = b, a%b`",
    );
}

#[test]
fn independent_decomposition_does_not_collide_with_unrelated_pair_ir() {
    // Discrimination: an independent decomposition (`x, y = x+1, y*2` → `x=x+1; y=y*2`) must not
    // collide with an unrelated pair of assigns (`x = y+1; y = x*2` — different reads).
    let a = "def f(x, y):\n    x, y = x + 1, y * 2\n    return x\n";
    let b = "def f(x, y):\n    x = y + 1\n    y = x * 2\n    return x\n";
    assert_ne!(
        fp(a, Lang::Python),
        fp(b, Lang::Python),
        "an independent decomposition must not collide with an unrelated assign pair",
    );
}

#[test]
fn swap_with_mt_named_source_var_decomposes_correctly_ir() {
    // oozy-rover minor d: the cycle-break temp names (`__mt{n}`) must be DISJOINT from the names
    // already in the assign. A swap whose own variable is literally named `__mt0` (`a, __mt0 =
    // __mt0, a`) is still just a two-variable swap, so it must converge with the ordinary swap
    // `a, b = b, a`. The old minter reused `__mt0`, clobbering the real one and producing a
    // corrupt decomposition that diverged.
    let ordinary = "def f(a, b):\n    a, b = b, a\n    return a\n";
    let collides = "def f(a, __mt0):\n    a, __mt0 = __mt0, a\n    return a\n";
    assert_eq!(
        fp(collides, Lang::Python),
        fp(ordinary, Lang::Python),
        "a swap whose var is named `__mt0` must decompose like any other two-var swap",
    );
}

// ---------- Rust implicit tail-return ≡ explicit return (IR path, spec §5.2) ----------
//
// A Rust function-body tail expression is an implicit `return` (`fn f() -> T { … expr }` ≡
// `{ … return expr; }`). The IR Rust frontend lowers the return-position tail to an explicit
// `Return`, recursing through tail `if`/`match` arms — so the two spellings converge, WITHOUT
// touching a `;`-terminated statement or a `let x = { … }` value block (careful scoping).

#[test]
fn rust_implicit_tail_return_converges_with_explicit_ir() {
    let implicit =
        "fn f(xs: &[i64], a: i64) -> i64 { let mut s = 0; for x in xs { s += x; } s + a }";
    let explicit =
        "fn f(xs: &[i64], a: i64) -> i64 { let mut s = 0; for x in xs { s += x; } return s + a; }";
    assert_eq!(
        fp(implicit, Lang::Rust),
        fp(explicit, Lang::Rust),
        "an implicit tail expression must converge with the explicit return",
    );
}

#[test]
fn rust_tail_branch_arms_converge_with_early_returns_ir() {
    // A tail `if`/`match` recurses: each arm's own tail becomes a `Return`, so
    // `{ if c { a } else { b } }` ≡ `{ if c { return a; } else { return b; } }`.
    let implicit_if = "fn f(c: bool, a: i64, b: i64) -> i64 { if c { a } else { b } }";
    let explicit_if =
        "fn f(c: bool, a: i64, b: i64) -> i64 { if c { return a; } else { return b; } }";
    assert_eq!(
        fp(implicit_if, Lang::Rust),
        fp(explicit_if, Lang::Rust),
        "tail if arms must converge with per-arm early returns",
    );
    let implicit_match = "fn f(n: i64) -> i64 { match n { 0 => g(), _ => h() } }";
    let explicit_match = "fn f(n: i64) -> i64 { match n { 0 => return g(), _ => return h() } }";
    assert_eq!(
        fp(implicit_match, Lang::Rust),
        fp(explicit_match, Lang::Rust),
        "tail match arms must converge with per-arm early returns",
    );
}

#[test]
fn rust_tail_expression_stays_distinct_from_statement_ir() {
    // Discrimination: a `;`-terminated call (`g();`, value `()`) is NOT an implicit return, so it
    // must stay distinct from the tail expression `g()` (which returns g()'s value). The `;`
    // distinction — the whole soundness of the tail-return wrapping — must survive.
    let statement = "fn f() { g(); }";
    let tail = "fn f() -> i64 { g() }";
    assert_ne!(
        fp(statement, Lang::Rust),
        fp(tail, Lang::Rust),
        "a `;`-terminated statement must not converge with a tail return",
    );
}

// ---------- Canonical-IR pass correctness batch (SCHEME_VERSION 4) ----------

#[test]
fn nested_index_loop_does_not_retarget_inner_loop_ir() {
    // slow-wind: retargeting the OUTER index loop's iterator to `xs` must not recurse into the
    // inner loop and rewrite ITS `__has_next(ys)`/`__next(ys)` to `xs`. `for i in 0..xs.len() {
    // for y in ys { g(xs[i], y) } }` iterates ys at the inner level, so it must stay DISTINCT
    // from the form that iterates xs at BOTH levels.
    let outer_index =
        "fn f(xs: &[i64], ys: &[i64]) { for i in 0..xs.len() { for y in ys { g(xs[i], y); } } }";
    let both_xs = "fn f(xs: &[i64], ys: &[i64]) { for x in xs { for y in xs { g(x, y); } } }";
    assert_ne!(
        fp(outer_index, Lang::Rust),
        fp(both_xs, Lang::Rust),
        "the inner loop must keep iterating ys, not be retargeted to xs",
    );
    // And it DOES converge with the proper foreach (outer→xs, inner untouched over ys).
    let proper = "fn f(xs: &[i64], ys: &[i64]) { for x in xs { for y in ys { g(x, y); } } }";
    assert_eq!(
        fp(outer_index, Lang::Rust),
        fp(proper, Lang::Rust),
        "the outer index loop must converge with the proper nested foreach",
    );
}

#[test]
fn non_tail_recursion_is_not_lowered_ir() {
    // armed-mower: a bare self-call inside a loop body is NON-tail (its synthesized `continue`
    // would bind the inner loop, and the post-order `process(n)` after it would be dropped).
    // Lowering it wrongly wraps the body in a recursion `Loop`; a post-order tree-walk must keep
    // its recursive self-call. `lower_python_source` already runs tail-recursion lowering.
    let (ir, log) = reprise::frontend::lower_python_source(
        "def walk(n):\n    for c in n.children:\n        walk(c)\n    process(n)\n",
    )
    .unwrap();
    let s = reprise::ir::to_sexpr(&ir, log.label_interner());
    // Exactly ONE Loop (the lowered `for`) — NOT wrapped in an extra recursion loop.
    assert_eq!(
        s.matches("(Loop").count(),
        1,
        "non-tail recursion must not be wrapped in a recursion loop: {s}"
    );
    // No synthesized `continue` replaced the self-call.
    assert!(
        !s.contains("(Continue)"),
        "non-tail self-call wrongly lowered to a continue: {s}"
    );
}

#[test]
fn arity_mismatch_tail_call_is_not_lowered_ir() {
    // oozy-rover a: a self-call whose arity does not match the params (`f(a+1)` vs `f(a, b)`)
    // can't build a parallel reassignment; the buggy path emitted a bare `continue` (dropping
    // the `a+1` update) and collapsed to an infinite loop. It must stay recursive/distinct.
    let recursive = "fn f(a: i64, b: i64) -> i64 { if a > 10 { return a; } return f(a + 1); }";
    let infinite = "fn f(a: i64, b: i64) -> i64 { loop { if a > 10 { return a; } } }";
    assert_ne!(
        fp(recursive, Lang::Rust),
        fp(infinite, Lang::Rust),
        "an arity-mismatch tail call must not collapse to an infinite loop",
    );
}

#[test]
fn non_breaking_counter_guard_stays_distinct_ir() {
    // oozy-rover b: a guard whose arm is NOT a bare `break` (`if !(i<len) { log(); }`) is a
    // different, non-terminating loop. Rewriting it to a foreach would delete the `log()` body
    // (dropped with guard[0]) and falsely converge with `for x in xs { g(x) }`.
    let non_breaking = "fn f(xs: &[i64]) { let mut i = 0; loop { if !(i < xs.len()) { log_overflow(); } g(xs[i]); i += 1; } }";
    let foreach = "fn f(xs: &[i64]) { for x in xs { g(x); } }";
    assert_ne!(
        fp(non_breaking, Lang::Rust),
        fp(foreach, Lang::Rust),
        "a non-breaking guard loop must not collapse to a foreach",
    );
}

#[test]
fn python_guard_merge_uses_and_token_not_ampersand() {
    // askew-taps: a merged Python `if a and c: if b:` nest must synthesize the Python `and`
    // token, never `&&` (which no Python source produces). The nest carries `a and c`, so the
    // token family is derivable locally from the subtree.
    let (ir, log) = reprise::frontend::lower_python_source(
        "def f(a, b, c):\n    if a and c:\n        if b:\n            g()\n",
    )
    .unwrap();
    let s = reprise::ir::to_sexpr(
        &reprise::ir::guard_canonicalize(ir, Lang::Python),
        log.label_interner(),
    );
    assert_eq!(
        s.matches("(Branch").count(),
        1,
        "the guards did not merge: {s}"
    );
    assert!(
        !s.contains("(&&@op)"),
        "the merged Python guard wrongly synthesized a `&&` token: {s}"
    );
}

#[test]
fn python_nested_conjunction_guard_merges_with_flat_and_ir() {
    // askew-taps (convergence half): the merged nest's `and` chain must converge with the
    // hand-written flat conjunction. A `&&` token would make convergence impossible.
    let nested = "def f(a, b, c):\n    if a and c:\n        if b:\n            g()\n";
    let flat = "def f(a, b, c):\n    if a and c and b:\n        g()\n";
    assert_eq!(
        fp(nested, Lang::Python),
        fp(flat, Lang::Python),
        "a merged Python guard nest must converge with the flat conjunction",
    );
}

#[test]
fn python_pure_atomic_guard_merges_with_flat_and_ir() {
    // askew-taps residual: a PURE-ATOMIC Python nest (`if a: if b: g()`) carries NO boolean
    // operator anywhere, so the merged conjunction token cannot be sniffed from the subtree —
    // it must come from the LANGUAGE (`and` for Python). It must converge with the hand-written
    // flat `if a and b:`. A hardcoded `&&` default (no Python source can emit it) diverges.
    let nested = "def f(a, b):\n    if a:\n        if b:\n            g()\n";
    let flat = "def f(a, b):\n    if a and b:\n        g()\n";
    assert_eq!(
        fp(nested, Lang::Python),
        fp(flat, Lang::Python),
        "a merged pure-atomic Python guard nest must converge with the flat `and`",
    );
    // No regression for Rust: a pure-atomic Rust nest still merges with the `&&` token, so it
    // converges with the hand-written `if a && b`.
    let rs_nested = "fn f(a: bool, b: bool) { if a { if b { g(); } } }";
    let rs_flat = "fn f(a: bool, b: bool) { if a && b { g(); } }";
    assert_eq!(
        fp(rs_nested, Lang::Rust),
        fp(rs_flat, Lang::Rust),
        "a merged pure-atomic Rust guard nest must converge with the flat `&&`",
    );
}

// ---------- Locals are numbered per BINDING, not per name (D87) ----------
//
// A shadowing rebinding (`let text = …; let text = text.join(…)`) and a fresh name
// (`let block = …; let text = block.join(…)`) are the same code up to alpha-renaming: each
// binding gets its own positional local, and a use reads the binding in force. Numbering by
// NAME gave the shadowed `text` and the original one index, so the two spellings had
// different canonical forms (and an anti-unifier could not tell the consistent rename apart
// from a swap). Real-world variance: the two `message_vars` below are ctxloom's
// `deps-application`/`library` `error.test.rs` copies (328f9f3), verbatim.

const RS_SHADOWED: &str = r#"
fn message_vars(id: &str) -> Option<BTreeSet<String>> {
    let mut lines = EN_US
        .1
        .lines()
        .skip_while(|l| !l.starts_with(&format!("{id} =")));
    let first = lines.next()?;
    let rest = lines.take_while(|l| l.starts_with(' ') || l.is_empty());
    let text: Vec<&str> = std::iter::once(first).chain(rest).collect();
    let text = text.join("\n");
    let mut found = BTreeSet::new();
    let mut tail = text.as_str();
    while let Some(at) = tail.find('$') {
        let name: String = tail[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if !name.is_empty() {
            found.insert(name);
        }
        tail = &tail[at + 1..];
    }
    Some(found)
}
"#;

#[test]
fn rust_shadowed_rebinding_converges_with_a_fresh_name_ir() {
    let fresh = RS_SHADOWED
        .replace("let text: Vec<&str>", "let block: Vec<&str>")
        .replace("let text = text.join", "let text = block.join");
    assert_eq!(fp(RS_SHADOWED, Lang::Rust), fp(&fresh, Lang::Rust));
}

#[test]
fn rust_shadowed_rebinding_reading_the_wrong_binding_stays_distinct_ir() {
    // Precision: after `let text = text.join(…)`, reading the OLD binding is different code.
    let a = "fn f(xs: &[&str]) -> usize { let t = xs.to_vec(); let t = t.join(\"\\n\"); g(t) }";
    let b = "fn f(xs: &[&str]) -> usize { let t = xs.to_vec(); let u = t.join(\"\\n\"); g(t) }";
    assert_ne!(fp(a, Lang::Rust), fp(b, Lang::Rust));
}

#[test]
fn go_redeclared_err_converges_with_distinct_names_ir() {
    // `:=` redeclaring `err` (Go reuses it) vs two names: the same def-use structure.
    let a = "package p\nfunc f(p string) error {\n\tb, err := read(p)\n\tif err != nil {\n\t\treturn err\n\t}\n\tn, err := parse(b)\n\tif err != nil {\n\t\treturn err\n\t}\n\treturn use(n)\n}\n";
    let b = "package p\nfunc f(p string) error {\n\tb, rerr := read(p)\n\tif rerr != nil {\n\t\treturn rerr\n\t}\n\tn, perr := parse(b)\n\tif perr != nil {\n\t\treturn perr\n\t}\n\treturn use(n)\n}\n";
    assert_eq!(fp(a, Lang::Go), fp(b, Lang::Go));
}

#[test]
fn python_rebinding_converges_with_a_fresh_name_ir() {
    // A non-self-referential reassignment is a fresh binding (`@target`). (`data = parse(data)`
    // reads its own target, so the self-reference rule makes it a mutation, `@place` — not a
    // binding, and not converged with `data = parse(raw)`.)
    let a = "def f(path, other):\n    data = read(path)\n    emit(data)\n    data = read(other)\n    return emit(data)\n";
    let b = "def f(path, other):\n    data = read(path)\n    emit(data)\n    more = read(other)\n    return emit(more)\n";
    assert_eq!(fp(a, Lang::Python), fp(b, Lang::Python));
}

#[test]
fn python_rebinding_reading_the_old_value_stays_distinct_ir() {
    let a = "def f(path):\n    raw = read(path)\n    data = parse(raw)\n    return emit(data)\n";
    let b = "def f(path):\n    raw = read(path)\n    data = parse(raw)\n    return emit(raw)\n";
    assert_ne!(fp(a, Lang::Python), fp(b, Lang::Python));
}

#[test]
fn closure_param_does_not_capture_a_later_outer_use_ir() {
    // A lambda's parameter is scoped to the lambda: an outer `x` read after it is the outer
    // binding, so reusing the name inside the closure is a rename of a fresh one.
    let a =
        "fn f(x: i32, xs: &[i32]) -> i32 { let n = xs.iter().map(|x| x + 1).sum::<i32>(); n + x }";
    let b =
        "fn f(x: i32, xs: &[i32]) -> i32 { let n = xs.iter().map(|y| y + 1).sum::<i32>(); n + x }";
    assert_eq!(fp(a, Lang::Rust), fp(b, Lang::Rust));
}
