use super::*;
use crate::metrics::facts::{CInclude, ImportDetail};

fn c_includes(src: &str) -> Vec<CInclude> {
    let facts = extract(std::path::Path::new("fixture.c"), src);
    facts
        .imports
        .into_iter()
        .map(|f| match f.detail {
            ImportDetail::C { form } => form,
            other => panic!("expected ImportDetail::C, got {other:?}"),
        })
        .collect()
}

fn assert_includes(actual: &[CInclude], expected: &[CInclude]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
    for (a, e) in actual.iter().zip(expected) {
        match (a, e) {
            (CInclude::Quoted(x), CInclude::Quoted(y)) => assert_eq!(x, y),
            (CInclude::System(x), CInclude::System(y)) => assert_eq!(x, y),
            (CInclude::Computed, CInclude::Computed) => {}
            _ => panic!("mismatched include form: {a:?} vs {e:?}"),
        }
    }
}

// ============================================================================
// Real-world fixture — redis's rax.c: five system includes, two quoted
// includes, and ONE computed include (a macro-defined path), all in one
// contiguous block.
// Provenance: benches/corpus/redis/src/rax.c:11-23.
//
// Oracle: `<stdlib.h>`, `<string.h>`, `<stdio.h>`, `<errno.h>`, `<math.h>`
// are `system_lib_string` -> `CInclude::System`. `"rax.h"`,
// `"redisassert.h"` are `string_literal` -> `CInclude::Quoted`. The final
// `#include RAX_MALLOC_INCLUDE` has a bare `identifier` `path` field (the
// macro is never expanded — buildless, D44) -> `CInclude::Computed`, even
// though the `#define` two lines above happens to spell a quoted literal;
// reading the macro body would be preprocessing, which this project does not
// do.
// ============================================================================
const REDIS_RAX_INCLUDES: &str = r#"
#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <errno.h>
#include <math.h>
#include "rax.h"
#include "redisassert.h"

#ifndef RAX_MALLOC_INCLUDE
#define RAX_MALLOC_INCLUDE "rax_malloc.h"
#endif

#include RAX_MALLOC_INCLUDE
"#;

#[test]
fn c_real_world_system_quoted_and_computed_includes_in_one_file() {
    let includes = c_includes(REDIS_RAX_INCLUDES);
    assert_includes(
        &includes,
        &[
            CInclude::System("stdlib.h".to_string()),
            CInclude::System("string.h".to_string()),
            CInclude::System("stdio.h".to_string()),
            CInclude::System("errno.h".to_string()),
            CInclude::System("math.h".to_string()),
            CInclude::Quoted("rax.h".to_string()),
            CInclude::Quoted("redisassert.h".to_string()),
            CInclude::Computed,
        ],
    );
}

// ============================================================================
// Structural: includes nested inside preprocessor conditionals are captured
// AS-IS, on every branch — buildless means `#if`/`#ifdef` is never evaluated
// (D44), so both the `#ifdef` and `#else` branch's includes appear.
// ============================================================================
#[test]
fn includes_under_every_preprocessor_conditional_branch_are_captured() {
    let src = r#"
#ifdef USE_JEMALLOC
#include "jemalloc.h"
#else
#include <stdlib.h>
#endif
"#;
    let includes = c_includes(src);
    assert_includes(
        &includes,
        &[
            CInclude::Quoted("jemalloc.h".to_string()),
            CInclude::System("stdlib.h".to_string()),
        ],
    );
}

#[test]
fn includes_carry_the_preproc_includes_own_line_span() {
    let facts = extract(
        std::path::Path::new("f.c"),
        "\n#include <stdio.h>\nint x;\n",
    );
    assert_eq!(facts.imports.len(), 1);
    assert_eq!(facts.imports[0].span, (2, 2));
}

#[test]
fn an_include_with_no_trailing_newline_at_eof_still_gets_a_single_line_span() {
    // No `\n` after the closing `>` — nothing for the grammar to fold into
    // the directive node, so `end_position()` lands mid-line on the SAME
    // row as `start` (the untrimmed branch of `preproc_line_span`).
    let facts = extract(std::path::Path::new("f.c"), "#include <stdio.h>");
    assert_eq!(facts.imports.len(), 1);
    assert_eq!(facts.imports[0].span, (1, 1));
}

#[test]
fn a_file_with_no_includes_yields_no_import_facts() {
    let facts = extract(
        std::path::Path::new("f.c"),
        "int main(void) { return 0; }\n",
    );
    assert!(facts.imports.is_empty());
}

#[test]
fn c_never_reports_abstract_types() {
    // C has no abstract-type construct (spec §7.3/§8.2): A stays structurally
    // zero, always — even a file full of functions reports zero, never a
    // fabricated nonzero.
    let facts = extract(
        std::path::Path::new("f.c"),
        "#include <stdio.h>\nvoid f(void) {}\n",
    );
    assert_eq!(facts.abstract_types, 0);
    assert_eq!(facts.concrete_types, 0);
}

// ============================================================================
// WP3 conformance gate (§7.2): every kind/field `c.rs` references must still
// exist in the pinned `tree-sitter-c` grammar it links against.
// ============================================================================

#[test]
fn referenced_constructs_exist_in_the_linked_grammar() {
    let dead = crate::metrics::facts::dead_references(
        crate::lang::Lang::C,
        REFERENCED_KINDS,
        REFERENCED_FIELDS,
    );
    assert!(
        dead.is_empty(),
        "c metrics extractor references {} construct(s) absent from the linked grammar: {dead:?}",
        dead.len(),
    );
}
