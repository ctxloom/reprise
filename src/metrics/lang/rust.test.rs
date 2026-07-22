use super::*;
use crate::metrics::cohesion;
use crate::metrics::facts::ContainerKind;

fn only_container(src: &str) -> crate::metrics::facts::ContainerFact {
    let facts = extract(std::path::Path::new("fixture.rs"), src);
    assert_eq!(
        facts.containers.len(),
        1,
        "expected exactly one container, got {:?}",
        facts.containers.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
    facts.containers.into_iter().next().unwrap()
}

// ============================================================================
// Real-world fixture 1 — cohesive: `LineStep` (a hand-rolled line iterator).
// Provenance: benches/corpus/ripgrep/crates/searcher/src/lines.rs:49-108.
//
// Oracle (by eye):
//   - `new` has no `self` parameter -> excluded from the vertex set.
//   - `next` calls `self.next_impl(bytes)` -> a sibling-call edge to `next_impl`.
//   - `next_match` calls `self.next_impl(bytes)` -> a sibling-call edge to `next_impl`.
//   - `next_impl` touches `self.end`, `self.pos` (read and written), and
//     `self.line_term` (passed as a plain argument to `find_byte`) — all
//     three are direct `self.` field accesses, so all three register as
//     field uses regardless of position (argument, condition, assignment
//     target). Irrelevant to the component count here since `next_impl` is
//     the only method that touches any field at all; the others connect to
//     it purely by calling it.
//   Vertices: {next, next_match, next_impl} — a 3-vertex star through
//   next_impl (two call edges). One connected component -> LCOM4 = 1.
// ============================================================================
const RG_LINE_STEP: &str = r#"
#[derive(Debug)]
pub struct LineStep {
    line_term: u8,
    pos: usize,
    end: usize,
}

impl LineStep {
    pub fn new(line_term: u8, start: usize, end: usize) -> LineStep {
        LineStep { line_term, pos: start, end }
    }

    pub fn next(&mut self, bytes: &[u8]) -> Option<(usize, usize)> {
        self.next_impl(bytes)
    }

    pub(crate) fn next_match(&mut self, bytes: &[u8]) -> Option<Match> {
        self.next_impl(bytes).map(|(s, e)| Match::new(s, e))
    }

    #[inline(always)]
    fn next_impl(&mut self, mut bytes: &[u8]) -> Option<(usize, usize)> {
        bytes = &bytes[..self.end];
        match bytes[self.pos..].find_byte(self.line_term) {
            None => {
                if self.pos < bytes.len() {
                    let m = (self.pos, bytes.len());
                    self.pos = m.1;
                    Some(m)
                } else {
                    None
                }
            }
            Some(line_end) => {
                let m = (self.pos, self.pos + line_end + 1);
                self.pos = m.1;
                Some(m)
            }
        }
    }
}
"#;

#[test]
fn rust_real_world_line_step_is_cohesive() {
    let container = only_container(RG_LINE_STEP);
    assert_eq!(container.name, "LineStep");
    assert_eq!(container.kind, ContainerKind::Type);
    // `new` (no `self`) must not appear as a vertex.
    let names: Vec<&str> = container.methods.iter().map(|m| m.name.as_str()).collect();
    assert!(
        !names.contains(&"new"),
        "associate fn `new` must be excluded: {names:?}"
    );
    assert_eq!(
        names.len(),
        3,
        "expected next/next_match/next_impl: {names:?}"
    );

    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

// ============================================================================
// Real-world fixture 2 — genuinely disjoint: ripgrep printer `Stats`' inherent
// impl, getters paired with setters, each pair touching exactly one field.
// Provenance: benches/corpus/ripgrep/crates/printer/src/stats.rs:13-105
// (only the `impl Stats { .. }` block; the `Add`/`AddAssign`/`Serialize` impls
// in the same real file are deliberately NOT included in this fixture, since
// the Rust extraction rule merges every impl of one self-type in a file and
// including them would fold everything into one component through shared
// field touches — the point of this fixture is the OPPOSITE case).
//
// Oracle: `new` has no `self` -> excluded. The other 14 methods are 7
// getter/setter pairs; each pair shares exactly one field and no method
// calls another -> 7 disjoint components -> LCOM4 = 7.
// ============================================================================
const RG_STATS: &str = r#"
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    elapsed: NiceDuration,
    searches: u64,
    searches_with_match: u64,
    bytes_searched: u64,
    bytes_printed: u64,
    matched_lines: u64,
    matches: u64,
}

impl Stats {
    pub fn new() -> Stats {
        Stats::default()
    }

    pub fn elapsed(&self) -> Duration {
        self.elapsed.0
    }

    pub fn searches(&self) -> u64 {
        self.searches
    }

    pub fn searches_with_match(&self) -> u64 {
        self.searches_with_match
    }

    pub fn bytes_searched(&self) -> u64 {
        self.bytes_searched
    }

    pub fn bytes_printed(&self) -> u64 {
        self.bytes_printed
    }

    pub fn matched_lines(&self) -> u64 {
        self.matched_lines
    }

    pub fn matches(&self) -> u64 {
        self.matches
    }

    pub fn add_elapsed(&mut self, duration: Duration) {
        self.elapsed.0 += duration;
    }

    pub fn add_searches(&mut self, n: u64) {
        self.searches += n;
    }

    pub fn add_searches_with_match(&mut self, n: u64) {
        self.searches_with_match += n;
    }

    pub fn add_bytes_searched(&mut self, n: u64) {
        self.bytes_searched += n;
    }

    pub fn add_bytes_printed(&mut self, n: u64) {
        self.bytes_printed += n;
    }

    pub fn add_matched_lines(&mut self, n: u64) {
        self.matched_lines += n;
    }

    pub fn add_matches(&mut self, n: u64) {
        self.matches += n;
    }
}
"#;

#[test]
fn rust_real_world_stats_getters_setters_are_seven_disjoint_pairs() {
    let container = only_container(RG_STATS);
    assert_eq!(container.name, "Stats");
    assert_eq!(
        container.methods.len(),
        14,
        "new() must be excluded (no self)"
    );
    assert_eq!(
        container.declared_fields,
        vec![
            "elapsed",
            "searches",
            "searches_with_match",
            "bytes_searched",
            "bytes_printed",
            "matched_lines",
            "matches",
        ]
    );

    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(7));
}

// ============================================================================
// Structural / synthetic tests
// ============================================================================

#[test]
fn inherent_and_trait_impls_of_the_same_type_merge_into_one_container() {
    let src = r#"
        struct Point { x: i32, y: i32 }

        impl Point {
            fn manhattan(&self) -> i32 {
                self.x + self.y
            }
        }

        impl std::fmt::Display for Point {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "{},{}", self.x, self.y)
            }
        }
    "#;
    let container = only_container(src);
    assert_eq!(container.name, "Point");
    let names: Vec<&str> = container.methods.iter().map(|m| m.name.as_str()).collect();
    assert!(names.contains(&"manhattan"));
    assert!(names.contains(&"fmt"));
}

#[test]
fn a_scoped_self_type_name_is_resolved_to_its_bare_name() {
    // `impl module::Type { .. }` — the `type` field is a
    // `scoped_type_identifier`, not a bare `type_identifier`.
    let src = r#"
        mod inner {
            pub struct Widget { pub count: i32 }
        }
        impl inner::Widget {
            fn bump(&mut self) { self.count += 1; }
        }
    "#;
    let container = only_container(src);
    assert_eq!(container.name, "Widget");
}

#[test]
fn generics_are_stripped_from_the_self_type_name() {
    let src = r#"
        struct Wrapper<T> { inner: T }
        impl<T> Wrapper<T> {
            fn get(&self) -> &T { &self.inner }
        }
    "#;
    let container = only_container(src);
    assert_eq!(container.name, "Wrapper");
}

#[test]
fn enum_variant_struct_fields_are_collected_as_declared_fields() {
    let src = r#"
        enum Shape {
            Circle { radius: f64 },
            Square { side: f64 },
        }
        impl Shape {
            fn area(&self) -> f64 {
                match self {
                    Shape::Circle { radius } => radius * radius,
                    Shape::Square { side } => side * side,
                }
            }
        }
    "#;
    let container = only_container(src);
    assert_eq!(container.name, "Shape");
    assert_eq!(
        container.declared_fields,
        vec!["radius".to_string(), "side".to_string()]
    );
}

// Method-call vs field-use disambiguation (spec §6.2): `recv.x(...)` is a
// method edge ONLY when `x` names a declared method of the SAME container;
// a field that happens to hold something callable is a field use instead.
#[test]
fn a_call_through_a_field_holding_a_callable_is_a_field_use_not_a_method_edge() {
    let src = r#"
        struct Dispatcher { handler: fn(i32) -> i32, count: i32 }
        impl Dispatcher {
            fn run(&mut self, x: i32) -> i32 {
                self.count += 1;
                (self.handler)(x)
            }
        }
    "#;
    let container = only_container(src);
    let run = container.methods.iter().find(|m| m.name == "run").unwrap();
    assert!(
        run.field_uses.contains(&"handler".to_string()),
        "handler must be a field use: {:?}",
        run.field_uses
    );
    assert!(
        run.sibling_calls.is_empty(),
        "handler is not a declared method, so no sibling call: {:?}",
        run.sibling_calls
    );
}

#[test]
fn a_call_through_self_naming_a_declared_method_is_a_sibling_call() {
    let src = r#"
        struct Machine { state: i32 }
        impl Machine {
            fn step(&mut self) {
                self.advance();
            }
            fn advance(&mut self) {
                self.state += 1;
            }
        }
    "#;
    let container = only_container(src);
    let step = container.methods.iter().find(|m| m.name == "step").unwrap();
    assert_eq!(step.sibling_calls, vec!["advance".to_string()]);
    assert!(step.field_uses.is_empty());
}

#[test]
fn tuple_struct_field_access_by_index_is_a_field_use() {
    let src = r#"
        struct Pair(i32, i32);
        impl Pair {
            fn sum(&self) -> i32 {
                self.0 + self.1
            }
        }
    "#;
    let container = only_container(src);
    let sum = &container.methods[0];
    assert!(sum.field_uses.contains(&"0".to_string()));
    assert!(sum.field_uses.contains(&"1".to_string()));
}

#[test]
fn extract_sets_the_file_path_on_facts() {
    let facts = extract(std::path::Path::new("src/widgets/foo.rs"), "struct S;");
    assert_eq!(facts.file, std::path::PathBuf::from("src/widgets/foo.rs"));
}

#[test]
fn container_and_method_spans_are_1based_line_ranges() {
    // Lines counted by hand: line 1 is the string literal's opening blank
    // line (the `r#"` newline), so `struct Point` starts at line 2, the
    // `impl` block spans lines 4-8, and `get` (line 5) alone spans exactly
    // one line (its body is a single line).
    let src = "\nstruct Point { x: i32 }\n\nimpl Point {\n    fn get(&self) -> i32 { self.x }\n}\n";
    let container = only_container(src);
    assert_eq!(container.span, (4, 6));
    let get = &container.methods[0];
    assert_eq!(get.span, (5, 5));
}

#[test]
fn empty_file_yields_no_containers() {
    let facts = extract(std::path::Path::new("empty.rs"), "// nothing here\n");
    assert!(facts.containers.is_empty());
}

#[test]
fn a_struct_with_no_impl_yields_no_container() {
    // A struct alone (no methods anywhere) contributes no ContainerFact:
    // there is nothing for LCOM4 to say about a type with zero methods, and
    // the container set here is driven by impl blocks (§6.3: "aggregated by
    // self-type text" — the aggregation key IS the impl block).
    let facts = extract(std::path::Path::new("s.rs"), "struct Lonely { x: i32 }");
    assert!(facts.containers.is_empty());
}

// ---- Metamorphic: local-variable renaming and reformatting (spec §6.1) ----

const REFORMAT_BASE: &str = r#"
struct Counter { n: i32 }
impl Counter {
    fn bump(&mut self, amount: i32) {
        let step = amount;
        self.n += step;
    }
    fn value(&self) -> i32 { self.n }
}
"#;

const REFORMAT_RENAMED_LOCAL: &str = r#"
struct Counter { n: i32 }
impl Counter {
    fn bump(&mut self, amount: i32) {
        let delta_value_renamed = amount;
        self.n += delta_value_renamed;
    }
    fn value(&self) -> i32 { self.n }
}
"#;

const REFORMAT_WHITESPACE: &str = "
struct Counter { n: i32 }


impl Counter
{
    fn bump(&mut self, amount: i32)
    {
        let step = amount;

        self.n += step;
    }

    fn value(&self) -> i32
    {
        self.n
    }
}
";

#[test]
fn renaming_a_local_variable_does_not_change_lcom4() {
    let base = cohesion::analyze(&only_container(REFORMAT_BASE)).lcom4;
    let renamed = cohesion::analyze(&only_container(REFORMAT_RENAMED_LOCAL)).lcom4;
    assert_eq!(base, renamed);
    assert_eq!(base, Some(1));
}

#[test]
fn reformatting_does_not_change_lcom4() {
    let base = cohesion::analyze(&only_container(REFORMAT_BASE)).lcom4;
    let reformatted = cohesion::analyze(&only_container(REFORMAT_WHITESPACE)).lcom4;
    assert_eq!(base, reformatted);
}
