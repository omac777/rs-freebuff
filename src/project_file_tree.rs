//! Project file tree and token-budget tree truncation, ported from
//! `common/src/project-file-tree.ts`, `common/src/util/file.ts` (tree printing),
//! and `packages/agent-runtime/src/system-prompt/truncate-file-tree.ts`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use ignore::gitignore::Gitignore;
use sha2::{Digest, Sha256};

use crate::token_counter::{count_tokens, count_tokens_json};
use crate::tools::ignore::{
    DEFAULT_MAX_FILES, DirIgnore, create_default_ignore_with_extra, is_ignored_by_ignore_chain,
    is_valid_project_root, parse_ignore_dir,
};
use crate::tools::paths::{absolute_path, normalize_path, relative_path, to_posix};

const SHALLOW_SCAN_MAX_DEPTH: usize = 3;
const SHALLOW_SCAN_MAX_FILES: usize = 2_000;
const SHALLOW_SCAN_MAX_DIRS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileNodeKind {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileTreeNode {
    pub name: String,
    pub kind: FileNodeKind,
    pub file_path: String,
    pub last_read_time: Option<f64>,
    pub children: Vec<FileTreeNode>,
}

impl FileTreeNode {
    pub fn is_directory(&self) -> bool {
        self.kind == FileNodeKind::Directory
    }
}

/// The project file tree and symbol token scores that `read_subtree` and the
/// system prompt read from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileTreeContext {
    pub file_tree: Vec<FileTreeNode>,
    pub file_token_scores: BTreeMap<String, BTreeMap<String, f64>>,
    pub token_callers: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

/// Whether `get_project_file_tree` will shallow-scan this root.
pub fn is_shallow_scan_root(project_root: &Path) -> bool {
    !is_valid_project_root(project_root)
}

struct ArenaNode {
    name: String,
    kind: FileNodeKind,
    file_path: String,
    last_read_time: Option<f64>,
    children: Vec<usize>,
}

struct Task {
    node: usize,
    full_path: PathBuf,
    chain: Vec<DirIgnore>,
    depth: usize,
}

fn build_node(index: usize, arena: &[ArenaNode]) -> FileTreeNode {
    let node = &arena[index];
    FileTreeNode {
        name: node.name.clone(),
        kind: node.kind,
        file_path: node.file_path.clone(),
        last_read_time: node.last_read_time,
        children: node
            .children
            .iter()
            .map(|child| build_node(*child, arena))
            .collect(),
    }
}

/// Walk the project into a file tree using the default ignore rules, the
/// project's ignore files, and any extra patterns.
pub fn get_project_file_tree(
    project_root: &Path,
    max_files: Option<usize>,
    extra_ignore: &[String],
) -> Vec<FileTreeNode> {
    let root = normalize_path(&absolute_path(project_root));
    let shallow = is_shallow_scan_root(&root);
    let mut max_files = max_files.unwrap_or(DEFAULT_MAX_FILES);
    let mut max_depth = usize::MAX;
    let mut max_dirs = usize::MAX;
    let mut extra: Vec<String> = extra_ignore.to_vec();
    if shallow {
        extra.push(".*".to_string());
        max_depth = SHALLOW_SCAN_MAX_DEPTH;
        max_files = max_files.min(SHALLOW_SCAN_MAX_FILES);
        max_dirs = SHALLOW_SCAN_MAX_DIRS;
    }

    let default_ignore = create_default_ignore_with_extra(false, &extra);

    let root_name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.to_string_lossy().into_owned());
    let mut arena: Vec<ArenaNode> = vec![ArenaNode {
        name: root_name,
        kind: FileNodeKind::Directory,
        file_path: String::new(),
        last_read_time: None,
        children: Vec::new(),
    }];

    let mut queue: VecDeque<Task> = VecDeque::new();
    queue.push_back(Task {
        node: 0,
        full_path: root.clone(),
        chain: vec![DirIgnore {
            base: String::new(),
            ig: default_ignore,
        }],
        depth: 0,
    });
    let mut total_files = 0usize;
    let mut dirs_scanned = 0usize;

    while let Some(task) = queue.pop_front() {
        if total_files >= max_files || dirs_scanned >= max_dirs {
            break;
        }
        dirs_scanned += 1;
        let base = to_posix(&relative_path(&root, &task.full_path));
        let own: Gitignore =
            parse_ignore_dir(&task.full_path, false, false).unwrap_or_else(|_| Gitignore::empty());
        let mut dir_ignores = task.chain.clone();
        dir_ignores.push(DirIgnore { base, ig: own });

        let entries: Vec<fs::DirEntry> = match fs::read_dir(&task.full_path) {
            Ok(read_dir) => read_dir.filter_map(Result::ok).collect(),
            Err(_) => continue,
        };
        for entry in entries {
            if total_files >= max_files {
                break;
            }
            let child_full = entry.path();
            let relative = to_posix(&relative_path(&root, &child_full));
            if is_ignored_by_ignore_chain(&dir_ignores, &relative) {
                continue;
            }
            let Ok(metadata) = fs::metadata(&child_full) else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if metadata.is_dir() {
                let child_index = arena.len();
                arena.push(ArenaNode {
                    name,
                    kind: FileNodeKind::Directory,
                    file_path: relative,
                    last_read_time: None,
                    children: Vec::new(),
                });
                arena[task.node].children.push(child_index);
                if task.depth + 1 < max_depth {
                    queue.push_back(Task {
                        node: child_index,
                        full_path: child_full,
                        chain: dir_ignores.clone(),
                        depth: task.depth + 1,
                    });
                }
            } else {
                let last_read_time = metadata
                    .accessed()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as f64);
                let child_index = arena.len();
                arena.push(ArenaNode {
                    name,
                    kind: FileNodeKind::File,
                    file_path: relative,
                    last_read_time,
                    children: Vec::new(),
                });
                arena[task.node].children.push(child_index);
                total_files += 1;
            }
        }
    }

    arena[0]
        .children
        .iter()
        .map(|child| build_node(*child, &arena))
        .collect()
}

/// All file paths in a tree, joined from the root (`src/main.rs`).
pub fn get_all_file_paths(nodes: &[FileTreeNode], base_path: &str) -> Vec<String> {
    let mut out = Vec::new();
    for node in nodes {
        let full = if base_path.is_empty() {
            node.name.clone()
        } else {
            format!("{base_path}/{}", node.name)
        };
        if node.kind == FileNodeKind::File {
            out.push(full);
        } else {
            out.extend(get_all_file_paths(&node.children, &full));
        }
    }
    out
}

/// All file nodes in a tree (directories are dropped).
pub fn flatten_tree(nodes: &[FileTreeNode]) -> Vec<FileTreeNode> {
    let mut out = Vec::new();
    for node in nodes {
        if node.kind == FileNodeKind::File {
            out.push(node.clone());
        } else {
            out.extend(flatten_tree(&node.children));
        }
    }
    out
}

/// File paths ordered by last read time, most recent first.
pub fn get_last_read_file_paths(flattened_nodes: &[FileTreeNode], count: usize) -> Vec<String> {
    let mut files: Vec<&FileTreeNode> = flattened_nodes
        .iter()
        .filter(|node| node.last_read_time.is_some())
        .collect();
    files.sort_by(|left, right| {
        left.last_read_time
            .partial_cmp(&right.last_read_time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    files.reverse();
    files
        .into_iter()
        .take(count)
        .map(|node| node.file_path.clone())
        .collect()
}

pub fn print_file_tree(nodes: &[FileTreeNode], depth: usize) -> String {
    let mut result = String::new();
    let indentation = " ".repeat(depth);
    for node in nodes {
        result.push_str(&indentation);
        result.push_str(&node.name);
        if node.kind == FileNodeKind::Directory {
            result.push('/');
        }
        result.push('\n');
        if node.kind == FileNodeKind::Directory {
            result.push_str(&print_file_tree(&node.children, depth + 1));
        }
    }
    result
}

pub fn print_file_tree_with_tokens(
    nodes: &[FileTreeNode],
    file_token_scores: &BTreeMap<String, BTreeMap<String, f64>>,
) -> String {
    let mut path: Vec<&str> = Vec::new();
    let mut out = String::new();
    print_tree_tokens(nodes, file_token_scores, &mut path, &mut out);
    out
}

fn print_tree_tokens<'a>(
    nodes: &'a [FileTreeNode],
    file_token_scores: &BTreeMap<String, BTreeMap<String, f64>>,
    path: &mut Vec<&'a str>,
    out: &mut String,
) {
    let depth = path.len();
    let indentation = " ".repeat(depth);
    let indentation_with_file = " ".repeat(depth + 1);
    for node in nodes {
        if node.kind == FileNodeKind::Directory && node.children.is_empty() {
            continue;
        }
        out.push_str(&indentation);
        out.push_str(&node.name);
        if node.kind == FileNodeKind::Directory {
            out.push('/');
        }
        path.push(&node.name);
        let file_path = path.join("/");
        if node.kind == FileNodeKind::File
            && let Some(scores) = file_token_scores.get(&file_path)
            && !scores.is_empty()
        {
            let tokens: Vec<&str> = scores.keys().map(String::as_str).collect();
            out.push('\n');
            out.push_str(&indentation_with_file);
            out.push_str(&tokens.join(" "));
        }
        out.push('\n');
        if node.kind == FileNodeKind::Directory {
            print_tree_tokens(&node.children, file_token_scores, path, out);
        }
        path.pop();
    }
}

// -------------------------------------------------------------- truncation

const UNIMPORTANT_EXTENSIONS: [&str; 60] = [
    ".min.js",
    ".min.css",
    ".map",
    ".d.ts",
    ".pyc",
    ".pyo",
    "__pycache__",
    ".pyd",
    ".so",
    ".egg-info",
    ".whl",
    ".class",
    ".jar",
    ".war",
    ".gem",
    ".rbc",
    "/dist/",
    "/build/",
    "/out/",
    "/target/",
    "/node_modules/",
    "/.venv/",
    "/vendor/",
    ".log",
    ".tmp",
    ".temp",
    ".swp",
    ".bak",
    ".cache",
    ".docx",
    ".pdf",
    ".chm",
    ".zip",
    ".tar",
    ".gz",
    ".rar",
    ".7z",
    ".iso",
    ".dmg",
    ".pkg",
    ".deb",
    ".rpm",
    ".exe",
    ".dll",
    ".lib",
    ".so",
    ".jpg",
    ".jpeg",
    ".png",
    ".gif",
    ".ico",
    ".svg",
    ".mp3",
    ".mp4",
    ".mov",
    ".avi",
    ".bmp",
    ".tiff",
    ".tif",
    ".webp",
];

fn is_unimportant_dir(path: &str) -> bool {
    UNIMPORTANT_EXTENSIONS
        .iter()
        .any(|ext| ext.starts_with('/') && ext.ends_with('/') && path.contains(ext))
}

fn is_unimportant_file(path: &str) -> bool {
    UNIMPORTANT_EXTENSIONS
        .iter()
        .any(|ext| !ext.starts_with('/') && path.ends_with(ext))
}

fn should_keep_file(node: FileTreeNode) -> Option<FileTreeNode> {
    if node.kind == FileNodeKind::Directory {
        let dir_path = node.file_path.to_lowercase();
        if is_unimportant_dir(&dir_path) {
            return None;
        }
        let filtered_children: Vec<FileTreeNode> = node
            .children
            .into_iter()
            .filter_map(should_keep_file)
            .collect();
        if filtered_children.is_empty() {
            return None;
        }
        Some(FileTreeNode {
            children: filtered_children,
            ..node
        })
    } else {
        let file_path = node.file_path.to_lowercase();
        if is_unimportant_file(&file_path) {
            return None;
        }
        Some(node)
    }
}

pub fn remove_unimportant_files(file_tree: Vec<FileTreeNode>) -> Vec<FileTreeNode> {
    file_tree.into_iter().filter_map(should_keep_file).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct TruncatedFileTree {
    pub printed_tree: String,
    pub token_count: usize,
    pub truncation_level: &'static str,
}

fn count_tokens_string(text: &str) -> usize {
    count_tokens_json(&serde_json::Value::String(text.to_string()))
}

pub fn truncate_file_tree_based_on_token_budget(
    file_tree: &[FileTreeNode],
    file_token_scores: &BTreeMap<String, BTreeMap<String, f64>>,
    token_budget: usize,
) -> TruncatedFileTree {
    let filtered_tree = remove_unimportant_files(file_tree.to_vec());

    let tree_with_tokens = print_file_tree_with_tokens(&filtered_tree, file_token_scores);
    let tree_with_tokens_count = count_tokens_string(&tree_with_tokens);
    if tree_with_tokens_count <= token_budget {
        return TruncatedFileTree {
            printed_tree: tree_with_tokens,
            token_count: tree_with_tokens_count,
            truncation_level: "none",
        };
    }

    let printed_filtered_tree = print_file_tree(&filtered_tree, 0);
    let filtered_tree_no_tokens_count = count_tokens_string(&printed_filtered_tree);

    if filtered_tree_no_tokens_count <= token_budget {
        let filtered_tree_with_tokens =
            print_file_tree_with_tokens(&filtered_tree, file_token_scores);
        let filtered_tree_with_tokens_count = count_tokens_string(&filtered_tree_with_tokens);
        if filtered_tree_with_tokens_count <= token_budget {
            return TruncatedFileTree {
                printed_tree: filtered_tree_with_tokens,
                token_count: filtered_tree_with_tokens_count,
                truncation_level: "unimportant-files",
            };
        }
        let pruned = prune_file_token_scores(&filtered_tree, file_token_scores, token_budget);
        if pruned.token_count <= token_budget {
            return TruncatedFileTree {
                printed_tree: pruned.printed_tree,
                token_count: pruned.token_count,
                truncation_level: "tokens",
            };
        }
    }

    // Depth-based truncation.
    let all_files = get_files_with_depths(&filtered_tree, 0);
    let mut sorted_files = all_files;
    sorted_files.sort_by_key(|entry| std::cmp::Reverse(entry.depth));

    let sample_count = 30usize.min(sorted_files.len());
    let seed = format!(
        "{}{}",
        serde_json::to_string(
            &sorted_files
                .iter()
                .map(|entry| (entry.path.clone(), entry.depth))
                .collect::<Vec<_>>()
        )
        .unwrap_or_default(),
        sample_count
    );
    let sample_files = sample_size_with_seed(&sorted_files, sample_count, &seed);
    let sample_text = sample_files
        .iter()
        .map(|entry| entry.node.name.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let sample_tokens = count_tokens(&sample_text);
    let avg_tokens_per_file = if sample_count == 0 {
        0.0
    } else {
        sample_tokens as f64 / sample_count as f64
    };

    let mut current_tree = filtered_tree;
    let mut current_token_count = filtered_tree_no_tokens_count;
    let mut current_printed_tree = String::new();

    if sample_count == 0 || avg_tokens_per_file <= 0.0 {
        return TruncatedFileTree {
            printed_tree: current_printed_tree,
            token_count: current_token_count,
            truncation_level: "depth-based",
        };
    }

    let mut tokens_to_remove = current_token_count as i64 - token_budget as i64;
    let mut estimated_files_to_remove = ((0.5 * tokens_to_remove as f64) / avg_tokens_per_file)
        .ceil() as usize
        + 100;
    let mut iteration_count = 0usize;
    let mut previous_token_count = usize::MAX;

    while estimated_files_to_remove > 0 && iteration_count < 10 {
        let take = estimated_files_to_remove.min(sorted_files.len());
        let files_to_remove: BTreeSet<String> = sorted_files[..take]
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        sorted_files.drain(..take);
        current_tree = current_tree
            .iter()
            .filter_map(|node| filter_removed_files(node, &files_to_remove))
            .collect();
        current_printed_tree = print_file_tree(&current_tree, 0);
        current_token_count = count_tokens_string(&current_printed_tree);
        if current_token_count >= previous_token_count {
            break;
        }
        previous_token_count = current_token_count;
        tokens_to_remove = current_token_count as i64 - token_budget as i64;
        estimated_files_to_remove = if tokens_to_remove > 0 {
            ((0.5 * tokens_to_remove as f64) / avg_tokens_per_file).ceil() as usize + 100
        } else {
            0
        };
        iteration_count += 1;
    }

    TruncatedFileTree {
        printed_tree: current_printed_tree,
        token_count: current_token_count,
        truncation_level: "depth-based",
    }
}

#[derive(Clone)]
struct FileWithDepth {
    node: FileTreeNode,
    path: String,
    depth: usize,
}

fn get_files_with_depths(nodes: &[FileTreeNode], parent_depth: usize) -> Vec<FileWithDepth> {
    let mut out = Vec::new();
    for node in nodes {
        if node.kind == FileNodeKind::File {
            out.push(FileWithDepth {
                node: node.clone(),
                path: node.file_path.clone(),
                depth: parent_depth,
            });
        } else {
            for child in &node.children {
                out.extend(get_files_with_depths(
                    std::slice::from_ref(child),
                    parent_depth + 1,
                ));
            }
        }
    }
    out
}

fn filter_removed_files(node: &FileTreeNode, remove: &BTreeSet<String>) -> Option<FileTreeNode> {
    if node.kind == FileNodeKind::File {
        return (!remove.contains(&node.file_path)).then(|| node.clone());
    }
    let children: Vec<FileTreeNode> = node
        .children
        .iter()
        .filter_map(|child| filter_removed_files(child, remove))
        .collect();
    if children.is_empty() {
        None
    } else {
        Some(FileTreeNode {
            children,
            ..node.clone()
        })
    }
}

fn sample_size_with_seed<T: Clone>(
    array: &[T],
    size: usize,
    seed: &str,
) -> Vec<T> {
    let mut result = array.to_vec();
    let digest = Sha256::digest(seed.as_bytes());
    let mut state = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8]));
    let mut next = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as f64 / (u64::MAX as f64 + 1.0)
    };
    for index in (1..result.len()).rev() {
        let swap = (next() * (index as f64 + 1.0)).floor() as usize;
        result.swap(index, swap.min(index));
    }
    result.truncate(size.min(result.len()));
    result
}

struct PrunedScores {
    printed_tree: String,
    token_count: usize,
}

fn prune_file_token_scores(
    file_tree: &[FileTreeNode],
    file_token_scores: &BTreeMap<String, BTreeMap<String, f64>>,
    token_budget: usize,
) -> PrunedScores {
    let mut sorted_tokens: Vec<(String, String, f64)> = Vec::new();
    for (file_path, tokens) in file_token_scores {
        for (token, score) in tokens {
            sorted_tokens.push((file_path.clone(), token.clone(), *score));
        }
    }
    sorted_tokens.sort_by(|left, right| {
        left.2
            .partial_cmp(&right.2)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let printed_tree = print_file_tree_with_tokens(file_tree, file_token_scores);
    let mut total_tokens = count_tokens_string(&printed_tree);
    if total_tokens <= token_budget {
        return PrunedScores {
            printed_tree,
            token_count: total_tokens,
        };
    }

    let tokens_to_remove = total_tokens - token_budget;
    let initial_keep_index = tokens_to_remove.div_ceil(5);
    let mut pruned: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    for (file_path, token, score) in sorted_tokens.iter().skip(initial_keep_index) {
        pruned
            .entry(file_path.clone())
            .or_default()
            .insert(token.clone(), *score);
    }

    let mut printed = print_file_tree_with_tokens(file_tree, &pruned);
    total_tokens = count_tokens_string(&printed);
    let mut index = initial_keep_index;

    while total_tokens > token_budget && index < sorted_tokens.len() {
        let remaining_to_remove = total_tokens - token_budget;
        let batch_size = remaining_to_remove.div_ceil(5) + 500;
        let end = (index + batch_size).min(sorted_tokens.len());
        for (file_path, token, _) in &sorted_tokens[index..end] {
            if let Some(tokens) = pruned.get_mut(file_path) {
                tokens.remove(token);
                if tokens.is_empty() {
                    pruned.remove(file_path);
                }
            }
        }
        printed = print_file_tree_with_tokens(file_tree, &pruned);
        total_tokens = count_tokens_string(&printed);
        index = end;
    }

    PrunedScores {
        printed_tree: printed,
        token_count: total_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-tree-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tree_walk_skips_ignored_and_reports_paths() {
        let dir = temp_project("walk");
        fs::create_dir_all(dir.join("src/nested")).unwrap();
        fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(dir.join("src/nested/lib.rs"), "").unwrap();
        fs::write(dir.join("node_modules/pkg/index.js"), "x").unwrap();
        fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(dir.join("ignored.txt"), "no").unwrap();

        let tree = get_project_file_tree(&dir, None, &[]);
        let mut paths = get_all_file_paths(&tree, "");
        paths.sort();
        assert_eq!(
            paths,
            vec![
                ".gitignore".to_string(),
                "src/main.rs".to_string(),
                "src/nested/lib.rs".to_string()
            ]
        );
        let printed = print_file_tree(&tree, 0);
        assert!(printed.contains("src/\n main.rs\n nested/\n  lib.rs\n"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unimportant_files_and_directories_are_removed() {
        let dir = temp_project("unimportant");
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("dist")).unwrap();
        fs::write(dir.join("src/main.ts"), "").unwrap();
        fs::write(dir.join("src/app.min.js"), "").unwrap();
        fs::write(dir.join("dist/bundle.js"), "").unwrap();
        fs::write(dir.join("logo.png"), "").unwrap();
        let tree = get_project_file_tree(&dir, None, &[]);
        let filtered = remove_unimportant_files(tree);
        let mut paths = get_all_file_paths(&filtered, "");
        paths.sort();
        assert_eq!(paths, vec!["src/main.ts".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncation_prefers_tokens_then_depth() {
        let dir = temp_project("truncate");
        fs::create_dir_all(dir.join("src")).unwrap();
        for index in 0..40 {
            fs::write(dir.join(format!("src/file{index}.rs")), "").unwrap();
        }
        let tree = get_project_file_tree(&dir, None, &[]);
        let mut scores = BTreeMap::new();
        for index in 0..40 {
            let mut tokens = BTreeMap::new();
            tokens.insert(format!("symbol{index}"), 1.0);
            scores.insert(format!("src/file{index}.rs"), tokens);
        }
        let full = truncate_file_tree_based_on_token_budget(&tree, &scores, 100_000);
        assert_eq!(full.truncation_level, "none");
        assert!(full.printed_tree.contains("symbol0"));
        let pruned = truncate_file_tree_based_on_token_budget(&tree, &scores, 80);
        assert_eq!(pruned.truncation_level, "tokens");
        assert!(pruned.token_count <= 80);
        let tiny = truncate_file_tree_based_on_token_budget(&tree, &scores, 1);
        assert_eq!(tiny.truncation_level, "depth-based");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tree_printing_shows_directories_and_indents_children() {
        let tree = vec![FileTreeNode {
            name: "src".into(),
            kind: FileNodeKind::Directory,
            file_path: "src".into(),
            last_read_time: None,
            children: vec![
                FileTreeNode {
                    name: "a.rs".into(),
                    kind: FileNodeKind::File,
                    file_path: "src/a.rs".into(),
                    last_read_time: None,
                    children: vec![],
                },
                FileTreeNode {
                    name: "empty".into(),
                    kind: FileNodeKind::Directory,
                    file_path: "src/empty".into(),
                    last_read_time: None,
                    children: vec![],
                },
            ],
        }];
        assert_eq!(print_file_tree(&tree, 0), "src/\n a.rs\n empty/\n");
        assert_eq!(print_file_tree_with_tokens(&tree, &BTreeMap::new()), "src/\n a.rs\n");
    }
}
