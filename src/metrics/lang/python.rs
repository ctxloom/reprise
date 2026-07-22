//! Wave-1 metrics extraction for python. Tier-1 facts (WP3) and the cohesion
//! containers WP1 consumes are filled here against the raw CST — never against
//! normalized trees, whose `abstract_idents`/`abstract_literals` passes
//! (`src/normalize.rs:253-254`) replace the identifiers metrics needs.

use crate::metrics::facts::FileFacts;
use std::path::Path;

pub fn extract(path: &Path, _src: &str) -> FileFacts {
    FileFacts {
        file: path.to_path_buf(),
        ..FileFacts::default()
    }
}
