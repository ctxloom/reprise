//! D19 cache wire-format net.
//!
//! `fixtures/cache_compat/fileunits_wire.bin` is a real `.reprise/cache` blob, written by
//! `reprise scan` over `fixtures/cache_compat/blobsrc.rs`. The cache key cannot protect
//! these bytes: it folds the extraction source hash (D91), which covers `src/` and the
//! tree-sitter crates, not `bincode` or `serde`. So the blob pins the encoding itself:
//! loading it and writing it back must reproduce it exactly, whatever the in-memory
//! representation does (interning's `Kind`/`Field`/`LSym` resolve-to-string serde, the
//! `TreeSlot` serialize shim). A deliberate change to `FileUnitsWire` recaptures the blob
//! the same way: scan a directory holding only `blobsrc.rs` and copy the one entry from
//! `.reprise/cache/g*/`.
//!
//! The second test is the hit-≡-cold contract on the same source: what `cache::store`
//! writes, `cache::load` reads back as the extraction it was given.

use reprise::config::Config;
use reprise::lang::Lang;
use reprise::unit::FileUnitsWire;
use std::path::Path;

const BLOB: &[u8] = include_bytes!("fixtures/cache_compat/fileunits_wire.bin");

#[test]
fn cache_blob_deserializes_and_roundtrips_byte_identically() {
    // Through the wire path `cache::load` uses, re-interning labels into a fresh per-scan
    // interner. `to_wire` must be fed the SAME interner: an `LSym` is a per-scan id.
    let wire: FileUnitsWire =
        bincode::deserialize(BLOB).expect("cache blob no longer deserializes");
    let interner = reprise::intern::LabelInterner::new();
    let fu = wire.into_real(&interner);
    let re = bincode::serialize(&fu.to_wire(&interner)).expect("re-serialize");
    assert_eq!(
        re.as_slice(),
        BLOB,
        "FileUnits wire encoding drifted — if FileUnitsWire changed deliberately, recapture \
         the blob (see this file's doc comment); if only a dependency moved, it changed the \
         bytes of an unchanged shape and the cache key would not have noticed"
    );
}

#[test]
fn a_stored_entry_loads_as_the_extraction_it_was_given() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = include_str!("fixtures/cache_compat/blobsrc.rs");
    let path = Path::new("blobsrc.rs");
    let cfg = Config::default();
    // One interner for both sides: an `LSym` is a per-scan id, and two interners number
    // the same string differently when they meet it in a different order. The bytes on
    // disk hold strings, so the round trip still crosses the wire.
    let interner = reprise::intern::LabelInterner::new();
    let fresh = reprise::unit::extract_file_units_keep_raw(path, src, Lang::Rust, &cfg, &interner);
    assert!(!fresh.units.is_empty(), "fixture produced no units");
    let key = reprise::cache::key("blobsrc.rs", src, &cfg);
    reprise::cache::store(dir.path(), key, &fresh, &interner);
    let hit = reprise::cache::load(dir.path(), key, path, &interner).expect("cache hit");
    assert_eq!(hit.units.len(), fresh.units.len(), "unit count");
    for (a, b) in hit.units.iter().zip(&fresh.units) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.fingerprint, b.fingerprint, "fingerprint of {}", a.name);
        assert_eq!(a.token_count, b.token_count);
        assert_eq!(a.tree, b.tree, "canonical tree of {}", a.name);
    }
    assert_eq!(hit.raw_trees, fresh.raw_trees, "raw trees");
    assert_eq!(hit.suppressed, fresh.suppressed);
}
