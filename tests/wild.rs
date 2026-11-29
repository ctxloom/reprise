//! Wild recall/precision net (DECISIONS.md D6): fixtures under `benches/wild/`
//! are verbatim sources of hand-labeled findings from the Phase-4 stratified
//! sample (provenance in benches/wild/README.md). Tier-labeled fixtures must
//! keep converging; `"none"` fixtures are documented NON-findings (patterns
//! reprise deliberately suppresses, e.g. thin delegation wrappers, D37) and
//! must stay silent. Unlike the mutation benchmark this cannot be gamed by
//! rules that merely invert our own generators.

use reprise::config::Config;
use std::path::PathBuf;

/// (fixture dir, expected tier, minimum members); tier `"none"` = must NOT converge. The tier
/// AND the member floor are pinned, so a tier downgrade or a lost member fails too. w1 lands at
/// `exact-normalized` (the compact canonical tree turns gin's near-clone into an exact match).
/// w7 is an exact-region run at exactly 25 IR tokens, below `min_seq_tokens`: a reported
/// precision/recall fork, deliberately not applied (Decision 4). w8 is a by-design non-finding
/// (D37): usize/u64 are single-statement wrappers around the already-extracted `str` helper.
const WILD: &[(&str, &str, usize)] = &[
    ("w1_gin_marshalxml", "exact-normalized", 2),
    ("w2_ripgrep_bytecount", "exact-normalized", 2),
    ("w3_ripgrep_sort", "exact-normalized", 2),
    ("w4_serde_end", "exact-normalized", 2),
    ("w5_serde_tagorcontent", "near-normalized", 2),
    // flask's `max_content_length`/`max_form_memory_size` near-clone offers exactly 4 shared
    // aligned subtrees: the `histogram_min_votes` floor of 4 admits it, and AU then accepts it
    // at divergence ~0.06.
    ("w6_flask_maxprops", "near-normalized", 2),
    ("w7_click_chunkpump", "none", 0),
    ("w8_ripgrep_convert", "none", 0),
    ("w9_ripgrep_cpufeatures", "internal-repeat", 1),
];

/// C's wild fixtures (WP-K1b): a fresh `reprise scan` of the Linux kernel v7.1 clone's
/// `fs/ext4/` (174 groups; see benches/wild/README.md), picking one clear exact-tier and one
/// clear near-tier medium-size pair.
const WILD_C: &[(&str, &str, usize)] = &[
    ("wc1_ext4_extspaceroot", "exact-normalized", 2),
    ("wc2_ext4_mbbits", "near-normalized", 2),
];

fn wild_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches/wild")
}

#[test]
fn every_wild_pair_converges_at_its_labeled_tier() {
    let mut cfg = Config::default();
    cfg.cache.mode = reprise::config::CacheMode::Off; // don't litter fixture dirs with .reprise/
    for (dir, tier, members) in WILD.iter().chain(WILD_C) {
        let root = wild_root().join(dir);
        assert!(root.is_dir(), "missing wild fixture {dir}");
        let report = reprise::scan(&root, &cfg)
            .unwrap_or_else(|e| panic!("scan of wild fixture {dir} failed: {e}"));
        if *tier == "none" {
            assert!(
                report.groups.is_empty(),
                "wild non-finding {dir} started converging (groups: {:#?})",
                report.groups
            );
            continue;
        }
        let hit = report
            .groups
            .iter()
            .find(|g| g.tier.to_string() == *tier && g.members.len() >= *members);
        assert!(
            hit.is_some(),
            "wild fixture {dir} must converge at {tier} with >= {members} members (groups: {:#?})",
            report.groups
        );
    }
}

/// The fixture table and the on-disk corpus must not drift apart silently.
#[test]
fn wild_corpus_has_no_untested_fixtures() {
    let tested: Vec<&str> = WILD.iter().chain(WILD_C).map(|(d, ..)| *d).collect();
    for entry in std::fs::read_dir(wild_root()).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            // `licenses/` holds vendored upstream license texts for the copied
            // fixture sources (THIRD-PARTY-NOTICES.md), not a fixture pair.
            if name == "licenses" {
                continue;
            }
            assert!(
                tested.contains(&name.as_str()),
                "benches/wild/{name} exists but has no row in tests/wild.rs"
            );
        }
    }
}
