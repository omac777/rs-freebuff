//! Path helpers shared by the local tools, ported from
//! `sdk/src/tools/path-utils.ts` and `common/src/util/path.ts`.

use std::path::{Component, Path, PathBuf};

/// Lexically normalize a path, resolving `.` and `..` without touching disk.
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let popped = out.pop();
                if !popped && !out.has_root() {
                    out.push("..");
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// Resolve a path against the current working directory.
pub fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        normalize_path(path)
    } else {
        let cwd = std::env::current_dir().unwrap_or_default();
        normalize_path(&cwd.join(path))
    }
}

/// Relative path from `root` to `target`, both absolute.
pub fn relative_path(root: &Path, target: &Path) -> PathBuf {
    let root_components: Vec<Component> = root.components().collect();
    let target_components: Vec<Component> = target.components().collect();
    let common = root_components
        .iter()
        .zip(target_components.iter())
        .take_while(|(left, right)| left == right)
        .count();
    let mut relative = PathBuf::new();
    for _ in common..root_components.len() {
        relative.push("..");
    }
    for component in &target_components[common..] {
        relative.push(component.as_os_str());
    }
    relative
}

/// Whether `candidate` is `root` or lives under it.
pub fn is_path_inside(root: &Path, candidate: &Path) -> bool {
    let relative = relative_path(root, candidate);
    let text = relative.to_string_lossy().replace('\\', "/");
    text.is_empty() || (text != ".." && !text.starts_with("../") && !relative.is_absolute())
}

pub fn to_posix(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Parent directory of a POSIX relative path (`""` for top-level entries).
pub fn parent_dir_posix(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[..index],
        None => "",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFilePath {
    pub full_path: PathBuf,
    pub relative_path: String,
    pub is_within_project: bool,
}

/// Resolve a tool-supplied file path against the project root. Absolute paths
/// are honored as-is; relative paths resolve against the project root.
pub fn resolve_file_path(project_root: &Path, file_path: &str) -> ResolvedFilePath {
    let resolved_root = normalize_path(&absolute_path(project_root));
    let raw = Path::new(file_path);
    let full_path = if raw.is_absolute() {
        normalize_path(raw)
    } else {
        normalize_path(&resolved_root.join(raw))
    };
    let relative = to_posix(&relative_path(&resolved_root, &full_path));
    let escapes = relative.is_empty()
        || relative == ".."
        || relative.starts_with("../")
        || Path::new(&relative).is_absolute();
    let is_within_project = !escapes;
    let display_path = if is_within_project {
        relative
    } else {
        full_path.to_string_lossy().into_owned()
    };
    ResolvedFilePath {
        full_path,
        relative_path: display_path,
        is_within_project,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_inside_and_outside_paths() {
        let root = Path::new("/tmp/project");
        let inside = resolve_file_path(root, "src/a.rs");
        assert_eq!(inside.relative_path, "src/a.rs");
        assert!(inside.is_within_project);
        assert_eq!(inside.full_path, PathBuf::from("/tmp/project/src/a.rs"));

        let outside = resolve_file_path(root, "../other/b.rs");
        assert!(!outside.is_within_project);
        assert_eq!(outside.relative_path, "/tmp/other/b.rs");

        let absolute = resolve_file_path(root, "/etc/hosts");
        assert!(!absolute.is_within_project);
        assert_eq!(absolute.relative_path, "/etc/hosts");
    }

    #[test]
    fn path_inside_checks_parent_segments() {
        assert!(is_path_inside(
            Path::new("/tmp/project"),
            Path::new("/tmp/project/src/a.rs")
        ));
        assert!(!is_path_inside(
            Path::new("/tmp/project"),
            Path::new("/tmp/project2/a.rs")
        ));
        assert!(is_path_inside(
            Path::new("/tmp/project"),
            Path::new("/tmp/project")
        ));
    }
}
