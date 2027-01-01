//! Lexical path containment.
//! Ported from `common/src/util/path.ts`.

use std::path::Path;

pub fn is_path_inside(root: &str, candidate: &str) -> bool {
    let Ok(relative) = Path::new(candidate).strip_prefix(Path::new(root)) else {
        return false;
    };
    let mut components = relative.components();
    match components.next() {
        None => true,
        Some(first) => !matches!(
            first,
            std::path::Component::ParentDir
        ),
    }
}
