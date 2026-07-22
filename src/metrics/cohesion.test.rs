//! Pure graph-algorithm tests: every fixture here is a hand-built `ContainerFact`,
//! never a parsed file. That keeps these tests about the union-find, not about any
//! one language's extraction (that lives in `lang/<name>.test.rs`).

use super::*;
use crate::metrics::facts::MethodFact;

fn method(name: &str, fields: &[&str], calls: &[&str]) -> MethodFact {
    MethodFact {
        name: name.to_string(),
        span: (1, 1),
        field_uses: fields.iter().map(|s| s.to_string()).collect(),
        sibling_calls: calls.iter().map(|s| s.to_string()).collect(),
    }
}

fn container(name: &str, methods: Vec<MethodFact>) -> ContainerFact {
    ContainerFact {
        name: name.to_string(),
        kind: ContainerKind::Type,
        span: (1, 10),
        methods,
        declared_fields: Vec::new(),
    }
}

// ---- Trivial cases: <2 methods have no defined LCOM4 (spec §6, locked) ----

#[test]
fn empty_container_has_no_finding_and_zero_methods() {
    let c = container("Empty", vec![]);
    let f = analyze(&c);
    assert_eq!(f.methods, 0);
    assert_eq!(f.lcom4, None);
    assert_eq!(f.scope, "file");
}

#[test]
fn single_method_container_has_no_finding() {
    let c = container("Solo", vec![method("only", &["x"], &[])]);
    let f = analyze(&c);
    assert_eq!(f.methods, 1);
    assert_eq!(f.lcom4, None);
}

// ---- Field-use edges ----

// Oracle: both methods touch field "x" -> one shared-field edge -> 1 component.
#[test]
fn two_methods_sharing_a_field_are_one_component() {
    let c = container(
        "Shared",
        vec![method("get", &["x"], &[]), method("set", &["x"], &[])],
    );
    let f = analyze(&c);
    assert_eq!(f.lcom4, Some(1));
}

// Oracle: "get_a" touches only "a", "get_b" touches only "b", no calls between
// them -> no edge at all -> 2 singleton components.
#[test]
fn two_methods_with_disjoint_fields_and_no_calls_are_two_components() {
    let c = container(
        "Disjoint",
        vec![method("get_a", &["a"], &[]), method("get_b", &["b"], &[])],
    );
    let f = analyze(&c);
    assert_eq!(f.lcom4, Some(2));
}

// Oracle: three methods, "a" and "b" share field "x"; "c" touches field "y"
// alone and calls nothing -> {a,b} one component, {c} a second -> 2 total.
#[test]
fn a_method_touching_no_shared_field_is_its_own_component() {
    let c = container(
        "PartlyCohesive",
        vec![
            method("a", &["x"], &[]),
            method("b", &["x"], &[]),
            method("c", &["y"], &[]),
        ],
    );
    let f = analyze(&c);
    assert_eq!(f.lcom4, Some(2));
}

// Oracle: "empty" touches no field and calls nothing -> a genuine isolated
// vertex, its own component, distinct from a cohesive pair beside it.
#[test]
fn a_method_touching_no_fields_at_all_is_its_own_component() {
    let c = container(
        "WithBystander",
        vec![
            method("a", &["x"], &[]),
            method("b", &["x"], &[]),
            method("empty", &[], &[]),
        ],
    );
    let f = analyze(&c);
    assert_eq!(f.lcom4, Some(2));
}

// ---- Method-call edges (Hitz-Montazeri LCOM4's second edge kind) ----

// Oracle: "outer" and "inner" share no field, but "outer" calls "inner" by
// name through the receiver -> the call alone is an edge -> 1 component.
#[test]
fn a_sibling_call_edge_alone_makes_one_component() {
    let c = container(
        "CallLinked",
        vec![
            method("outer", &[], &["inner"]),
            method("inner", &["x"], &[]),
        ],
    );
    let f = analyze(&c);
    assert_eq!(f.lcom4, Some(1));
}

// Oracle: "a" claims to call "ghost", which names no method in this container
// (e.g. it resolved to a free function, or a method on a different receiver
// that the extractor still recorded defensively). No such vertex exists, so
// the reference is inert: "a" and "b" (touching disjoint fields) stay apart.
#[test]
fn a_sibling_call_naming_no_declared_method_is_ignored_not_a_panic() {
    let c = container(
        "DanglingCall",
        vec![method("a", &["x"], &["ghost"]), method("b", &["y"], &[])],
    );
    let f = analyze(&c);
    assert_eq!(f.lcom4, Some(2));
}

// A method calling itself (direct recursion through the receiver) must not
// panic or corrupt the union-find (union of a vertex with itself is a no-op).
#[test]
fn a_self_recursive_call_does_not_panic_or_change_component_count() {
    let c = container(
        "Recursive",
        vec![
            method("walk", &["depth"], &["walk"]),
            method("other", &["unrelated"], &[]),
        ],
    );
    let f = analyze(&c);
    assert_eq!(f.lcom4, Some(2));
}

// ---- Real-world-shaped multi-group case (Stats-style getter/setter pairs) ----

// Oracle: each of the 3 pairs below shares exactly one field with its partner
// and no field with the other pairs, and there are no calls at all -> 3
// disjoint components, mirroring the real ripgrep `Stats` fixture in
// `lang/rust.test.rs` (independently re-derived here at the graph level).
#[test]
fn n_independent_getter_setter_pairs_score_n_components() {
    let c = container(
        "TinyStats",
        vec![
            method("elapsed", &["elapsed"], &[]),
            method("add_elapsed", &["elapsed"], &[]),
            method("searches", &["searches"], &[]),
            method("add_searches", &["searches"], &[]),
            method("matches", &["matches"], &[]),
            method("add_matches", &["matches"], &[]),
        ],
    );
    let f = analyze(&c);
    assert_eq!(f.lcom4, Some(3));
}

// ---- Metamorphic invariants (spec §6.1 step 1) ----

// (iii) Deleting one field-use edge never DECREASES the component count: it
// can only stay the same or increase (removing an edge can only fragment a
// graph further, never merge components).
//
// Oracle: base = {a,b,c} all sharing field "x" via a chain (a-b share x,
// b-c share x) -> 1 component. Mutated = same methods, but "b" no longer
// touches "x" (the shared edge is removed) -> "a" and "c" no longer connect
// through "b"; each is a singleton -> 3 components. 3 >= 1, as required.
#[test]
fn deleting_a_field_use_edge_never_decreases_component_count() {
    let base = container(
        "Chain",
        vec![
            method("a", &["x"], &[]),
            method("b", &["x"], &[]),
            method("c", &["x"], &[]),
        ],
    );
    let base_lcom4 = analyze(&base).lcom4.unwrap();

    let mutated = container(
        "Chain",
        vec![
            method("a", &["x"], &[]),
            method("b", &[], &[]), // the shared-field edge is gone
            method("c", &["x"], &[]),
        ],
    );
    let mutated_lcom4 = analyze(&mutated).lcom4.unwrap();

    assert!(
        mutated_lcom4 >= base_lcom4,
        "removing a field-use edge decreased the component count: {base_lcom4} -> {mutated_lcom4}"
    );
}

// (iv) Two structurally-identical containers (as if the same class appeared
// twice in one file) are analyzed independently and score identically — no
// state leaks from one `analyze` call into the next.
#[test]
fn two_copies_of_the_same_container_score_independently_and_identically() {
    let make = || {
        container(
            "Dup",
            vec![method("a", &["x"], &[]), method("b", &["y"], &[])],
        )
    };
    let first = analyze(&make());
    let second = analyze(&make());
    assert_eq!(first.lcom4, second.lcom4);
    assert_eq!(first.lcom4, Some(2));
}

// (i) Consistent renaming of methods/fields (a pure relabeling — the
// extraction-level "local variable renaming" case is covered per-language in
// `lang/*.test.rs`, since ContainerFact never carries local variable names in
// the first place) preserves LCOM4: the union-find only ever compares name
// equality, so relabeling every occurrence of a name is a graph isomorphism.
#[test]
fn consistent_renaming_of_methods_and_fields_preserves_lcom4() {
    let original = container(
        "Original",
        vec![
            method("get", &["value"], &[]),
            method("set", &["value"], &[]),
            method("reset", &[], &["set"]),
        ],
    );
    let renamed = container(
        "Renamed",
        vec![
            method("get_v2", &["value_v2"], &[]),
            method("set_v2", &["value_v2"], &[]),
            method("reset_v2", &[], &["set_v2"]),
        ],
    );
    assert_eq!(analyze(&original).lcom4, analyze(&renamed).lcom4);
}

// ---- Container-kind passthrough (C's FileModule uses the same math) ----

#[test]
fn file_module_containers_use_the_same_component_math_as_type_containers() {
    let c = ContainerFact {
        name: "translation_unit".to_string(),
        kind: ContainerKind::FileModule,
        span: (1, 50),
        declared_fields: vec!["counter".to_string()],
        methods: vec![
            method("increment", &["counter"], &[]),
            method("reset", &["counter"], &[]),
            method("unrelated_helper", &[], &[]),
        ],
    };
    let f = analyze(&c);
    assert_eq!(f.kind, ContainerKind::FileModule);
    assert_eq!(f.lcom4, Some(2));
}

// ---- Enforcement: cohesion.rs stays language-agnostic ----

// `docs`-adjacent invariant (spec §6.1 step 3): this module must import
// nothing from `tree_sitter` or any per-language module — it consumes only
// the shared `ContainerFact`/`MethodFact` shapes. Checked by scanning this
// crate file's own source text rather than trusting a doc comment.
#[test]
fn cohesion_module_source_never_mentions_tree_sitter() {
    let src = include_str!("cohesion.rs");
    assert!(
        !src.contains("tree_sitter"),
        "cohesion.rs must stay language-agnostic — found a tree_sitter reference"
    );
    assert!(
        !src.contains("crate::metrics::lang"),
        "cohesion.rs must not depend on per-language extractors"
    );
}
