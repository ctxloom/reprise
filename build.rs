//! Bakes the extraction source hash (D91, `build/source_hash.rs`) into the binary as
//! `REPRISE_EXTRACTION_HASH`, 32 lowercase hex digits.

#[path = "build/source_hash.rs"]
mod source_hash;

fn main() {
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let (hash, inputs) = source_hash::extraction_hash(&manifest_dir)
        .unwrap_or_else(|e| panic!("cannot hash the extraction sources: {e}"));
    // A directory is watched recursively, so an added or deleted src file reruns this too.
    for input in &inputs {
        println!("cargo:rerun-if-changed={}", input.display());
    }
    println!("cargo:rerun-if-changed=build/source_hash.rs");
    println!("cargo:rustc-env=REPRISE_EXTRACTION_HASH={hash:032x}");
}
