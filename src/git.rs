//! Git root lookup.
//! Ported from `cli/src/utils/git.ts`.

use std::path::{Path, PathBuf};

pub fn find_git_root(cwd: &str) -> Option<String> {
    let mut current = PathBuf::from(cwd);
    loop {
        if current.join(".git").exists() {
            return Some(current.to_string_lossy().into_owned());
        }
        let parent = current.parent()?;
        if parent == current.as_path() {
            return None;
        }
        current = parent.to_path_buf();
    }
}

pub fn find_git_root_in(cwd: &Path) -> Option<String> {
    find_git_root(&cwd.to_string_lossy())
}
