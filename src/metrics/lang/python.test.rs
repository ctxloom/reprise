use super::*;
use crate::metrics::cohesion;
use crate::metrics::facts::ContainerKind;

fn only_container(src: &str) -> crate::metrics::facts::ContainerFact {
    let facts = extract(std::path::Path::new("fixture.py"), src);
    assert_eq!(
        facts.containers.len(),
        1,
        "expected exactly one container, got {:?}",
        facts.containers.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
    facts.containers.into_iter().next().unwrap()
}

// ============================================================================
// Real-world fixture 1 — cohesive: click's `_Argument` parser node.
// Provenance: benches/corpus/click/src/click/parser.py:185-213.
//
// Oracle: `__init__` sets `self.dest`, `self.nargs`, `self.obj`. `process`
// reads `self.nargs`, `self.dest`, `self.obj` (all three) and never calls
// another method. Two vertices, sharing all three fields -> 1 component.
// ============================================================================
const CLICK_ARGUMENT: &str = r#"
class _Argument:
    def __init__(self, obj, dest, nargs=1):
        self.dest = dest
        self.nargs = nargs
        self.obj = obj

    def process(self, value, state):
        if self.nargs > 1:
            holes = sum(x is UNSET for x in value)
            if holes == len(value):
                value = UNSET
            elif holes != 0:
                raise BadArgumentUsage(
                    "Argument {name!r} takes {nargs} values.".format(
                        name=self.dest, nargs=self.nargs
                    )
                )
        if value == ():
            value = UNSET
        state.opts[self.dest] = value
        state.order.append(self.obj)
"#;

#[test]
fn python_real_world_argument_is_cohesive() {
    let container = only_container(CLICK_ARGUMENT);
    assert_eq!(container.name, "_Argument");
    assert_eq!(container.kind, ContainerKind::Type);
    assert_eq!(container.methods.len(), 2);
    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

// ============================================================================
// Real-world fixture 2 — genuinely disjoint: flask's `TagDict` JSON tag.
// Provenance: benches/corpus/flask/src/flask/json/tag.py:93-116.
//
// Oracle: `check` reads `self.serializer.tags` -> a field use of `serializer`
// (only the FIRST attribute hop off `self` counts, per the uniform rule —
// `.tags` is an attribute of the chain's *result*, not of `self` itself).
// `to_json` reads `self.serializer` -> also a field use of `serializer`.
// `to_python` reads NOTHING off `self` at all (`{key[:-2]: value[key]}`) — it
// is a true isolated vertex. No method calls another.
// Components: {check, to_json} (share "serializer"), {to_python} alone -> 2.
// ============================================================================
const FLASK_TAG_DICT: &str = r#"
class TagDict(JSONTag):
    __slots__ = ()
    key = " di"

    def check(self, value):
        return (
            isinstance(value, dict)
            and len(value) == 1
            and next(iter(value)) in self.serializer.tags
        )

    def to_json(self, value):
        key = next(iter(value))
        return {f"{key}__": self.serializer.tag(value[key])}

    def to_python(self, value):
        key = next(iter(value))
        return {key[:-2]: value[key]}
"#;

#[test]
fn python_real_world_tag_dict_is_two_disjoint_components() {
    let container = only_container(FLASK_TAG_DICT);
    assert_eq!(container.name, "TagDict");
    assert_eq!(container.methods.len(), 3);
    let to_python = container
        .methods
        .iter()
        .find(|m| m.name == "to_python")
        .unwrap();
    assert!(
        to_python.field_uses.is_empty(),
        "to_python touches no `self.*`: {:?}",
        to_python.field_uses
    );
    let check = container
        .methods
        .iter()
        .find(|m| m.name == "check")
        .unwrap();
    assert!(check.field_uses.contains(&"serializer".to_string()));

    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(2));
}

// ============================================================================
// Structural / synthetic tests
// ============================================================================

#[test]
fn staticmethod_and_classmethod_are_excluded_from_the_vertex_set() {
    let src = r#"
class Factory:
    def __init__(self, value):
        self.value = value

    @staticmethod
    def helper(x):
        return x * 2

    @classmethod
    def create(cls, x):
        return cls(x)

    def value_of(self):
        return self.value
"#;
    let container = only_container(src);
    let names: Vec<&str> = container.methods.iter().map(|m| m.name.as_str()).collect();
    assert!(
        !names.contains(&"helper"),
        "staticmethod must be excluded: {names:?}"
    );
    assert!(
        !names.contains(&"create"),
        "classmethod must be excluded: {names:?}"
    );
    assert!(names.contains(&"__init__"));
    assert!(names.contains(&"value_of"));
}

#[test]
fn a_decorator_other_than_staticmethod_or_classmethod_leaves_the_method_eligible() {
    // Only the exact `@staticmethod`/`@classmethod` names are excluded (spec
    // §6.3) — `@property` (or any other decorator) is still a receiver-
    // bearing method and must appear as a vertex.
    let src = r#"
class Box:
    def __init__(self, value):
        self._value = value

    @property
    def value(self):
        return self._value
"#;
    let container = only_container(src);
    let names: Vec<&str> = container.methods.iter().map(|m| m.name.as_str()).collect();
    assert!(
        names.contains(&"value"),
        "a @property method is not static/classmethod and must stay eligible: {names:?}"
    );
    let value = container
        .methods
        .iter()
        .find(|m| m.name == "value")
        .unwrap();
    assert!(value.field_uses.contains(&"_value".to_string()));
}

#[test]
fn a_decorated_nested_class_is_not_mistaken_for_a_method() {
    // `decorated_definition.definition` can be a `class_definition`, not only
    // a `function_definition` (e.g. `@dataclass class Inner: ...` nested in a
    // class body). It must never be treated as a method of the outer class —
    // it becomes its own separate container instead (the whole-tree walk
    // already recurses into class bodies).
    let src = r#"
class Outer:
    def touch(self):
        self.n = 1

    @some_decorator
    class Inner:
        def helper(self):
            return 1
"#;
    let facts = extract(std::path::Path::new("fixture.py"), src);
    assert_eq!(
        facts.containers.len(),
        2,
        "Outer AND Inner are each a container"
    );
    let outer = facts.containers.iter().find(|c| c.name == "Outer").unwrap();
    let names: Vec<&str> = outer.methods.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["touch"],
        "Inner must not leak into Outer's methods"
    );
}

#[test]
fn a_type_annotated_first_parameter_still_yields_a_receiver_name() {
    // `def f(self: "Weird") -> None:` — the first parameter is a
    // `typed_parameter` node, not a bare `identifier`; the name must still
    // be extracted by unwrapping it.
    let src = r#"
class Weird:
    def touch(self: "Weird", n):
        self.count = n

    def read(self):
        return self.count
"#;
    let container = only_container(src);
    assert_eq!(container.methods.len(), 2);
    let touch = container
        .methods
        .iter()
        .find(|m| m.name == "touch")
        .unwrap();
    assert!(touch.field_uses.contains(&"count".to_string()));
    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

#[test]
fn a_defaulted_first_parameter_still_yields_a_receiver_name() {
    // `def f(self=None):` — unusual but syntactically legal; the first
    // parameter is a `default_parameter` node, not a bare `identifier`.
    let src = r#"
class Weird:
    def touch(self=None):
        self.count = 1

    def read(self):
        return self.count
"#;
    let container = only_container(src);
    let touch = container
        .methods
        .iter()
        .find(|m| m.name == "touch")
        .unwrap();
    assert!(touch.field_uses.contains(&"count".to_string()));
    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

#[test]
fn a_selector_on_an_unrelated_local_identifier_is_not_a_receiver_field_use() {
    // The receiver check requires BOTH the object to be an identifier AND
    // its text to equal the receiver name — a local variable's own
    // attribute access/call (`other.field`, `other.run()`, `other` != the
    // receiver) must never be mistaken for one just because it is ALSO a
    // bare identifier attribute/call.
    let src = r#"
class T:
    def touch(self):
        other = Other()
        other.field = 1
        other.run()
        self.n = 2
"#;
    let container = only_container(src);
    let touch = container
        .methods
        .iter()
        .find(|m| m.name == "touch")
        .unwrap();
    assert_eq!(
        touch.field_uses,
        vec!["n".to_string()],
        "other.field/other.run() must not attribute to the receiver: {:?}",
        touch.field_uses
    );
    assert!(touch.sibling_calls.is_empty());
}

#[test]
fn cls_style_receiver_name_is_handled_via_first_parameter_not_literal_self() {
    // A `cls`-first classmethod is excluded by decorator, but a method using
    // an unconventional (non-"self") first-parameter name must still be
    // recognized by POSITION, per §6.3's rule.
    let src = r#"
class Weird:
    def touch(this, n):
        this.count = n

    def read(this):
        return this.count
"#;
    let container = only_container(src);
    assert_eq!(container.methods.len(), 2);
    let read = container.methods.iter().find(|m| m.name == "read").unwrap();
    assert!(read.field_uses.contains(&"count".to_string()));
    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

#[test]
fn a_call_through_self_naming_a_declared_method_is_a_sibling_call() {
    let src = r#"
class Machine:
    def step(self):
        self.advance()

    def advance(self):
        self.state = 1
"#;
    let container = only_container(src);
    let step = container.methods.iter().find(|m| m.name == "step").unwrap();
    assert_eq!(step.sibling_calls, vec!["advance".to_string()]);
    assert!(step.field_uses.is_empty());
}

#[test]
fn a_call_through_a_field_holding_a_callable_is_a_field_use_not_a_method_edge() {
    let src = r#"
class Dispatcher:
    def __init__(self, handler):
        self.handler = handler

    def run(self, x):
        return self.handler(x)
"#;
    let container = only_container(src);
    let run = container.methods.iter().find(|m| m.name == "run").unwrap();
    assert!(run.field_uses.contains(&"handler".to_string()));
    assert!(run.sibling_calls.is_empty());
}

#[test]
fn undeclared_dynamic_attribute_uses_still_count_as_a_field() {
    // §6.2: field-use edges do NOT require the field to be declared anywhere
    // in-file — Python's dynamic-attribute style must still connect methods
    // that both touch the same undeclared name.
    let src = r#"
class Dynamic:
    def set_it(self):
        self.whatever = 1

    def get_it(self):
        return self.whatever
"#;
    let container = only_container(src);
    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

#[test]
fn a_method_with_no_parameters_at_all_has_no_receiver_and_is_excluded() {
    let src = r#"
class Broken:
    def __init__(self):
        self.x = 1

    def no_receiver():
        return 1
"#;
    let container = only_container(src);
    let names: Vec<&str> = container.methods.iter().map(|m| m.name.as_str()).collect();
    assert!(!names.contains(&"no_receiver"));
}

#[test]
fn extract_sets_the_file_path_on_facts() {
    let facts = extract(
        std::path::Path::new("pkg/widgets/foo.py"),
        "class S:\n    pass\n",
    );
    assert_eq!(facts.file, std::path::PathBuf::from("pkg/widgets/foo.py"));
}

#[test]
fn container_and_method_spans_are_1based_line_ranges() {
    // Line 1 is blank (the opening `r#"`/`"` newline); `class Point:` is on
    // line 2 and its body's single method spans lines 3-4.
    let src = "\nclass Point:\n    def get(self):\n        return self.x\n";
    let container = only_container(src);
    assert_eq!(container.span, (2, 4));
    let get = &container.methods[0];
    assert_eq!(get.span, (3, 4));
}

#[test]
fn empty_file_yields_no_containers() {
    let facts = extract(std::path::Path::new("empty.py"), "# nothing here\n");
    assert!(facts.containers.is_empty());
}

#[test]
fn a_class_with_no_methods_yields_a_container_with_zero_methods() {
    let facts = extract(std::path::Path::new("s.py"), "class Empty:\n    pass\n");
    assert_eq!(facts.containers.len(), 1);
    assert_eq!(facts.containers[0].methods.len(), 0);
}

// ---- Metamorphic: local-variable renaming and reformatting ----

const REFORMAT_BASE: &str = "
class Counter:
    def bump(self, amount):
        step = amount
        self.n += step

    def value(self):
        return self.n
";

const REFORMAT_RENAMED_LOCAL: &str = "
class Counter:
    def bump(self, amount):
        delta_value_renamed = amount
        self.n += delta_value_renamed

    def value(self):
        return self.n
";

const REFORMAT_WHITESPACE: &str = "
class Counter:

    def bump(self, amount):
        step = amount

        self.n += step


    def value(self):

        return self.n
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
