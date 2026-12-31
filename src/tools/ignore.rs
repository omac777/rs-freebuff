//! Gitignore-style project ignore handling and the project file listing, ported
//! from `common/src/project-file-tree.ts`, `common/src/util/project-ignore.ts`,
//! and `sdk/src/tools/list-project-files.ts` (walk fallback).

use std::collections::VecDeque;
use std::fs;
use std::path::Path;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::tools::paths::{
    absolute_path, is_path_inside, normalize_path, relative_path, to_posix,
};

pub const PROJECT_IGNORE_FILES: [&str; 3] = [".gitignore", ".codebuffignore", ".manicodeignore"];

pub const DEFAULT_IGNORED_PATHS: [&str; 19] = [
    ".git",
    ".env",
    ".env.*",
    "*.min.*",
    "node_modules",
    "venv",
    "virtualenv",
    ".venv",
    ".virtualenv",
    "__pycache__",
    "*.egg-info/",
    "*.pyc",
    ".DS_Store",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".next",
    "package-lock.json",
    "bun.lockb",
];

pub const DEFAULT_MAX_FILES: usize = 10_000;
const SHALLOW_SCAN_MAX_DEPTH: usize = 3;
const SHALLOW_SCAN_MAX_FILES: usize = 2_000;
const SHALLOW_SCAN_MAX_DIRS: usize = 500;

#[derive(Debug, Clone)]
pub struct DirIgnore {
    pub base: String,
    pub ig: Gitignore,
}

pub(crate) fn build_ignore(root: &Path, lines: &[String]) -> Gitignore {
    let mut builder = GitignoreBuilder::new(root);
    for line in lines {
        let _ = builder.add_line(None, line);
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

pub fn create_default_ignore(allow_env_template: bool) -> Gitignore {
    let lines: Vec<String> = DEFAULT_IGNORED_PATHS
        .iter()
        .filter(|pattern| {
            !(allow_env_template && (**pattern == ".env" || **pattern == ".env.*"))
        })
        .map(|pattern| (*pattern).to_string())
        .collect();
    build_ignore(Path::new("."), &lines)
}

/// The default ignore rules plus extra gitignore-style patterns.
pub(crate) fn create_default_ignore_with_extra(
    allow_env_template: bool,
    extra: &[String],
) -> Gitignore {
    let mut lines: Vec<String> = DEFAULT_IGNORED_PATHS
        .iter()
        .filter(|pattern| {
            !(allow_env_template && (**pattern == ".env" || **pattern == ".env.*"))
        })
        .map(|pattern| (*pattern).to_string())
        .collect();
    lines.extend(extra.iter().cloned());
    build_ignore(Path::new("."), &lines)
}

fn add_ignore_file_contents(lines: &mut Vec<String>, contents: &str) {
    for line in contents.split('\n') {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        lines.push(line.to_string());
    }
}

pub(crate) fn parse_ignore_dir(
    full_dir_path: &Path,
    explicit_read: bool,
    throw_on_read_error: bool,
) -> Result<Gitignore, std::io::Error> {
    let mut lines = Vec::new();
    for file_name in PROJECT_IGNORE_FILES {
        if explicit_read && file_name == ".gitignore" {
            continue;
        }
        let path = full_dir_path.join(file_name);
        if !path.is_file() {
            continue;
        }
        match fs::read_to_string(&path) {
            Ok(contents) => add_ignore_file_contents(&mut lines, &contents),
            Err(error) => {
                if throw_on_read_error {
                    return Err(error);
                }
            }
        }
    }
    Ok(build_ignore(full_dir_path, &lines))
}

/// Whether the chain's last matching rule ignores exactly `candidate`.
pub fn test_chain(chain: &[DirIgnore], candidate: &str) -> bool {
    let mut ignored = false;
    for entry in chain {
        if !entry.base.is_empty() && !candidate.starts_with(&format!("{}/", entry.base)) {
            continue;
        }
        let scoped = if entry.base.is_empty() {
            candidate
        } else {
            &candidate[entry.base.len() + 1..]
        };
        if scoped.is_empty() {
            continue;
        }
        let is_dir = scoped.ends_with('/');
        let relative = scoped.trim_end_matches('/');
        let matched = entry.ig.matched(relative, is_dir);
        if matched.is_ignore() {
            ignored = true;
        } else if matched.is_whitelist() {
            ignored = false;
        }
    }
    ignored
}

pub fn is_ignored_by_ignore_chain(chain: &[DirIgnore], file_path: &str) -> bool {
    let segments: Vec<&str> = file_path.split('/').collect();
    if segments.len() > 1 {
        for index in 0..segments.len() - 1 {
            let candidate = format!("{}/", segments[..=index].join("/"));
            if test_chain(chain, &candidate) {
                return true;
            }
        }
    }
    test_chain(chain, file_path)
}

/// Whether an explicit single-file read is ignored. Explicit reads skip Git and
/// discovery exclusions, but keep agent-owned ignore rules. Env templates use
/// the full policy.
pub fn is_file_ignored(
    project_root: &Path,
    file_path: &str,
    allow_env_template: bool,
    explicit_read: bool,
) -> bool {
    let resolved_root = normalize_path(&absolute_path(project_root));
    let full = normalize_path(&resolved_root.join(file_path));
    if !is_path_inside(&resolved_root, &full) {
        return false;
    }
    let default_ignore = if explicit_read && !allow_env_template {
        Gitignore::empty()
    } else {
        create_default_ignore(allow_env_template)
    };
    let relative_file = to_posix(&relative_path(&resolved_root, &full));

    let mut dir_ignores: Vec<DirIgnore> = Vec::new();
    let mut current = full.parent().map(Path::to_path_buf);
    while let Some(directory) = current {
        let relative_dir = to_posix(&relative_path(&resolved_root, &directory));
        let git_ignored = explicit_read && !allow_env_template;
        let parsed = parse_ignore_dir(&directory, git_ignored, allow_env_template);
        let ig = match parsed {
            Ok(ig) => ig,
            Err(_) => {
                if allow_env_template {
                    return true;
                }
                Gitignore::empty()
            }
        };
        dir_ignores.push(DirIgnore {
            base: relative_dir.clone(),
            ig,
        });
        if relative_dir.is_empty() || directory == resolved_root {
            break;
        }
        let parent = directory.parent().map(Path::to_path_buf);
        if parent.as_deref() == Some(directory.as_path()) {
            break;
        }
        current = parent;
    }
    dir_ignores.reverse();

    let mut chain = vec![DirIgnore {
        base: String::new(),
        ig: default_ignore,
    }];
    chain.extend(dir_ignores);
    is_ignored_by_ignore_chain(&chain, &relative_file)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFileListing {
    pub files: Vec<String>,
    pub scan_limit: Option<String>,
}

pub(crate) fn is_valid_project_root(dir: &Path) -> bool {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .map(|path| normalize_path(&absolute_path(&path)));
    match home {
        Some(home) => {
            let dir = normalize_path(&absolute_path(dir));
            let relative = to_posix(&relative_path(&dir, &home));
            !(relative.is_empty() || !relative.starts_with("../"))
        }
        None => true,
    }
}

fn walk_project_files(project_root: &Path, max_files: usize, max_depth: usize, max_dirs: usize, shallow: bool) -> (Vec<String>, usize) {
    let root = normalize_path(&absolute_path(project_root));
    let mut default_lines: Vec<String> = DEFAULT_IGNORED_PATHS
        .iter()
        .map(|pattern| (*pattern).to_string())
        .collect();
    if shallow {
        default_lines.push(".*".to_string());
    }
    let default_ignore = build_ignore(&root, &default_lines);

    struct DirTask {
        full_path: std::path::PathBuf,
        chain: Vec<DirIgnore>,
        depth: usize,
    }

    let mut queue: VecDeque<DirTask> = VecDeque::new();
    queue.push_back(DirTask {
        full_path: root.clone(),
        chain: vec![DirIgnore {
            base: String::new(),
            ig: default_ignore,
        }],
        depth: 0,
    });
    let mut files = Vec::new();
    let mut dirs_scanned = 0usize;

    while let Some(task) = queue.pop_front() {
        if files.len() >= max_files || dirs_scanned >= max_dirs {
            break;
        }
        dirs_scanned += 1;
        let base = to_posix(&relative_path(&root, &task.full_path));
        let own = parse_ignore_dir(&task.full_path, false, false).unwrap_or_else(|_| Gitignore::empty());
        let mut chain = task.chain;
        chain.push(DirIgnore { base, ig: own });

        let mut entries: Vec<std::fs::DirEntry> = match fs::read_dir(&task.full_path) {
            Ok(read_dir) => read_dir.filter_map(Result::ok).collect(),
            Err(_) => continue,
        };
        entries.sort_by_key(|entry| entry.file_name());

        for entry in entries {
            if files.len() >= max_files {
                break;
            }
            let child_full = entry.path();
            let relative = to_posix(&relative_path(&root, &child_full));
            if is_ignored_by_ignore_chain(&chain, &relative) {
                continue;
            }
            let Ok(metadata) = fs::metadata(&child_full) else {
                continue;
            };
            if metadata.is_dir() {
                if task.depth + 1 < max_depth {
                    queue.push_back(DirTask {
                        full_path: child_full,
                        chain: chain.clone(),
                        depth: task.depth + 1,
                    });
                }
            } else {
                files.push(relative);
            }
        }
    }
    (files, dirs_scanned)
}

/// List project files with the default ignore rules. The walk stops at
/// `DEFAULT_MAX_FILES` and reports what limit it hit, like
/// `listProjectFiles`' walk fallback.
pub fn list_project_files<F>(project_root: &Path, select: F) -> ProjectFileListing
where
    F: Fn(&[String]) -> Vec<String>,
{
    let shallow = !is_valid_project_root(project_root);
    let max_files = if shallow {
        DEFAULT_MAX_FILES.min(SHALLOW_SCAN_MAX_FILES)
    } else {
        DEFAULT_MAX_FILES
    };
    let max_depth = if shallow {
        SHALLOW_SCAN_MAX_DEPTH
    } else {
        usize::MAX
    };
    let max_dirs = if shallow {
        SHALLOW_SCAN_MAX_DIRS
    } else {
        usize::MAX
    };
    let (files, _dirs) = walk_project_files(project_root, max_files, max_depth, max_dirs, shallow);
    let scan_limit = if files.len() >= max_files {
        Some(format!("{max_files}-file limit"))
    } else {
        None
    };
    ProjectFileListing {
        files: select(&files),
        scan_limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ignore_matches_directory_and_env_rules() {
        let chain = vec![DirIgnore {
            base: String::new(),
            ig: create_default_ignore(false),
        }];
        assert!(is_ignored_by_ignore_chain(&chain, "node_modules/pkg/index.js"));
        assert!(is_ignored_by_ignore_chain(&chain, "src/.env"));
        assert!(is_ignored_by_ignore_chain(&chain, ".git/config"));
        assert!(!is_ignored_by_ignore_chain(&chain, "src/main.rs"));
    }

    #[test]
    fn env_templates_can_opt_out_of_default_env_rules() {
        let chain = vec![DirIgnore {
            base: String::new(),
            ig: create_default_ignore(true),
        }];
        assert!(!is_ignored_by_ignore_chain(&chain, "src/.env.example"));
        assert!(is_ignored_by_ignore_chain(&chain, "src/.env"));
    }

    #[test]
    fn gitignore_files_override_defaults_and_allow_negation() {
        let dir = std::env::temp_dir().join(format!("freebuff-ignore-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("build")).unwrap();
        fs::write(dir.join(".gitignore"), "build/\n*.log\n!keep.log\n").unwrap();
        fs::write(dir.join("keep.log"), "keep").unwrap();
        fs::write(dir.join("drop.log"), "drop").unwrap();
        fs::write(dir.join("src.txt"), "src").unwrap();
        let chain = vec![
            DirIgnore {
                base: String::new(),
                ig: create_default_ignore(false),
            },
            DirIgnore {
                base: String::new(),
                ig: parse_ignore_dir(&dir, false, false).unwrap(),
            },
        ];
        assert!(is_ignored_by_ignore_chain(&chain, "build/out.js"));
        assert!(is_ignored_by_ignore_chain(&chain, "drop.log"));
        assert!(!is_ignored_by_ignore_chain(&chain, "keep.log"));
        assert!(!is_ignored_by_ignore_chain(&chain, "src.txt"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_listing_skips_ignored_paths() {
        let dir = std::env::temp_dir().join(format!("freebuff-walk-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("node_modules")).unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(dir.join("node_modules/x.js"), "x").unwrap();
        fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(dir.join("ignored.txt"), "no").unwrap();
        let listing = list_project_files(&dir, |files| files.to_vec());
        assert_eq!(listing.files, vec![".gitignore".to_string(), "src/main.rs".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }
}
