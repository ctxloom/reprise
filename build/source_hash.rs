//! The extraction source hash (D91): one digest of every input that decides what extraction
//! produces, computed by `build.rs` and baked into the binary as
//! `env!("REPRISE_EXTRACTION_HASH")`. The per-file cache key, the cache generation directory,
//! and `check`'s base-state snapshot key all fold it (`cache::VersionLegs`), so two builds
//! share cache entries only if they were built from the same sources.
//!
//! The inputs:
//! - every file under `src/`, by its `/`-separated path relative to `src/` and its bytes;
//! - the `name/version` of every `tree-sitter` and `tree-sitter-*` package in `Cargo.lock`
//!   (the runtime and the grammars shape every parse tree).
//!
//! Deterministic: paths are sorted, every field is length-prefixed, and nothing absolute, no
//! timestamp, and no build environment enters the digest. Other dependencies are not hashed;
//! the wire bytes `bincode`/`serde` write are pinned by `tests/cache_compat.rs` instead.
//!
//! This file is compiled twice: as a module of `build.rs`, and by `tests/source_hash.rs`.

use std::io;
use std::path::{Path, PathBuf};
use xxhash_rust::xxh3::Xxh3;

/// Every regular file under `src_root`, as sorted `/`-separated paths relative to it.
/// Symlinks are not followed.
pub fn source_files(src_root: &Path) -> io::Result<Vec<String>> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) -> io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|n| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("non-UTF-8 file name under src/: {n:?}"),
                )
            })?;
            let rel = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else if kind.is_file() {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(src_root, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// `name/version` of every `tree-sitter` / `tree-sitter-*` package in a `Cargo.lock`, sorted.
pub fn grammar_versions(cargo_lock: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut name: Option<&str> = None;
    for line in cargo_lock.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            name = None;
        } else if let Some(v) = quoted_value(line, "name") {
            name = Some(v);
        } else if let Some(v) = quoted_value(line, "version")
            && let Some(n) = name.take()
            && (n == "tree-sitter" || n.starts_with("tree-sitter-"))
        {
            out.push(format!("{n}/{v}"));
        }
    }
    out.sort();
    out
}

/// `key = "value"` → `value`.
fn quoted_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.strip_prefix(key)?
        .trim_start()
        .strip_prefix('=')?
        .trim()
        .strip_prefix('"')?
        .strip_suffix('"')
}

/// The digest of `files` (relative path, bytes) and `grammars`, in the order given.
pub fn digest<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    grammars: &[String],
) -> u128 {
    let mut h = Xxh3::new();
    let mut field = |bytes: &[u8]| {
        h.update(&(bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    for (path, bytes) in files {
        field(b"file");
        field(path.as_bytes());
        field(bytes);
    }
    for g in grammars {
        field(b"grammar");
        field(g.as_bytes());
    }
    h.digest128()
}

/// The extraction hash of the crate rooted at `manifest_dir`: its `src/` tree and its
/// `Cargo.lock`'s tree-sitter packages. Returns the digest and the files it read (absolute),
/// for `cargo:rerun-if-changed`.
pub fn extraction_hash(manifest_dir: &Path) -> io::Result<(u128, Vec<PathBuf>)> {
    let src = manifest_dir.join("src");
    let lock_path = manifest_dir.join("Cargo.lock");
    let lock = std::fs::read_to_string(&lock_path)?;
    let rels = source_files(&src)?;
    let mut contents = Vec::with_capacity(rels.len());
    for rel in &rels {
        contents.push(std::fs::read(src.join(rel))?);
    }
    let hash = digest(
        rels.iter()
            .map(String::as_str)
            .zip(contents.iter().map(Vec::as_slice)),
        &grammar_versions(&lock),
    );
    Ok((hash, vec![src, lock_path]))
}
