//! Interning WP (session `stark-mixed-front`, `interning.plan.md`) — characterization
//! tests pinned BEFORE any production change (Stage 2 step 0). These MUST stay green
//! through every wave of the refactor:
//!
//! - `fingerprint_snapshot_is_stable`: every unit's fingerprint across the wild
//!   fixtures, under both normalizers, hashed into one literal. A change here means a
//!   fingerprint moved. Re-pin only for a deliberate extraction change that bumps
//!   `EXTRACTION_VERSION` (last: v11, macro token-tree operators, D80).
//! - `d19_blob_bytes_are_stable`: the D19 on-disk cache format (what `cache::store`
//!   would write) for one fixed fixture file, hashed into a literal. Whether this stays
//!   green AFTER the refactor is the FACTUAL test that decides the `EXTRACTION_VERSION`
//!   bump question (P4, one-bump-campaign-wide) — not eyeballing/opinion.

use reprise::config::{Config, Normalizer};
use std::path::PathBuf;
use xxhash_rust::xxh3::xxh3_128;

fn wild_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/wild")
}

/// Non-C wild fixture dirs (historical normalizer supports these).
const WILD_DIRS: &[&str] = &[
    "w1_gin_marshalxml",
    "w2_ripgrep_bytecount",
    "w3_ripgrep_sort",
    "w4_serde_end",
    "w5_serde_tagorcontent",
    "w6_flask_maxprops",
    "w7_click_chunkpump",
    "w8_ripgrep_convert",
    "w9_ripgrep_cpufeatures",
];

/// C-only wild fixture dirs (IR normalizer only — C has no historical profile).
const WILD_C_DIRS: &[&str] = &["wc1_ext4_extspaceroot", "wc2_ext4_mbbits"];

/// Extract every unit's fingerprint from `dirs` under `normalizer`, sorted into a
/// deterministic order, then fold into one xxh3-128 over the concatenated
/// little-endian fingerprint bytes (spec: one hash over the sorted list, not one
/// assertion per unit — keeps this test small and still exhaustive).
fn fingerprint_digest(dirs: &[&str], normalizer: Normalizer) -> u128 {
    let mut cfg = Config::default();
    cfg.normalize.normalizer = normalizer;
    cfg.cache.mode = reprise::config::CacheMode::Off;
    let mut fps: Vec<(String, (u32, u32), String, u128)> = Vec::new();
    for dir in dirs {
        let root = wild_root().join(dir);
        assert!(root.is_dir(), "missing wild fixture {dir}");
        let corpus = reprise::corpus_units(&root, &cfg)
            .unwrap_or_else(|e| panic!("corpus_units({dir}) under {normalizer:?} failed: {e}"));
        for u in &corpus.units {
            fps.push((
                u.file.to_string_lossy().into_owned(),
                u.byte_span,
                u.name.clone(),
                u.fingerprint,
            ));
        }
    }
    fps.sort();
    assert!(!fps.is_empty(), "no units extracted for {dirs:?}");
    let mut buf = Vec::with_capacity(fps.len() * 16);
    for (_, _, _, fp) in &fps {
        buf.extend_from_slice(&fp.to_le_bytes());
    }
    xxh3_128(&buf)
}

#[test]
fn fingerprint_snapshot_is_stable_historical() {
    let digest = fingerprint_digest(WILD_DIRS, Normalizer::Historical);
    assert_eq!(
        format!("{digest:032x}"),
        "e3ad1949bfca6159672b0bbd2637b28b",
        "historical-normalizer fingerprint digest drifted — the interning WP must not \
         move any fingerprint; if this fails after a change, that change broke the \
         byte-identical-fingerprints invariant, not this test"
    );
}

#[test]
fn fingerprint_snapshot_is_stable_ir() {
    let mut dirs: Vec<&str> = WILD_DIRS.to_vec();
    dirs.extend_from_slice(WILD_C_DIRS);
    let digest = fingerprint_digest(&dirs, Normalizer::Ir);
    assert_eq!(
        format!("{digest:032x}"),
        "e2449b6ddedd9afaceeef9d3b8ac2787",
        "ir-normalizer fingerprint digest drifted — the interning WP must not move any \
         fingerprint; if this fails after a change, that change broke the \
         byte-identical-fingerprints invariant, not this test"
    );
}

/// The D19 on-disk cache format for one fixed fixture file (`w1_gin_marshalxml/a.go`,
/// IR normalizer, default config) — exactly the bytes `cache::store` would write
/// (`bincode::serialize(&FileUnits)`). Hashed rather than stored verbatim (the blob is
/// several KB). This test's continued greenness AFTER the interning refactor is the
/// factual evidence for the `EXTRACTION_VERSION` bump decision (P4): stays green ⇒
/// wire format is byte-identical ⇒ no bump; goes red ⇒ format changed ⇒ bump to 7.
#[test]
fn d19_blob_bytes_are_stable() {
    let src = std::fs::read_to_string(wild_root().join("w1_gin_marshalxml").join("a.go"))
        .expect("read fixture");
    // The serialized `FileUnits` embeds `Unit.file` verbatim, so the blob's bytes are
    // a function of the path passed in — extract under a FIXED synthetic path, or this
    // pin only holds in the checkout where it was captured (a worktree broke it once).
    let path = PathBuf::from("pinned/w1_gin_marshalxml/a.go");
    let cfg = Config::default();
    let label_interner = reprise::intern::LabelInterner::new();
    let file_units = reprise::unit::extract_file_units_keep_raw(
        &path,
        &src,
        reprise::lang::Lang::Go,
        &cfg,
        &label_interner,
    );
    assert!(!file_units.units.is_empty(), "fixture produced no units");
    let bytes =
        bincode::serialize(&file_units.to_wire(&label_interner)).expect("serialize FileUnits");
    let digest = xxh3_128(&bytes);
    assert_eq!(
        (bytes.len(), format!("{digest:032x}")),
        (11473usize, "f3c3b24e79fd85f08e0240739846052c".to_string()),
        "D19 FileUnits serialization for w1_gin_marshalxml/a.go drifted; see this test's \
         doc comment for what that means for EXTRACTION_VERSION"
    );
}

/// Cache serde roundtrip (Stage 2 item 3 of the plan): store with one scan's
/// `LabelInterner` population, load into a FRESH `LabelInterner` (simulating a brand
/// new process/scan reusing a warm D19 cache) — the trees must come back
/// STRUCTURALLY EQUAL and fingerprint-equal, even though `External`/`LitKept` symbols
/// necessarily get different raw ids in the fresh interner (content-equality, not
/// identity-equality — see `intern::LSym`'s `PartialEq`).
#[test]
fn cache_roundtrip_survives_a_fresh_label_interner() {
    let path = wild_root().join("w1_gin_marshalxml").join("a.go");
    let src = std::fs::read_to_string(&path).expect("read fixture");
    let cfg = Config::default();

    let write_interner = reprise::intern::LabelInterner::new();
    let original = reprise::unit::extract_file_units_keep_raw(
        &path,
        &src,
        reprise::lang::Lang::Go,
        &cfg,
        &write_interner,
    );
    assert!(!original.units.is_empty(), "fixture produced no units");
    let bytes =
        bincode::serialize(&original.to_wire(&write_interner)).expect("serialize FileUnits");

    // A fresh interner — as if this were a brand new process reusing a warm D19 cache
    // (the MCP-server-longevity property: no shared state with `write_interner`).
    let read_interner = reprise::intern::LabelInterner::new();
    let wire: reprise::unit::FileUnitsWire =
        bincode::deserialize(&bytes).expect("deserialize FileUnitsWire");
    let reloaded = wire.into_real(&read_interner);

    assert_eq!(
        original.units.len(),
        reloaded.units.len(),
        "unit count changed across the cache roundtrip"
    );
    for (o, r) in original.units.iter().zip(reloaded.units.iter()) {
        assert_eq!(
            o.fingerprint, r.fingerprint,
            "fingerprint changed across the cache roundtrip for unit `{}`",
            o.name
        );
        // Interning-id-conversion WP: `o`/`r` come from genuinely INDEPENDENT
        // interners (that's the point of this test — a fresh process reusing a
        // warm cache), so `o.tree == r.tree` is no longer a valid comparison
        // (`LSym` is a bare per-scan id, not content-comparable across scans — see
        // `intern::LSym`'s doc comment). Compare the RESOLVED content instead (each
        // side through its own interner): this is the actual property the D19
        // hit-≡-cold contract needs — the cache roundtrip must not lose or change
        // any observable information, whatever the internal id numbering is.
        assert_eq!(
            reprise::ir::to_sexpr(o.tree.expect_resident(), &write_interner),
            reprise::ir::to_sexpr(r.tree.expect_resident(), &read_interner),
            "tree not content-equal across the cache roundtrip for unit `{}`",
            o.name
        );
    }
    assert_eq!(
        original.raw_trees.len(),
        reloaded.raw_trees.len(),
        "raw_trees count changed across the cache roundtrip"
    );
    for (o, r) in original.raw_trees.iter().zip(reloaded.raw_trees.iter()) {
        assert_eq!(
            reprise::ir::to_sexpr(o, &write_interner),
            reprise::ir::to_sexpr(r, &read_interner),
            "raw_trees not content-equal across the cache roundtrip"
        );
    }
}
