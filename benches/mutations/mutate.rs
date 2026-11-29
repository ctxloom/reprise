//! The programmatic Type-1/Type-2 mutation operators, shared by the two oracles that plant
//! mutants: the recall bench (`tests/mutation_recall.rs`, `just bench-mutations`) and the
//! retrieval bake-off (`examples/bakeoff.rs`, `just bench-retrieval`). Both include this file
//! with `#[path = "../benches/mutations/mutate.rs"] mod mutate;`, so the two cannot drift apart.
//! It is test-only code and deliberately not part of the `reprise` library.

use std::collections::BTreeMap;

/// A seed's sidecar TOML: curated rename and literal maps (DECISIONS.md D6: maps are
/// hand-written per seed, independent of the tool's own classifier, and touch no keep-list
/// literals).
#[derive(serde::Deserialize, Default)]
pub struct SeedMeta {
    #[serde(default)]
    pub rename: BTreeMap<String, String>,
    #[serde(default)]
    pub literals: BTreeMap<String, String>,
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Word-boundary replacement without the regex crate. Applies all rules in a
/// single left-to-right pass (longest key wins), so outputs are never re-matched.
pub fn replace_words(src: &str, map: &BTreeMap<String, String>) -> String {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    'outer: while i < bytes.len() {
        let prev_ok = i == 0 || !is_word(bytes[i - 1] as char);
        if prev_ok {
            for key in &keys {
                let k = key.as_bytes();
                if bytes[i..].starts_with(k) {
                    let next = i + k.len();
                    let next_ok = next >= bytes.len() || !is_word(bytes[next] as char);
                    if next_ok {
                        out.push_str(&map[*key]);
                        i = next;
                        continue 'outer;
                    }
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Plain (non-word-boundary) ordered substring replacement for literals.
pub fn replace_literals(src: &str, map: &BTreeMap<String, String>) -> String {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
    let mut out = src.to_string();
    for key in keys {
        out = out.replace(key.as_str(), &map[key]);
    }
    out
}

/// Blank lines and trailing spaces (indentation-safe for Python); Rust is also reindented.
pub fn mutate_whitespace(src: &str, ext: &str) -> String {
    let mut out = String::new();
    for line in src.lines() {
        out.push_str(line);
        if !line.trim().is_empty() {
            out.push_str("   "); // trailing spaces
        }
        out.push('\n');
        out.push('\n'); // blank line between every line (indentation-safe)
    }
    if ext == "rs" {
        // Whitespace is fully insignificant in Rust: also reindent everything.
        out = out
            .lines()
            .map(|l| {
                if l.trim().is_empty() {
                    String::new()
                } else {
                    format!("  {l}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        out.push('\n');
    }
    out
}

/// A full-line comment before each nonempty line, at matching indentation.
pub fn mutate_comments(src: &str, ext: &str) -> String {
    // `#` only for Python; `//` for every other seed language.
    let marker = if ext == "py" {
        "# mutation noise"
    } else {
        "// mutation noise"
    };
    let mut out = String::new();
    for line in src.lines() {
        if !line.trim().is_empty() {
            let indent: String = line.chars().take_while(|c| *c == ' ').collect();
            out.push_str(&indent);
            out.push_str(marker);
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}
