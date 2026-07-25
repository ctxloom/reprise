use reprise::metrics::facts::ImportDetail;
use reprise::metrics::lang::rust;
fn main() {
    let src = "use crate::{bound, dummy, this};\nuse crate::internals::ast::Container;\n";
    let f = rust::extract(std::path::Path::new("x.rs"), src);
    for i in &f.imports {
        if let ImportDetail::Rust {
            path,
            is_glob,
            is_reexport,
        } = &i.detail
        {
            println!("path={path:?} glob={is_glob} reexport={is_reexport}");
        }
    }
}
