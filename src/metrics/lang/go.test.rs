use super::*;
use crate::metrics::cohesion;
use crate::metrics::facts::ContainerKind;

fn only_container(src: &str) -> crate::metrics::facts::ContainerFact {
    let facts = extract(std::path::Path::new("fixture.go"), src);
    assert_eq!(
        facts.containers.len(),
        1,
        "expected exactly one container, got {:?}",
        facts.containers.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
    facts.containers.into_iter().next().unwrap()
}

// ============================================================================
// Real-world fixture 1 — cohesive: gin's render.Reader.
// Provenance: benches/corpus/gin/render/reader.go (whole file).
//
// Oracle: `Render` reads `r.ContentLength`/`r.Headers` directly AND calls
// `r.WriteContentType(w)` and `r.writeHeaders(w)` through the receiver.
// `WriteContentType` reads `r.ContentType`. `writeHeaders` reads `r.Headers`.
// All three connect through the two call edges from `Render` (a star) ->
// ONE component.
// ============================================================================
const GIN_READER: &str = r#"
package render

import (
	"io"
	"net/http"
	"strconv"
)

type Reader struct {
	ContentType   string
	ContentLength int64
	Reader        io.Reader
	Headers       map[string]string
}

func (r Reader) Render(w http.ResponseWriter) (err error) {
	r.WriteContentType(w)
	if r.ContentLength >= 0 {
		if r.Headers == nil {
			r.Headers = map[string]string{}
		}
		r.Headers["Content-Length"] = strconv.FormatInt(r.ContentLength, 10)
	}
	r.writeHeaders(w)
	_, err = io.Copy(w, r.Reader)
	return
}

func (r Reader) WriteContentType(w http.ResponseWriter) {
	writeContentType(w, []string{r.ContentType})
}

func (r Reader) writeHeaders(w http.ResponseWriter) {
	header := w.Header()
	for k, v := range r.Headers {
		if header.Get(k) == "" {
			header.Set(k, v)
		}
	}
}
"#;

#[test]
fn go_real_world_reader_is_cohesive() {
    let container = only_container(GIN_READER);
    assert_eq!(container.name, "Reader");
    assert_eq!(container.kind, ContainerKind::Type);
    assert_eq!(container.methods.len(), 3);
    let render = container
        .methods
        .iter()
        .find(|m| m.name == "Render")
        .unwrap();
    assert!(
        render
            .sibling_calls
            .contains(&"WriteContentType".to_string())
    );
    assert!(render.sibling_calls.contains(&"writeHeaders".to_string()));

    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

// ============================================================================
// Real-world fixture 2 — genuinely disjoint: gin's logger.LogFormatterParams.
// Provenance: benches/corpus/gin/logger.go:68-164.
//
// Oracle: `StatusCodeColor` reads only `p.StatusCode`. `LatencyColor` reads
// only `p.Latency`. `MethodColor` reads only `p.Method`. `ResetColor` reads
// NO field at all (`return reset` — a package-level constant, not a struct
// field). `IsOutputColor` reads only `p.isTerm`. No method calls another
// (all five are called externally, from `defaultLogFormatter`, not from each
// other in this excerpt). Five vertices, zero edges -> 5 singleton
// components.
// ============================================================================
const GIN_LOG_FORMATTER_PARAMS: &str = r#"
package gin

import (
	"net/http"
	"time"
)

type LogFormatterParams struct {
	Request *http.Request

	TimeStamp time.Time
	StatusCode int
	Latency time.Duration
	ClientIP string
	Method string
	Path string
	ErrorMessage string
	isTerm bool
	BodySize int
	Keys map[any]any
}

func (p *LogFormatterParams) StatusCodeColor() string {
	code := p.StatusCode
	switch {
	case code >= http.StatusContinue && code < http.StatusOK:
		return white
	default:
		return red
	}
}

func (p *LogFormatterParams) LatencyColor() string {
	latency := p.Latency
	switch {
	case latency < time.Millisecond*100:
		return white
	default:
		return red
	}
}

func (p *LogFormatterParams) MethodColor() string {
	method := p.Method
	switch method {
	case http.MethodGet:
		return blue
	default:
		return reset
	}
}

func (p *LogFormatterParams) ResetColor() string {
	return reset
}

func (p *LogFormatterParams) IsOutputColor() bool {
	return consoleColorMode == forceColor || (consoleColorMode == autoColor && p.isTerm)
}
"#;

#[test]
fn go_real_world_log_formatter_params_is_five_disjoint_components() {
    let container = only_container(GIN_LOG_FORMATTER_PARAMS);
    assert_eq!(container.name, "LogFormatterParams");
    assert_eq!(container.methods.len(), 5);
    let reset_color = container
        .methods
        .iter()
        .find(|m| m.name == "ResetColor")
        .unwrap();
    assert!(
        reset_color.field_uses.is_empty(),
        "ResetColor touches no field: {:?}",
        reset_color.field_uses
    );

    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(5));
}

// ============================================================================
// Structural / synthetic tests
// ============================================================================

#[test]
fn pointer_receiver_type_is_normalized_to_the_bare_type_name() {
    let src = r#"
package p
type T struct { n int }
func (t *T) Inc() { t.n++ }
func (t *T) Get() int { return t.n }
"#;
    let container = only_container(src);
    assert_eq!(container.name, "T");
}

#[test]
fn a_call_through_the_receiver_naming_a_declared_method_is_a_sibling_call() {
    let src = r#"
package p
type M struct { state int }
func (m *M) Step() { m.Advance() }
func (m *M) Advance() { m.state++ }
"#;
    let container = only_container(src);
    let step = container.methods.iter().find(|m| m.name == "Step").unwrap();
    assert_eq!(step.sibling_calls, vec!["Advance".to_string()]);
    assert!(step.field_uses.is_empty());
}

#[test]
fn a_call_through_a_field_holding_a_callable_is_a_field_use_not_a_method_edge() {
    let src = r#"
package p
type D struct { handler func(int) int }
func (d *D) Run(x int) int { return d.handler(x) }
"#;
    let container = only_container(src);
    let run = container.methods.iter().find(|m| m.name == "Run").unwrap();
    assert!(run.field_uses.contains(&"handler".to_string()));
    assert!(run.sibling_calls.is_empty());
}

#[test]
fn arbitrary_receiver_names_are_honored_not_just_conventional_ones() {
    let src = r#"
package p
type X struct { n int }
func (self *X) Bump() { self.n++ }
func (self *X) Get() int { return self.n }
"#;
    let container = only_container(src);
    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

#[test]
fn a_selector_on_an_unrelated_local_identifier_is_not_a_receiver_field_use() {
    // The receiver check requires BOTH the operand to be an identifier AND
    // its text to equal the receiver name — a local variable's own field
    // access (`other.X`, `other` != the receiver) must never be mistaken for
    // one just because it is ALSO a bare identifier selector. Covers both
    // the call-site check (`other.Run()`) and the plain field-access check
    // (`other.X = 1`) — two separate conditions in the extractor.
    let src = r#"
package p
type Other struct { X int }
type T struct { n int }
func (t *T) Touch() {
	other := &Other{}
	other.X = 1
	other.Run()
	t.n = 2
}
"#;
    let container = only_container(src);
    let touch = container
        .methods
        .iter()
        .find(|m| m.name == "Touch")
        .unwrap();
    assert_eq!(
        touch.field_uses,
        vec!["n".to_string()],
        "`other.X` must not register as a field use of the receiver: {:?}",
        touch.field_uses
    );
    assert!(
        touch.sibling_calls.is_empty(),
        "`other.Run()` must not register as a sibling call: {:?}",
        touch.sibling_calls
    );
}

#[test]
fn declared_fields_come_from_the_struct_type_declaration() {
    let src = r#"
package p
type S struct {
	A int
	B string
}
func (s *S) UseA() int { return s.A }
"#;
    let container = only_container(src);
    assert_eq!(
        container.declared_fields,
        vec!["A".to_string(), "B".to_string()]
    );
}

#[test]
fn a_plain_function_with_no_receiver_is_not_a_method() {
    let src = r#"
package p
type T struct { n int }
func Helper() int { return 1 }
func (t *T) Get() int { return t.n }
"#;
    let container = only_container(src);
    let names: Vec<&str> = container.methods.iter().map(|m| m.name.as_str()).collect();
    assert!(!names.contains(&"Helper"));
    assert_eq!(names.len(), 1);
}

#[test]
fn extract_sets_the_file_path_on_facts() {
    let facts = extract(std::path::Path::new("pkg/widgets/foo.go"), "package p\n");
    assert_eq!(facts.file, std::path::PathBuf::from("pkg/widgets/foo.go"));
}

#[test]
fn container_and_method_spans_are_1based_line_ranges() {
    // Line 1 is blank (the opening `r#"` newline); `type Point struct` is on
    // line 3, and the single method (line 5) is entirely on one line.
    let src =
        "\npackage p\ntype Point struct { x int }\n\nfunc (p *Point) Get() int { return p.x }\n";
    let container = only_container(src);
    assert_eq!(container.span, (5, 5));
    let get = &container.methods[0];
    assert_eq!(get.span, (5, 5));
}

#[test]
fn empty_file_yields_no_containers() {
    let facts = extract(std::path::Path::new("empty.go"), "package p\n");
    assert!(facts.containers.is_empty());
}

// ---- Metamorphic: local-variable renaming and reformatting ----

const REFORMAT_BASE: &str = r#"
package p
type Counter struct { n int }
func (c *Counter) Bump(amount int) {
	step := amount
	c.n += step
}
func (c *Counter) Value() int { return c.n }
"#;

const REFORMAT_RENAMED_LOCAL: &str = r#"
package p
type Counter struct { n int }
func (c *Counter) Bump(amount int) {
	deltaValueRenamed := amount
	c.n += deltaValueRenamed
}
func (c *Counter) Value() int { return c.n }
"#;

const REFORMAT_WHITESPACE: &str = "
package p

type Counter struct { n int }

func (c *Counter) Bump(amount int) {

\tstep := amount

\tc.n += step
}


func (c *Counter) Value() int {
\treturn c.n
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
