//! Go profile contract (spec §3, M3c). Exact-tier convergence at the
//! fingerprint level; recursion↔iteration and test policy at `scan` level.
//! The canonical Go index loop (`for i:=0; i<len(xs); i++`) gets the
//! iteration-protocol rewrite (spec §5.2.2).

use reprise::lang::Lang;

mod common;
use common::{fp, is_test_unit, pair_tier};

// ---------- t1: comments + whitespace ----------

const T1_A: &str = "package main\nfunc total(xs []int, floor int) int {\n\tacc := 0\n\tfor _, x := range xs {\n\t\tif x > floor {\n\t\t\tacc += x\n\t\t}\n\t}\n\treturn acc\n}\n";
const T1_B: &str = "package main\n// running total\nfunc total(xs []int, floor int) int {\n\n\tacc := 0 // accumulator\n\n\tfor _, x := range xs {\n\t\t// skip small\n\t\tif x > floor {\n\t\t\tacc += x\n\t\t}\n\t}\n\treturn acc\n}\n";

#[test]
fn go_type1_comments_whitespace_converge() {
    assert_eq!(fp(T1_A, Lang::Go), fp(T1_B, Lang::Go));
}

// ---------- t2: rename + literals ----------

#[test]
fn go_type2_rename_and_literals_converge() {
    let a = "package main\nfunc label(n int) string {\n\tbase := 10\n\tif n > 90 {\n\t\treturn \"hot\"\n\t}\n\treturn \"cold\"\n}\n";
    let b = "package main\nfunc grade(v int) string {\n\tseed := 42\n\tif v > 55 {\n\t\treturn \"warm\"\n\t}\n\treturn \"chilly\"\n}\n";
    assert_eq!(fp(a, Lang::Go), fp(b, Lang::Go));
}

// ---------- while-form ↔ loop-core (`for cond` ↔ `for {}`) ----------

#[test]
fn go_while_form_and_loop_core_converge() {
    let a = "package main\nfunc drain(n int) int {\n\tk := n\n\ts := 0\n\tfor k > 0 {\n\t\tk -= 2\n\t\ts += 1\n\t}\n\treturn s\n}\n";
    let b = "package main\nfunc drain(n int) int {\n\tk := n\n\ts := 0\n\tfor {\n\t\tif !(k > 0) {\n\t\t\tbreak\n\t\t}\n\t\tk -= 2\n\t\ts += 1\n\t}\n\treturn s\n}\n";
    assert_eq!(fp(a, Lang::Go), fp(b, Lang::Go));
}

#[test]
fn go_while_form_stays_distinct_from_do_while() {
    // `for cond { body }` checks the guard at the TOP; the do-while equivalent
    // `for { body; if !cond { break } }` checks it at the BOTTOM (the body always runs at
    // least once). Identical bodies — the guard position must survive, so they stay distinct.
    let top = "package main\nfunc drain(n int) int {\n\tk := n\n\ts := 0\n\tfor k > 0 {\n\t\tk -= 2\n\t\ts += 1\n\t}\n\treturn s\n}\n";
    let bottom = "package main\nfunc drain(n int) int {\n\tk := n\n\ts := 0\n\tfor {\n\t\tk -= 2\n\t\ts += 1\n\t\tif !(k > 0) {\n\t\t\tbreak\n\t\t}\n\t}\n\treturn s\n}\n";
    assert_ne!(
        fp(top, Lang::Go),
        fp(bottom, Lang::Go),
        "top-guard `for cond` must stay distinct from bottom-guard do-while (historical)"
    );
    assert_ne!(
        fp(top, Lang::Go),
        fp(bottom, Lang::Go),
        "top-guard `for cond` must stay distinct from bottom-guard do-while (IR default)"
    );
}

// ---------- `for true {}` ↔ `for {}` (infinite-loop core) ----------

#[test]
fn go_for_true_converges_with_bare_infinite_loop_ir() {
    // `for true { s }` is the same infinite loop as `for { s }`: no break-guard is
    // synthesized (mirrors `while true` / `loop {}`), so they converge.
    let a =
        "package main\nfunc spin() int {\n\ts := 0\n\tfor true {\n\t\ts += 1\n\t}\n\treturn s\n}\n";
    let b = "package main\nfunc spin() int {\n\ts := 0\n\tfor {\n\t\ts += 1\n\t}\n\treturn s\n}\n";
    assert_eq!(fp(a, Lang::Go), fp(b, Lang::Go));
}

#[test]
fn go_for_condition_stays_distinct_from_bare_infinite_loop_ir() {
    // Distinctness control: a real condition `for c { s }` carries a break-guard, so it
    // must NOT converge with the bare infinite loop `for { s }`.
    let a = "package main\nfunc spin(k int) int {\n\ts := 0\n\tfor k > 0 {\n\t\ts += 1\n\t}\n\treturn s\n}\n";
    let b =
        "package main\nfunc spin(k int) int {\n\ts := 0\n\tfor {\n\t\ts += 1\n\t}\n\treturn s\n}\n";
    assert_ne!(fp(a, Lang::Go), fp(b, Lang::Go));
}

// ---------- three-clause for ↔ while+init ----------

#[test]
fn go_three_clause_for_converges_with_while() {
    let a = "package main\nfunc drain(n int) int {\n\ts := 0\n\tfor i := 0; i < n; i++ {\n\t\ts += i\n\t}\n\treturn s\n}\n";
    let b = "package main\nfunc drain(n int) int {\n\ts := 0\n\ti := 0\n\tfor i < n {\n\t\ts += i\n\t\ti++\n\t}\n\treturn s\n}\n";
    assert_eq!(fp(a, Lang::Go), fp(b, Lang::Go));
}

// ---------- for ↔ index-loop (THE canonical Go pattern, spec §5.2.2) ----------

#[test]
fn go_index_loop_converges_with_range() {
    let a = "package main\nfunc total(xs []int) int {\n\tacc := 0\n\tfor i := 0; i < len(xs); i++ {\n\t\tacc += xs[i]\n\t}\n\treturn acc\n}\n";
    let b = "package main\nfunc total(xs []int) int {\n\tacc := 0\n\tfor _, x := range xs {\n\t\tacc += x\n\t}\n\treturn acc\n}\n";
    assert_eq!(fp(a, Lang::Go), fp(b, Lang::Go));
}

#[test]
fn go_counter_loop_near_misses_stay_distinct_ir() {
    // Precision: shapes that are NOT a clean index-iteration must NOT collapse to the foreach.
    let foreach = "package main\nfunc total(xs []int) int {\n\tacc := 0\n\tfor _, x := range xs {\n\t\tacc += x\n\t}\n\treturn acc\n}\n";
    // Non-unit stride.
    let stride = "package main\nfunc total(xs []int) int {\n\tacc := 0\n\tfor i := 0; i < len(xs); i += 2 {\n\t\tacc += xs[i]\n\t}\n\treturn acc\n}\n";
    // The index is used for its own sake (not only as `xs[i]`).
    let use_index = "package main\nfunc total(xs []int) int {\n\tacc := 0\n\tfor i := 0; i < len(xs); i++ {\n\t\tacc += xs[i] + i\n\t}\n\treturn acc\n}\n";
    // A different collection is indexed.
    let other = "package main\nfunc total(xs []int, ys []int) int {\n\tacc := 0\n\tfor i := 0; i < len(xs); i++ {\n\t\tacc += ys[i]\n\t}\n\treturn acc\n}\n";
    assert_ne!(fp(foreach, Lang::Go), fp(stride, Lang::Go), "stride");
    assert_ne!(fp(foreach, Lang::Go), fp(use_index, Lang::Go), "index used");
    assert_ne!(fp(foreach, Lang::Go), fp(other, Lang::Go), "other coll");
}

// ---------- recursion ↔ iteration (spec §5.2.2 Rev 5) ----------

const GO_ITER: &str = "package main\nfunc reducePair(a int, b int, log []int) int {\n\tfor b != 0 {\n\t\tlog = append(log, a)\n\t\ta, b = b, a%b\n\t}\n\treturn a\n}\n";
const GO_TAIL: &str = "package main\nfunc reducePair(a int, b int, log []int) int {\n\tif b == 0 {\n\t\treturn a\n\t}\n\tlog = append(log, a)\n\treturn reducePair(b, a%b, log)\n}\n";

#[test]
fn go_tail_recursion_converges_with_iteration() {
    let tier = pair_tier(&[("aa.go", GO_ITER), ("bb.go", GO_TAIL)]);
    assert!(
        tier.as_deref()
            .is_some_and(|t| matches!(t, "exact-normalized" | "near-normalized" | "exact-region")),
        "tail recursion must converge with iteration; got {tier:?}"
    );
}

#[test]
fn go_tail_recursion_converges_with_iteration_ir() {
    // On the IR path the coupled `a, b = b, a%b` reassignment converges EXACTLY (fingerprint-
    // equal): the tail-rec form lowers to the same parallel `Assign` the iterative form has,
    // and both decompose to the same temped single-assign sequence.
    assert_eq!(
        fp(GO_ITER, Lang::Go),
        fp(GO_TAIL, Lang::Go),
        "Go tail recursion must converge with iteration on the IR path",
    );
}

// ---------- negative controls ----------

#[test]
fn go_external_callee_change_diverges() {
    let a = "package main\nfunc f(xs []int) []int {\n\tout := make([]int, 0)\n\tfor _, x := range xs {\n\t\tout = append(out, parse(x))\n\t}\n\treturn out\n}\n";
    let b = "package main\nfunc f(xs []int) []int {\n\tout := make([]int, 0)\n\tfor _, x := range xs {\n\t\tout = append(out, render(x))\n\t}\n\treturn out\n}\n";
    assert_ne!(fp(a, Lang::Go), fp(b, Lang::Go));
}

#[test]
fn go_unrelated_functions_do_not_converge() {
    let a = "package main\nfunc parseHeaders(lines []string) map[string]string {\n\tout := map[string]string{}\n\tfor _, line := range lines {\n\t\tif !strings.Contains(line, \":\") {\n\t\t\tcontinue\n\t\t}\n\t\tparts := strings.SplitN(line, \":\", 2)\n\t\tout[strings.ToLower(parts[0])] = strings.TrimSpace(parts[1])\n\t}\n\treturn out\n}\n";
    let b = "package main\nfunc fibWindow(n int, size int) []int {\n\ta, b := 0, 1\n\twindow := make([]int, 0)\n\tfor n > 0 {\n\t\twindow = append(window, a)\n\t\ta, b = b, a+b\n\t\tif len(window) > size {\n\t\t\twindow = window[1:]\n\t\t}\n\t\tn--\n\t}\n\treturn window\n}\n";
    assert!(
        pair_tier(&[("aa.go", a), ("bb.go", b)]).is_none(),
        "unrelated functions must not converge"
    );
}

// ---------- grouped parameters / var / const (repeated `name` field) ----------

#[test]
fn go_grouped_param_recursion_stays_distinct_from_infinite_loop() {
    // `func f(a, b int)` groups a and b under ONE parameter_declaration (a repeated
    // `name` field). Undercounting to just `a` made the tail call `f(a-1, b+a)` (2
    // args) fail arity against the 1 counted param, so every self-call collapsed to a
    // bare `continue` and the a/b update vanished — the body became a trivial infinite
    // loop. It must stay DISTINCT from an actual infinite loop.
    let rec = "package main\nfunc f(a, b int) int {\n\treturn f(a-1, b+a)\n}\n";
    let spin = "package main\nfunc g(a, b int) int {\n\tfor {\n\t\tcontinue\n\t}\n}\n";
    assert_ne!(
        fp(rec, Lang::Go),
        fp(spin, Lang::Go),
        "grouped-param tail recursion carries an `a, b = a-1, b+a` update — it must not \
         collapse to a bare infinite loop"
    );
}

#[test]
fn go_grouped_param_trailing_name_is_declared_local() {
    // The TRAILING grouped param (`b` in `func f(a, b int)`) must be collected as a
    // declared local. If it leaks out as external, it is name-sensitive, so two
    // Type-2-renamed grouped-param functions (b↔q) would wrongly DIVERGE. They must
    // converge — the trailing name is a rename-invariant local, not an external.
    let a = "package main\nfunc f(a, b int) int {\n\treturn a + b\n}\n";
    let b = "package main\nfunc h(p, q int) int {\n\treturn p + q\n}\n";
    assert_eq!(
        fp(a, Lang::Go),
        fp(b, Lang::Go),
        "trailing grouped param must be a declared local (rename-invariant), not external"
    );
}

// ---------- if / switch initializers are lowered, scoped to the statement (D90) ----------
//
// `if init; cond {…}` and `switch init; tag {…}` run `init` before the test, in a scope of the
// statement's own. Dropping it made two functions that call entirely different things in their
// initializers an exact clone with divergence 0.

const IF_INIT_A: &str = "package p

func A(req *Request, obj any) error {
	if err := req.ParseForm(); err != nil {
		return err
	}
	if err := mapForm(obj, req.PostForm); err != nil {
		return err
	}
	return validate(obj)
}
";

#[test]
fn go_if_initializers_that_call_different_things_stay_distinct() {
    let b = IF_INIT_A
        .replace("req.ParseForm()", "os.RemoveAll(req.Root())")
        .replace("mapForm(obj, req.PostForm)", "launchRockets(obj)");
    assert_ne!(fp(IF_INIT_A, Lang::Go), fp(&b, Lang::Go));
    let one = IF_INIT_A.replace("req.ParseForm()", "os.RemoveAll(req.Root())");
    assert_ne!(fp(IF_INIT_A, Lang::Go), fp(&one, Lang::Go));
}

#[test]
fn go_if_initializers_converge_under_rename() {
    let b = IF_INIT_A
        .replace("func A(req", "func B(r")
        .replace("req.", "r.")
        .replace("err :=", "e :=")
        .replace("err !=", "e !=")
        .replace("return err", "return e")
        .replace("obj", "o");
    assert_eq!(fp(IF_INIT_A, Lang::Go), fp(&b, Lang::Go));
}

#[test]
fn go_if_initializer_is_scoped_to_the_if() {
    // `if x := f(); c {…}` is `{ x := f(); if c {…} }`: the binding does not reach the
    // enclosing block, so it converges with the explicit scope block and stays distinct from
    // the unscoped `x := f(); if c {…}`.
    let init =
        "package p\nfunc f() int {\n\tif x := g(); x > 0 {\n\t\treturn x\n\t}\n\treturn 0\n}\n";
    let block = "package p\nfunc f() int {\n\t{\n\t\tx := g()\n\t\tif x > 0 {\n\t\t\treturn x\n\t\t}\n\t}\n\treturn 0\n}\n";
    let flat =
        "package p\nfunc f() int {\n\tx := g()\n\tif x > 0 {\n\t\treturn x\n\t}\n\treturn 0\n}\n";
    assert_eq!(fp(init, Lang::Go), fp(block, Lang::Go));
    assert_ne!(fp(init, Lang::Go), fp(flat, Lang::Go));
}

#[test]
fn go_else_if_initializer_is_lowered() {
    let a = "package p\nfunc f(a bool) int {\n\tif a {\n\t\treturn 1\n\t} else if x := g(); x > 0 {\n\t\treturn x\n\t}\n\treturn 0\n}\n";
    let b = a.replace("x := g()", "x := h(a)");
    assert_ne!(fp(a, Lang::Go), fp(&b, Lang::Go));
}

#[test]
fn go_switch_initializers_are_lowered() {
    let expr = "package p\nfunc f() int {\n\tswitch x := g(); x {\n\tcase 1:\n\t\treturn 2\n\t}\n\treturn 0\n}\n";
    assert_ne!(
        fp(expr, Lang::Go),
        fp(&expr.replace("g()", "h(3)"), Lang::Go)
    );
    let ty = "package p\nfunc f() int {\n\tswitch y := g(); y.(type) {\n\tcase int:\n\t\treturn 2\n\t}\n\treturn 0\n}\n";
    assert_ne!(fp(ty, Lang::Go), fp(&ty.replace("g()", "h(3)"), Lang::Go));
}

// ---------- unit_is_test recognition (TestXxx in _test.go) ----------

#[test]
fn go_test_recognition() {
    let f = "package main\nfunc TestSummarize(t *testing.T) {\n\tgot := summarize(1)\n\tif got != 2 {\n\t\tt.Errorf(\"bad: %d\", got)\n\t}\n}\n";
    assert!(
        is_test_unit(f, "summary_test.go", Lang::Go),
        "_test.go → test"
    );
    assert!(
        !is_test_unit(f, "summary.go", Lang::Go),
        "plain file → not test"
    );
}
