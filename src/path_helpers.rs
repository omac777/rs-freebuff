//! Display and relative path helpers.
//!
//! Port of `cli/src/utils/path-helpers.ts`.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::project_files::try_get_project_root;

/// Replace a leading home directory with `~` for display.
pub fn format_cwd(cwd: Option<&str>, env: Option<&BTreeMap<String, String>>) -> String {
    let Some(cwd) = cwd.filter(|value| !value.is_empty()) else {
        return String::new();
    };
    let home = env
        .and_then(|env| {
            env.get("HOME")
                .filter(|value| !value.is_empty())
                .or_else(|| env.get("USERPROFILE").filter(|value| !value.is_empty()))
        })
        .cloned()
        .or_else(|| std::env::var("HOME").ok().filter(|value| !value.is_empty()))
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|value| !value.is_empty()));
    if let Some(home) = home
        && !home.is_empty()
        && let Some(rest) = cwd.strip_prefix(&home)
    {
        return format!("~{rest}");
    }
    cwd.to_string()
}

fn lexical_relative(from: &Path, to: &Path) -> PathBuf {
    let from_components: Vec<Component<'_>> = from.components().collect();
    let to_components: Vec<Component<'_>> = to.components().collect();
    let mut common = 0usize;
    while common < from_components.len()
        && common < to_components.len()
        && from_components[common] == to_components[common]
    {
        common += 1;
    }
    let mut result = PathBuf::new();
    for _ in common..from_components.len() {
        result.push("..");
    }
    for component in &to_components[common..] {
        result.push(component.as_os_str());
    }
    if result.as_os_str().is_empty() {
        PathBuf::from("")
    } else {
        result
    }
}

/// Relative path from the project root, or the path as-is when relative or
/// when no project root is set.
pub fn get_relative_path(file_path: &str) -> String {
    if !file_path.starts_with('/') {
        return file_path.to_string();
    }
    let Some(project_root) = try_get_project_root() else {
        return file_path.to_string();
    };
    let file = Path::new(file_path);
    if let Ok(relative) = file.strip_prefix(&project_root) {
        return relative.to_string_lossy().to_string();
    }
    lexical_relative(&project_root, file)
        .to_string_lossy()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_files::{set_project_root, try_get_project_root};

    #[test]
    fn formats_cwd_and_relative_paths() {
        let env = BTreeMap::from([("HOME".to_string(), "/home/me".to_string())]);
        assert_eq!(format_cwd(Some("/home/me/a"), Some(&env)), "~/a");
        assert_eq!(format_cwd(Some("/tmp/a"), Some(&env)), "/tmp/a");
        assert_eq!(format_cwd(None, Some(&env)), "");
        assert_eq!(get_relative_path("src/a.ts"), "src/a.ts");
        let previous = try_get_project_root();
        set_project_root(Path::new("/project"));
        assert_eq!(get_relative_path("/project/src/a.ts"), "src/a.ts");
        set_project_root(&previous.unwrap_or_else(std::env::temp_dir));
    }
}
