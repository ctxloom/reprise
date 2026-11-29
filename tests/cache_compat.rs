//! D19 cache wire-format compatibility net (Tier-1 drop-trees WP).
//!
//! `fixtures/cache_compat/fileunits_v11.bin` is a real `.reprise/cache` blob written by
//! the `EXTRACTION_VERSION` 11 binary running `reprise scan .` over
//! `fixtures/cache_compat/blobsrc.rs`. Within one extraction version the on-disk
//! `FileUnits` bytes must stay EXACTLY as that binary wrote them, whatever the in-memory
//! representation does (interning's `Kind`/`Field`/`LSym` resolve-to-string serde, the
//! `TreeSlot` serialize shim). A deliberate wire or extraction change bumps
//! `EXTRACTION_VERSION` and recaptures the blob the same way, renamed for the new version.

use reprise::config::Config;
use reprise::lang::Lang;
use reprise::unit::{FileUnits, FileUnitsWire};
use std::path::Path;

const BLOB: &[u8] = include_bytes!("fixtures/cache_compat/fileunits_v11.bin");

/// Deserialize the v11 blob through the interning WP's wire path (the only
/// deserialize path since `FileUnits` stopped deriving `Deserialize`),
/// re-interning labels into a fresh per-scan interner — exactly what
/// `cache::load` does. Returns the interner too (interning-id-conversion WP):
/// `FileUnits` no longer self-serializes (an id-based `LSym` can't resolve
/// without it), so a caller that re-serializes what it loaded must feed back
/// the SAME interner instance via `to_wire`.
fn load_blob() -> (FileUnits, std::sync::Arc<reprise::intern::LabelInterner>) {
    let wire: FileUnitsWire =
        bincode::deserialize(BLOB).expect("v11 cache blob no longer deserializes");
    let interner = reprise::intern::LabelInterner::new();
    let fu = wire.into_real(&interner);
    (fu, interner)
}

#[test]
fn v11_cache_blob_deserializes_and_roundtrips_byte_identically() {
    // Deserialize compatibility: the old-format bytes must still load.
    let (fu, interner) = load_blob();
    // Serialize compatibility: re-serializing what we loaded must reproduce the
    // v11 bytes exactly — proves the current serializer (through both the
    // interning resolve-to-string serde AND the TreeSlot shim) still writes the
    // v11 wire format (no silent D19 format drift).
    let wire = fu.to_wire(&interner);
    let re = bincode::serialize(&wire).expect("re-serialize");
    assert_eq!(
        re.as_slice(),
        BLOB,
        "FileUnits wire format drifted from the v11 cache format — this requires an \
         EXTRACTION_VERSION bump and a recaptured blob"
    );
}

#[test]
fn v11_cache_blob_matches_a_fresh_extraction() {
    // Semantic compatibility (the D19 hit-≡-cold contract): the cached units must
    // equal a fresh extraction of the same committed source. Both sides MUST share
    // one `LabelInterner` (interning-id-conversion WP): `Label::External`/`LitKept`'s
    // `LSym` is a bare per-scan id, and two independently-scoped interners assign
    // different ids to the same string when it's first touched in a different
    // traversal order — comparing across them would spuriously fail even when the
    // trees are semantically identical. A SHARED interner is content-addressed (the
    // same string always resolves to the same id, whichever side interns it first),
    // so this makes the comparison meaningful again.
    let (fu, interner) = load_blob();
    let src = include_str!("fixtures/cache_compat/blobsrc.rs");
    let fresh = reprise::unit::extract_file_units_keep_raw(
        Path::new("blobsrc.rs"),
        src,
        Lang::Rust,
        &Config::default(),
        &interner,
    );
    assert_eq!(fu.units.len(), fresh.units.len(), "unit count");
    for (a, b) in fu.units.iter().zip(&fresh.units) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.fingerprint, b.fingerprint, "fingerprint of {}", a.name);
        assert_eq!(a.token_count, b.token_count);
        assert_eq!(a.tree, b.tree, "canonical tree of {}", a.name);
    }
    assert_eq!(fu.raw_trees, fresh.raw_trees, "raw trees");
    assert_eq!(fu.suppressed, fresh.suppressed);
}
