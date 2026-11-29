//! Version-keyed on-disk cache (spec §4, DECISIONS.md D8/D19/D77/D91): bincode files
//! under `<root>/.reprise/cache/g<generation>/`, one per source file, named by
//! xxh3-128 of (relative path ‖ file content ‖ extraction source hash ‖
//! extraction-relevant config). The source hash ([`EXTRACTION_HASH`]) covers the code
//! and the grammars that extraction runs, so a binary built from different sources
//! never reads another's entries, and stale fingerprints never feed baseline or drift
//! comparisons (§12). The generation directory is named by the version legs alone
//! ([`VersionLegs`]), so a scan deletes every other generation ([`evict_stale`]) and a
//! rebuild never strands the old cache on disk.
//!
//! Correctness contract: a cache hit is byte-identical to a cold extraction
//! (asserted by tests/check_baseline.rs). Writes are best-effort — a
//! read-only scan root degrades to cold scans, never to an error.

use crate::config::Config;
use crate::unit::FileUnits;
use std::path::{Path, PathBuf};
use xxhash_rust::xxh3::xxh3_128;

/// The extraction source hash (D91): xxh3-128 of every file under `src/` and the
/// `tree-sitter*` package versions in `Cargo.lock`, computed by `build.rs`
/// (`build/source_hash.rs`). Any change to the code or the grammars that extraction runs
/// moves it, so a cache entry is only ever read by a binary built from the sources that
/// wrote it. A grammar bump therefore needs no edit here; the frontend conformance gate
/// and the `grammar-*.snap` / `unmapped-*.snap` snapshots make it loud
/// (`docs/sp4-grammar-lift-plan.md` §6).
pub const EXTRACTION_HASH: &str = env!("REPRISE_EXTRACTION_HASH");

/// Cache key for one source file (D8: the version-keying IS the filename).
pub fn key(rel_path: &str, content: &str, cfg: &Config) -> u128 {
    key_with(&VersionLegs::current(), rel_path, content, cfg)
}

fn key_with(legs: &VersionLegs, rel_path: &str, content: &str, cfg: &Config) -> u128 {
    let mut buf = Vec::with_capacity(content.len() + 256);
    buf.extend_from_slice(rel_path.as_bytes());
    buf.push(0);
    buf.extend_from_slice(content.as_bytes());
    buf.push(0);
    legs.write(&mut buf);
    // Extraction-relevant config: anything that changes FileUnits content.
    for lit in &cfg.normalize.literal_keep {
        buf.extend_from_slice(lit.as_bytes());
        buf.push(1);
    }
    buf.extend_from_slice(&cfg.thresholds.fold_min_repeats.to_le_bytes());
    buf.extend_from_slice(&cfg.thresholds.min_seq_tokens.to_le_bytes());
    xxh3_128(&buf)
}

/// The version legs every cached artifact depends on: the per-file cache key, the cache's
/// generation directory, and `check`'s base-state snapshot key all fold exactly these. Held
/// as a struct so each keying is unit-testable leg by leg. The source hash subsumes every
/// other version a leg could carry (the fingerprint scheme, the IR vocabulary, the grammar
/// versions), because each is defined under `src/` or in `Cargo.lock`.
#[derive(Clone)]
pub(crate) struct VersionLegs {
    pub(crate) extraction: &'static str,
}

impl VersionLegs {
    /// The legs this binary was built with.
    pub(crate) fn current() -> Self {
        VersionLegs {
            extraction: EXTRACTION_HASH,
        }
    }

    /// Append every leg to `buf`, unambiguously delimited.
    pub(crate) fn write(&self, buf: &mut Vec<u8>) {
        buf.extend_from_slice(self.extraction.as_bytes());
        buf.push(0);
    }

    /// The cache generation these legs name: every entry they could have written lives in
    /// one `g<generation>` directory, so a scan can delete the others wholesale (D77).
    pub(crate) fn generation(&self) -> u64 {
        let mut buf = Vec::new();
        self.write(&mut buf);
        xxhash_rust::xxh3::xxh3_64(&buf)
    }
}

fn cache_dir(root: &Path) -> PathBuf {
    root.join(".reprise").join("cache")
}

/// This binary's generation directory: `<root>/.reprise/cache/g<16 hex>/`. Config-dependent
/// key legs (normalizer, literal keep-list, thresholds) stay in the entry key, so scans under
/// different configs share one generation and never evict each other.
pub fn generation_dir(root: &Path) -> PathBuf {
    cache_dir(root).join(format!("g{:016x}", VersionLegs::current().generation()))
}

fn entry_path(root: &Path, key: u128) -> PathBuf {
    generation_dir(root).join(format!("{key:032x}.bin"))
}

/// What one eviction pass deleted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Eviction {
    pub entries: usize,
    pub bytes: u64,
}

/// `g` + 16 lowercase hex: a generation directory reprise wrote.
fn is_generation_name(name: &str) -> bool {
    name.len() == 17
        && name.starts_with('g')
        && name[1..]
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 32 lowercase hex + `.bin` / `.tmp`: an entry (or torn write) reprise wrote.
fn is_entry_name(name: &str) -> bool {
    let Some(stem) = name
        .strip_suffix(".bin")
        .or_else(|| name.strip_suffix(".tmp"))
    else {
        return false;
    };
    stem.len() == 32 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Delete every cache entry this binary can never read (D77): generation directories other
/// than [`generation_dir`], and flat entries from the pre-generation layout. Only names
/// reprise writes are touched, symlinks are never followed, and every failure is ignored —
/// a concurrent scan by another reprise version can at worst cost a cold extraction. Run
/// once per scan with the cache enabled, before extraction.
pub fn evict_stale(root: &Path) -> Eviction {
    let mut ev = Eviction::default();
    let Ok(top) = std::fs::read_dir(cache_dir(root)) else {
        return ev;
    };
    let live = format!("g{:016x}", VersionLegs::current().generation());
    for entry in top.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        if meta.is_dir() && is_generation_name(name) && name != live {
            let Ok(inner) = std::fs::read_dir(entry.path()) else {
                continue;
            };
            for f in inner.flatten() {
                if let Ok(m) = f.path().symlink_metadata()
                    && m.is_file()
                    && std::fs::remove_file(f.path()).is_ok()
                {
                    ev.entries += 1;
                    ev.bytes += m.len();
                }
            }
            // Fails (and is left for the next scan) if anything but files was inside.
            let _ = std::fs::remove_dir(entry.path());
        } else if meta.is_file()
            && is_entry_name(name)
            && std::fs::remove_file(entry.path()).is_ok()
        {
            ev.entries += 1;
            ev.bytes += meta.len();
        }
    }
    ev
}

/// Load a cached extraction; `path` re-anchors the stored file coordinates
/// (the key covers the relative path, so a moved root still hits). `label_interner`
/// is the CURRENT scan's per-scan interner (interning WP) — a cache hit re-interns
/// the stored `Label::External`/`LitKept` text into it (fresh ids; a different scan's
/// interner, by design — see the interning preamble's cache-serde section). Bytes are
/// read through [`crate::unit::FileUnitsWire`], which is field-for-field identical to
/// the pre-interning `Box<str>`-based `FileUnits` shape, so this reads today's D19
/// blobs (and any future ones written by [`store`]) without a format change.
pub fn load(
    root: &Path,
    key: u128,
    path: &Path,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) -> Option<FileUnits> {
    let bytes = std::fs::read(entry_path(root, key)).ok()?;
    let wire: crate::unit::FileUnitsWire = bincode::deserialize(&bytes).ok()?;
    let mut cached: FileUnits = wire.into_real(label_interner);
    for unit in &mut cached.units {
        unit.file = path.to_path_buf();
    }
    for repeat in &mut cached.repeats {
        repeat.file = path.to_path_buf();
    }
    Some(cached)
}

/// Best-effort write; failures (read-only root, races) are silently ignored.
/// `label_interner` is the CURRENT scan's per-scan interner (interning-id-
/// conversion WP) — `value`'s `Label::External`/`LitKept` ids resolve through it
/// into the wire's plain strings ([`FileUnits::to_wire`]); the D19 bytes this
/// produces are unchanged from pre-interning (ids never touch disk).
pub fn store(
    root: &Path,
    key: u128,
    value: &FileUnits,
    label_interner: &std::sync::Arc<crate::intern::LabelInterner>,
) {
    let dir = generation_dir(root);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    // Self-gitignoring cache dir (like `target/`): scanned repos need no
    // .gitignore edit for `.reprise/` to stay out of version control.
    let ignore = root.join(".reprise").join(".gitignore");
    if !ignore.exists() {
        let _ = std::fs::write(&ignore, "*\n");
    }
    let wire = value.to_wire(label_interner);
    let Ok(bytes) = bincode::serialize(&wire) else {
        return;
    };
    // Write-then-rename so a concurrent reader never sees a torn entry.
    let tmp = dir.join(format!("{key:032x}.tmp"));
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, entry_path(root, key));
    }
}

#[cfg(test)]
mod tests {
    use super::{key, load, store};
    use crate::config::Config;

    /// Interning WP end-to-end: `store` (real per-scan interner) → `load` (a FRESH
    /// per-scan interner, simulating a new process reusing a warm cache) through the
    /// ACTUAL `cache::store`/`cache::load` functions (not a hand-rolled
    /// serialize/deserialize) — a cache hit must be byte-identical to a cold
    /// extraction in every observable way (fingerprint, tree shape), matching this
    /// module's own doc-comment contract.
    #[test]
    fn store_then_load_round_trips_through_a_fresh_label_interner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let cfg = Config::default();
        let src =
            "func f(a int) int {\n\tfor i := 0; i < a; i++ {\n\t\ta += i\n\t}\n\treturn a\n}\n";
        let path = std::path::Path::new("f.go");

        let write_interner = crate::intern::LabelInterner::new();
        let original = crate::unit::extract_file_units_keep_raw(
            path,
            src,
            crate::lang::Lang::Go,
            &cfg,
            &write_interner,
        );
        assert!(!original.units.is_empty(), "fixture produced no units");
        let k = key("f.go", src, &cfg);
        store(root, k, &original, &write_interner);

        let read_interner = crate::intern::LabelInterner::new();
        let reloaded = load(root, k, path, &read_interner).expect("cache hit");

        assert_eq!(original.units.len(), reloaded.units.len());
        for (o, r) in original.units.iter().zip(reloaded.units.iter()) {
            assert_eq!(o.fingerprint, r.fingerprint);
            assert_eq!(o.tree, r.tree);
        }
        assert_eq!(original.raw_trees, reloaded.raw_trees);
    }

    #[test]
    fn generation_moves_with_the_source_hash_and_only_it() {
        use super::VersionLegs;
        let base = VersionLegs::current();
        assert_eq!(base.extraction.len(), 32, "build.rs bakes 32 hex digits");
        let mut other = base.clone();
        other.extraction = "00000000000000000000000000000000";
        assert_ne!(other.generation(), base.generation());
        assert_eq!(VersionLegs::current().generation(), base.generation());
        // The per-file key folds the same leg: an entry written by a build from other
        // sources is never read.
        let cfg = Config::default();
        let k = |l: &VersionLegs| super::key_with(l, "src/a.rs", "fn a() {}", &cfg);
        assert_ne!(k(&other), k(&base));
        assert_eq!(k(&base), key("src/a.rs", "fn a() {}", &cfg));
        // Config is not a leg (generation_dir takes none): scans under different
        // normalizers share one generation and never evict each other.
        let root = std::path::Path::new("/r");
        assert_eq!(super::generation_dir(root), super::generation_dir(root));
        assert!(super::is_generation_name(
            super::generation_dir(root)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
        ));
    }

    #[test]
    fn only_names_reprise_writes_are_eviction_candidates() {
        assert!(super::is_entry_name(&format!("{:032x}.bin", 1u128)));
        assert!(super::is_entry_name(&format!("{:032x}.tmp", 1u128)));
        assert!(!super::is_entry_name("notes.bin"));
        assert!(!super::is_entry_name(&format!("{:032X}.bin", u128::MAX)));
        assert!(super::is_generation_name("g0123456789abcdef"));
        assert!(!super::is_generation_name("g0123"));
        assert!(!super::is_generation_name("keep0123456789ab"));
    }
}
