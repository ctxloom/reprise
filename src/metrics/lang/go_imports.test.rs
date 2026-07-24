use super::*;
use crate::metrics::facts::ImportDetail;

fn go_imports(src: &str) -> Vec<String> {
    let facts = extract(std::path::Path::new("fixture.go"), src);
    facts
        .imports
        .into_iter()
        .map(|f| match f.detail {
            ImportDetail::Go { path } => path,
            other => panic!("expected ImportDetail::Go, got {other:?}"),
        })
        .collect()
}

// ============================================================================
// Real-world fixture 1 — a grouped import block with one aliased entry.
// Provenance: benches/corpus/cobra/command.go:17-31.
//
// Oracle: `import_declaration`'s child is an `import_spec_list` of ten
// `import_spec`s; the ninth, `flag "github.com/spf13/pflag"`, carries a
// `name` field (the alias `flag`) that `ImportDetail::Go` does not record —
// only the `path` string literal, quotes stripped, matters for resolution.
// ============================================================================
const COBRA_COMMAND_IMPORTS: &str = r#"
package cobra

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"

	flag "github.com/spf13/pflag"
)
"#;

#[test]
fn go_real_world_grouped_import_block_with_an_alias() {
    let imports = go_imports(COBRA_COMMAND_IMPORTS);
    assert_eq!(
        imports,
        vec![
            "bytes",
            "context",
            "errors",
            "fmt",
            "io",
            "os",
            "path/filepath",
            "sort",
            "strings",
            "github.com/spf13/pflag",
        ]
    );
}

// ============================================================================
// Real-world fixture 2 — a bare, unparenthesized single import.
// Provenance: benches/corpus/gin/binding/binding.go:7-9.
//
// Oracle: `import_declaration`'s child is a single `import_spec` directly
// (no `import_spec_list` wrapper) — one fact, `net/http`.
// ============================================================================
const GIN_BINDING_SINGLE_IMPORT: &str = "package binding\n\nimport \"net/http\"\n";

#[test]
fn go_real_world_bare_single_import_with_no_spec_list_wrapper() {
    let imports = go_imports(GIN_BINDING_SINGLE_IMPORT);
    assert_eq!(imports, vec!["net/http".to_string()]);
}

// ============================================================================
// Real-world fixture 3 — two interface declarations (abstractness).
// Provenance: benches/corpus/gin/routergroup.go:5-30.
//
// Oracle: `IRouter` and `IRoutes` are both `type_spec`s whose `type` field is
// `interface_type` -> abstract_types = 2, concrete_types = 0. Also carries
// the fixture's own import block (net/http, path, regexp, strings) as a
// secondary assertion — one file, two Tier-1 facts.
// ============================================================================
const GIN_ROUTERGROUP_INTERFACES: &str = r#"
package gin

import (
	"net/http"
	"path"
	"regexp"
	"strings"
)

// IRouter defines all router handle interface includes single and group router.
type IRouter interface {
	IRoutes
	Group(string, ...HandlerFunc) *RouterGroup
}

// IRoutes defines all router handle interface.
type IRoutes interface {
	Use(...HandlerFunc) IRoutes
}
"#;

#[test]
fn go_real_world_interfaces_count_as_abstract() {
    let facts = extract(
        std::path::Path::new("routergroup.go"),
        GIN_ROUTERGROUP_INTERFACES,
    );
    assert_eq!(facts.abstract_types, 2, "IRouter + IRoutes");
    assert_eq!(facts.concrete_types, 0);
    let imports: Vec<String> = facts
        .imports
        .into_iter()
        .map(|f| match f.detail {
            ImportDetail::Go { path } => path,
            other => panic!("expected ImportDetail::Go, got {other:?}"),
        })
        .collect();
    assert_eq!(imports, vec!["net/http", "path", "regexp", "strings"]);
}

// ============================================================================
// Real-world fixture 4 — one struct declaration (concreteness).
// Provenance: benches/corpus/gin/fs.go:5-15.
//
// Oracle: `OnlyFilesFS` is a `type_spec` whose `type` field is `struct_type`
// -> concrete_types = 1, abstract_types = 0.
// ============================================================================
const GIN_FS_STRUCT: &str = r#"
package gin

import (
	"net/http"
	"os"
)

// OnlyFilesFS implements an http.FileSystem without `Readdir` functionality.
type OnlyFilesFS struct {
	FileSystem http.FileSystem
}
"#;

#[test]
fn go_real_world_struct_counts_as_concrete() {
    let facts = extract(std::path::Path::new("fs.go"), GIN_FS_STRUCT);
    assert_eq!(facts.abstract_types, 0);
    assert_eq!(facts.concrete_types, 1, "OnlyFilesFS");
}

// ============================================================================
// Structural / synthetic tests — import forms not found in the wave-1 corpus.
// ============================================================================

#[test]
fn blank_import_is_still_captured_by_path() {
    // `import _ "database/sql"` — the driver-registration idiom. The `name`
    // field is `blank_identifier`, irrelevant to `ImportDetail::Go`.
    let src = "package p\n\nimport _ \"database/sql\"\n";
    assert_eq!(go_imports(src), vec!["database/sql".to_string()]);
}

#[test]
fn dot_import_is_still_captured_by_path() {
    let src = "package p\n\nimport . \"fmt\"\n";
    assert_eq!(go_imports(src), vec!["fmt".to_string()]);
}

#[test]
fn raw_string_import_path_is_captured() {
    // A raw (backtick) string literal is a legal Go string form for an
    // import path, even though gofmt never emits one.
    let src = "package p\n\nimport `fmt`\n";
    assert_eq!(go_imports(src), vec!["fmt".to_string()]);
}

#[test]
fn imports_carry_the_import_specs_own_line_span() {
    let facts = extract(
        std::path::Path::new("fixture.go"),
        "package p\n\nimport (\n\t\"fmt\"\n)\n",
    );
    assert_eq!(facts.imports.len(), 1);
    assert_eq!(facts.imports[0].span, (4, 4));
}

#[test]
fn a_file_with_no_type_declarations_reports_a_structural_zero() {
    let facts = extract(std::path::Path::new("empty.go"), "package p\n");
    assert_eq!(facts.abstract_types, 0);
    assert_eq!(facts.concrete_types, 0);
}

// ============================================================================
// WP3 conformance gate (§7.2): every kind/field `go.rs` references must
// still exist in the pinned `tree-sitter-go` grammar it links against.
// ============================================================================

#[test]
fn referenced_constructs_exist_in_the_linked_grammar() {
    let dead = crate::metrics::facts::dead_references(
        crate::lang::Lang::Go,
        REFERENCED_KINDS,
        REFERENCED_FIELDS,
    );
    assert!(
        dead.is_empty(),
        "go metrics extractor references {} construct(s) absent from the linked grammar: \
         {dead:?}",
        dead.len(),
    );
}
