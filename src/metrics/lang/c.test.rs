use super::*;
use crate::metrics::cohesion;
use crate::metrics::facts::ContainerKind;

fn only_container(src: &str) -> crate::metrics::facts::ContainerFact {
    let facts = extract(std::path::Path::new("fixture.c"), src);
    assert_eq!(
        facts.containers.len(),
        1,
        "expected exactly one FileModule container, got {:?}",
        facts.containers.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
    facts.containers.into_iter().next().unwrap()
}

// ============================================================================
// Real-world fixture 1 — cohesive: redis's MT19937-64 core (the seeded
// generator, `#ifdef`-guarded `main` excluded — it is not part of the
// translation unit under any normal build).
// Provenance: benches/corpus/redis/src/mt19937-64.c:67-167.
//
// Oracle: file-scope statics are `mt` (the state array) and `mti` (the
// cursor). `init_genrand64` writes `mt`/`mti` directly. `init_by_array64`
// touches `mt` directly AND calls `init_genrand64`. `genrand64_int64` touches
// `mt`/`mti` directly AND calls `init_genrand64`. `genrand64_int63`,
// `genrand64_real1`, `genrand64_real2`, `genrand64_real3` touch no static
// directly but each calls `genrand64_int64`. Every function reaches every
// other through `init_genrand64`/`genrand64_int64` as hubs -> ONE component.
// ============================================================================
const REDIS_MT19937: &str = r#"
static unsigned long long mt[312];
static int mti=312+1;

void init_genrand64(unsigned long long seed)
{
    mt[0] = seed;
    for (mti=1; mti<312; mti++)
        mt[mti] = (6364136223846793005ULL * (mt[mti-1] ^ (mt[mti-1] >> 62)) + mti);
}

void init_by_array64(unsigned long long init_key[], unsigned long long key_length)
{
    unsigned long long i, j, k;
    init_genrand64(19650218ULL);
    i=1; j=0;
    k = (312>key_length ? 312 : key_length);
    for (; k; k--) {
        mt[i] = (mt[i] ^ ((mt[i-1] ^ (mt[i-1] >> 62)) * 3935559000370003845ULL)) + init_key[j] + j;
        i++; j++;
        if (i>=312) { mt[0] = mt[312-1]; i=1; }
        if (j>=key_length) j=0;
    }
}

unsigned long long genrand64_int64(void)
{
    unsigned long long x;
    if (mti >= 312) {
        if (mti == 312+1)
            init_genrand64(5489ULL);
        mti = 0;
    }
    x = mt[mti++];
    return x;
}

long long genrand64_int63(void)
{
    return (long long)(genrand64_int64() >> 1);
}

double genrand64_real1(void)
{
    return (genrand64_int64() >> 11) * (1.0/9007199254740991.0);
}

double genrand64_real2(void)
{
    return (genrand64_int64() >> 11) * (1.0/9007199254740992.0);
}

double genrand64_real3(void)
{
    return ((genrand64_int64() >> 12) + 0.5) * (1.0/4503599627370496.0);
}
"#;

#[test]
fn c_real_world_mt19937_core_is_cohesive() {
    let container = only_container(REDIS_MT19937);
    assert_eq!(container.kind, ContainerKind::FileModule);
    // init_genrand64, init_by_array64, genrand64_int64, genrand64_int63,
    // genrand64_real1, genrand64_real2, genrand64_real3 -- 7 functions.
    assert_eq!(container.methods.len(), 7);
    assert_eq!(
        container.declared_fields,
        vec!["mt".to_string(), "mti".to_string()]
    );

    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(1));
}

// ============================================================================
// Real-world fixture 2 — genuinely disjoint: redis's sparkline.c (whole
// file). Provenance: benches/corpus/redis/src/sparkline.c.
//
// Oracle: file-scope statics are `charset`, `charset_fill`, `charset_len`,
// `label_margin_top`. `createSparklineSequence`, `sparklineSequenceAddSample`,
// and `freeSparklineSequence` touch NONE of them (they operate entirely on
// their `struct sequence *seq` parameter) and call no in-file function ->
// three isolated singleton components. `sparklineRenderRange` touches all
// four statics directly. `sparklineRender` touches no static directly but
// calls `sparklineRenderRange` -> those two form a fourth component.
// Total: 4 components.
// ============================================================================
const REDIS_SPARKLINE: &str = r#"
static char charset[] = "_-`";
static char charset_fill[] = "_o#";
static int charset_len = sizeof(charset)-1;
static int label_margin_top = 1;

struct sequence *createSparklineSequence(void) {
    struct sequence *seq = zmalloc(sizeof(*seq));
    seq->length = 0;
    seq->labels = 0;
    seq->samples = NULL;
    seq->min = 0.0f;
    seq->max = 0.0f;
    return seq;
}

void sparklineSequenceAddSample(struct sequence *seq, double value, char *label) {
    label = (label == NULL || label[0] == '\0') ? NULL : zstrdup(label);
    if (seq->length == 0) {
        seq->min = seq->max = value;
    } else {
        if (value < seq->min) seq->min = value;
        else if (value > seq->max) seq->max = value;
    }
    seq->samples = zrealloc(seq->samples,sizeof(struct sample)*(seq->length+1));
    seq->samples[seq->length].value = value;
    seq->samples[seq->length].label = label;
    seq->length++;
    if (label) seq->labels++;
}

void freeSparklineSequence(struct sequence *seq) {
    int j;
    for (j = 0; j < seq->length; j++)
        zfree(seq->samples[j].label);
    zfree(seq->samples);
    zfree(seq);
}

sds sparklineRenderRange(sds output, struct sequence *seq, int rows, int offset, int len, int flags) {
    int j;
    double relmax = seq->max - seq->min;
    int steps = charset_len*rows;
    int row = 0;
    char *chars = zmalloc(len);
    int opt_fill = flags & 1;

    while(1) {
        for (j = 0; j < len; j++) {
            int charidx = j;
            if (charidx >= 0 && charidx < charset_len) {
                chars[j] = opt_fill ? charset_fill[charidx] : charset[charidx];
            }
            if (seq->labels && row-rows < label_margin_top) {
                break;
            }
        }
        break;
    }
    zfree(chars);
    return output;
}

sds sparklineRender(sds output, struct sequence *seq, int columns, int rows, int flags) {
    int j;
    for (j = 0; j < seq->length; j += columns) {
        int sublen = (seq->length-j) < columns ? (seq->length-j) : columns;
        if (j != 0) output = sdscatlen(output,"\n",1);
        output = sparklineRenderRange(output, seq, rows, j, sublen, flags);
    }
    return output;
}
"#;

#[test]
fn c_real_world_sparkline_is_four_disjoint_components() {
    let container = only_container(REDIS_SPARKLINE);
    assert_eq!(container.methods.len(), 5);
    let create = container
        .methods
        .iter()
        .find(|m| m.name == "createSparklineSequence")
        .unwrap();
    assert!(create.field_uses.is_empty());
    assert!(create.sibling_calls.is_empty());

    let render = container
        .methods
        .iter()
        .find(|m| m.name == "sparklineRender")
        .unwrap();
    assert_eq!(
        render.sibling_calls,
        vec!["sparklineRenderRange".to_string()]
    );

    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(4));
}

// ============================================================================
// Structural / synthetic tests
// ============================================================================

#[test]
fn every_function_in_the_file_is_a_vertex_no_static_no_receiver_exclusion() {
    // C has no receiver-less/static-method distinction to exclude (spec §6.3
    // nuance): ALL functions in the translation unit are vertices, even one
    // touching no static at all — a genuinely disconnected helper is exactly
    // the signal this metric exists to surface.
    let src = r#"
static int counter = 0;
void bump(void) { counter++; }
void unrelated_helper(void) { return; }
"#;
    let container = only_container(src);
    assert_eq!(container.methods.len(), 2);
    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(2));
}

#[test]
fn pointer_and_array_declarators_unwrap_to_the_identifier() {
    let src = r#"
static char *name_ptr;
static int table[8];
void set_name(char *n) { name_ptr = n; }
void touch_table(void) { table[0] = 1; }
void use_both(void) { name_ptr = 0; table[1] = 2; }
"#;
    let container = only_container(src);
    assert_eq!(
        container.declared_fields,
        vec!["name_ptr".to_string(), "table".to_string()]
    );
    let finding = cohesion::analyze(&container);
    // set_name/touch_table are each linked to use_both by a shared static ->
    // one component.
    assert_eq!(finding.lcom4, Some(1));
}

#[test]
fn a_local_declaration_shadowing_a_static_name_is_not_counted_as_a_use() {
    let src = r#"
static int level = 0;
void raise_global(void) { level++; }
void shadowed(void) {
    int level = 5;
    level++;
}
"#;
    let container = only_container(src);
    let shadowed = container
        .methods
        .iter()
        .find(|m| m.name == "shadowed")
        .unwrap();
    assert!(
        shadowed.field_uses.is_empty(),
        "the local `level` shadows the static; it must not register as a use: {:?}",
        shadowed.field_uses
    );
    let finding = cohesion::analyze(&container);
    assert_eq!(finding.lcom4, Some(2));
}

#[test]
fn a_parameter_shadowing_a_static_name_is_not_counted_as_a_use() {
    let src = r#"
static int width = 10;
void set_width(int width) { width = width + 1; }
void read_width(void) { int x = width; (void)x; }
"#;
    let container = only_container(src);
    let set_width = container
        .methods
        .iter()
        .find(|m| m.name == "set_width")
        .unwrap();
    assert!(set_width.field_uses.is_empty());
}

#[test]
fn a_call_naming_another_in_file_function_is_a_sibling_call() {
    let src = r#"
void helper(void) { return; }
void caller(void) { helper(); }
"#;
    let container = only_container(src);
    let caller = container
        .methods
        .iter()
        .find(|m| m.name == "caller")
        .unwrap();
    assert_eq!(caller.sibling_calls, vec!["helper".to_string()]);
}

#[test]
fn extract_sets_the_file_path_on_facts() {
    let facts = extract(std::path::Path::new("src/widgets/foo.c"), "int x;\n");
    assert_eq!(facts.file, std::path::PathBuf::from("src/widgets/foo.c"));
}

#[test]
fn container_and_method_spans_are_1based_line_ranges() {
    // Line 1 is blank (the opening `r#"` newline); the one function (line 3)
    // is entirely on one line.
    let src = "\nstatic int n = 0;\nvoid bump(void) { n++; }\n";
    let container = only_container(src);
    assert_eq!(container.span, (3, 3));
    let bump = &container.methods[0];
    assert_eq!(bump.span, (3, 3));
}

#[test]
fn a_non_static_top_level_declaration_is_not_collected_as_a_field() {
    let src = r#"
int visible_global = 0;
static int hidden_static = 0;
void touch(void) { visible_global = 1; hidden_static = 1; }
"#;
    let container = only_container(src);
    assert_eq!(container.declared_fields, vec!["hidden_static".to_string()]);
    let touch = &container.methods[0];
    assert_eq!(touch.field_uses, vec!["hidden_static".to_string()]);
}

#[test]
fn a_local_declaration_without_an_initializer_still_shadows_a_static() {
    // Distinct tree shape from the `int level = 5;` shadow test: no
    // `init_declarator` wrapper, just a bare `identifier` declarator — proves
    // shadow detection doesn't depend on the declaration having an initializer.
    let src = r#"
static int level = 0;
void shadowed(void) {
    int level;
    level = 5;
}
"#;
    let container = only_container(src);
    let shadowed = &container.methods[0];
    assert!(
        shadowed.field_uses.is_empty(),
        "the uninitialized local `level` must still shadow the static: {:?}",
        shadowed.field_uses
    );
}

#[test]
fn every_c_file_is_a_file_module_container_even_when_empty() {
    // Unlike Rust (keyed off `impl` presence) or Python (keyed off `class`
    // presence), the C container IS the translation unit (spec §6.3): "every
    // .c AND .h" gets exactly one `FileModule`, even with zero functions —
    // there is no optional declaration to be absent.
    let facts = extract(std::path::Path::new("empty.c"), "\n");
    assert_eq!(facts.containers.len(), 1);
    assert_eq!(facts.containers[0].kind, ContainerKind::FileModule);
    assert_eq!(facts.containers[0].methods.len(), 0);
}

#[test]
fn a_header_file_is_a_file_module_too() {
    let facts = extract(
        std::path::Path::new("fixture.h"),
        "static inline int add1(int x) { return x + 1; }\nstatic inline int add2(int x) { return x + 2; }\n",
    );
    assert_eq!(facts.containers.len(), 1);
    assert_eq!(facts.containers[0].kind, ContainerKind::FileModule);
}

// ---- Metamorphic: local-variable renaming and reformatting ----

const REFORMAT_BASE: &str = r#"
static int n = 0;
void bump(int amount) {
    int step = amount;
    n += step;
}
int value(void) { return n; }
"#;

const REFORMAT_RENAMED_LOCAL: &str = r#"
static int n = 0;
void bump(int amount) {
    int delta_value_renamed = amount;
    n += delta_value_renamed;
}
int value(void) { return n; }
"#;

const REFORMAT_WHITESPACE: &str = "
static int n = 0;


void bump(int amount)
{
    int step = amount;

    n += step;
}

int value(void)
{
    return n;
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

// ============================================================================
// Precision probe: how often is the function-wide shadow approximation
// actually exercised on real C?
// ============================================================================

/// The module doc records a known unsoundness: a local or parameter sharing a
/// file-static's name suppresses EVERY use of that name in the function, not
/// only the uses after the declaration. That trade buys buildless, resolution-
/// free extraction — but its cost was argued, never measured, and the error is
/// in the unsafe direction: suppressing a real use DROPS an edge, which splits
/// a component and reports a file as LESS cohesive than it is.
///
/// This probe measures the frequency of the shadowing condition on real code,
/// using the SAME `collect_top_level`/`shadow_set` the extractor uses — a
/// reimplementation here would be the exact duplication this tool exists to
/// catch, and would drift from the code it claims to measure.
///
/// Ignored by default: it needs `just corpus-fetch`. Run with
/// `cargo test --lib c_shadow_approximation -- --ignored --nocapture`.
#[test]
#[ignore = "needs benches/corpus; run explicitly to refresh the measurement"]
fn c_shadow_approximation_frequency_on_real_code() {
    let mut files = 0usize;
    let mut functions = 0usize;
    let mut statics_seen = 0usize;
    let mut shadowed_pairs = 0usize;
    let mut affected_files = Vec::new();

    for repo in ["redis", "curl"] {
        let root = std::path::Path::new("benches/corpus").join(repo);
        if !root.exists() {
            eprintln!("skipping {repo}: not fetched");
            continue;
        }
        for path in c_sources(&root) {
            let Ok(src) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut parser = tree_sitter::Parser::new();
            if parser
                .set_language(&crate::lang::Lang::C.ts_language())
                .is_err()
            {
                continue;
            }
            let Some(tree) = parser.parse(&src, None) else {
                continue;
            };
            let mut statics = Vec::new();
            let mut funcs = Vec::new();
            collect_top_level(tree.root_node(), &src, &mut statics, &mut funcs);
            if statics.is_empty() {
                continue;
            }
            files += 1;
            statics_seen += statics.len();
            let mut file_hits = 0usize;
            for f in &funcs {
                functions += 1;
                let shadow = shadow_set(*f, &src);
                let hits = statics.iter().filter(|s| shadow.contains(*s)).count();
                shadowed_pairs += hits;
                file_hits += hits;
            }
            if file_hits > 0 {
                affected_files.push((path.display().to_string(), file_hits));
            }
        }
    }

    if files == 0 {
        eprintln!("corpus absent — nothing measured");
        return;
    }

    affected_files.sort_by_key(|f| std::cmp::Reverse(f.1));
    eprintln!("--- C shadow-approximation probe ---");
    eprintln!("files with >=1 file-static: {files}");
    eprintln!("functions examined:         {functions}");
    eprintln!("file-static declarations:   {statics_seen}");
    eprintln!("(function, static) pairs suppressed by shadowing: {shadowed_pairs}");
    eprintln!("files affected: {}", affected_files.len());
    for (f, n) in affected_files.iter().take(15) {
        eprintln!("  {n:4}  {f}");
    }
}

/// Every `.c` under `root`, excluding redis's vendored `deps/` — third-party
/// sources are neither the project's code nor representative of its
/// conventions, and counting them corrupts the denominator.
fn c_sources(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if name != "deps" && name != ".git" && name != "tests" {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "c") {
                out.push(path);
            }
        }
    }
    out
}
