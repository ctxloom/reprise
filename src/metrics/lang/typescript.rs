//! Wave-2 stub for typescript: parses, yields nothing, and is COUNTED as unsupported by
//! the caller. Never report an empty result here as a measured zero.

use crate::metrics::facts::FileFacts;
use std::path::Path;

pub fn extract(path: &Path, _src: &str) -> FileFacts {
    FileFacts {
        file: path.to_path_buf(),
        ..FileFacts::default()
    }
}
