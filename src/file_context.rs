//! Project file context, ported from `common/src/util/file.ts`
//! (`ProjectFileContext`).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::code_map::{self, FileTokenData, SourceReader};
use crate::project_file_tree::{
    FileNodeKind, FileTreeNode, FileTreeContext, get_all_file_paths, get_project_file_tree,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitChanges {
    pub git_available: Option<bool>,
    pub branch: Option<String>,
    /// `None` when the field was not reported; `Some(vec![])` when reported empty.
    pub changed_files: Option<Vec<String>>,
    pub changed_file_count: Option<usize>,
    pub changed_file_scan_truncated: Option<bool>,
    pub repository_visibility: Option<String>,
    pub commit_count: Option<usize>,
    pub history_is_shallow: Option<bool>,
    pub commit_date_percentiles: BTreeMap<String, String>,
    pub merged_pull_request_count: Option<usize>,
    pub human_contributor_count: Option<usize>,
    pub bot_contributor_count: Option<usize>,
    pub history_scan_truncated: Option<bool>,
    pub contributor_count: Option<usize>,
    pub file_count: Option<usize>,
    pub file_count_is_lower_bound: Option<bool>,
    pub test_file_count: Option<usize>,
    pub status: Option<String>,
    pub diff: Option<String>,
    pub diff_cached: Option<String>,
    pub last_commit_messages: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SystemInfo {
    pub platform: String,
    pub shell: String,
    pub node_version: String,
    pub arch: String,
    pub homedir: String,
    pub cpus: usize,
    pub chrome_available: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectFileContext {
    pub project_root: String,
    pub cwd: String,
    pub file_tree: Vec<FileTreeNode>,
    pub file_token_scores: BTreeMap<String, BTreeMap<String, f64>>,
    pub token_callers: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    pub knowledge_files: BTreeMap<String, String>,
    pub user_knowledge_files: BTreeMap<String, String>,
    pub agent_templates: BTreeMap<String, Value>,
    pub custom_tool_definitions: BTreeMap<String, Value>,
    pub skills: BTreeMap<String, Value>,
    pub include_home_skills: bool,
    pub git_changes: GitChanges,
    pub changes_since_last_chat: BTreeMap<String, String>,
    pub shell_config_files: BTreeMap<String, String>,
    pub system_info: SystemInfo,
}

/// File tree and symbol index computed from project files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComputedProjectIndex {
    pub file_tree: Vec<FileTreeNode>,
    pub file_token_scores: BTreeMap<String, BTreeMap<String, f64>>,
    pub token_callers: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

/// Build the file tree from relative paths, matching `buildFileTree` in the
/// SDK run state. Directories come first, then files, sorted by name.
pub fn build_file_tree(file_paths: &[String]) -> Vec<FileTreeNode> {
    let mut nodes: BTreeMap<String, FileTreeNode> = BTreeMap::new();
    for file_path in file_paths {
        let parts: Vec<&str> = file_path.split('/').collect();
        for (index, part) in parts.iter().enumerate() {
            let current_path = parts[..=index].join("/");
            let is_file = index + 1 == parts.len();
            nodes.entry(current_path.clone()).or_insert_with(|| FileTreeNode {
                name: (*part).to_string(),
                kind: if is_file {
                    FileNodeKind::File
                } else {
                    FileNodeKind::Directory
                },
                file_path: current_path,
                last_read_time: None,
                children: Vec::new(),
            });
        }
    }
    let mut pending: Vec<String> = nodes.keys().cloned().collect();
    pending.sort_by(|a, b| {
        b.matches('/')
            .count()
            .cmp(&a.matches('/').count())
            .then_with(|| a.cmp(b))
    });
    let mut roots = Vec::new();
    for path in pending {
        let Some(node) = nodes.remove(&path) else {
            continue;
        };
        match path.rsplit_once('/') {
            Some((parent, _)) if nodes.contains_key(parent) => {
                if let Some(parent_node) = nodes.get_mut(parent) {
                    parent_node.children.push(node);
                }
            }
            _ => roots.push(node),
        }
    }

    fn sort_nodes(nodes: &mut [FileTreeNode]) {
        nodes.sort_by(|a, b| {
            let rank = |node: &FileTreeNode| usize::from(!node.is_directory());
            rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
        });
        for node in nodes {
            sort_nodes(&mut node.children);
        }
    }
    sort_nodes(&mut roots);
    roots
}

struct ProjectFilesReader<'a> {
    files: &'a BTreeMap<String, String>,
}

impl SourceReader for ProjectFilesReader<'_> {
    fn read(&mut self, file_path: &str) -> Result<Option<String>, String> {
        Ok(self
            .files
            .get(file_path)
            .filter(|content| !content.is_empty())
            .cloned())
    }
}

/// Index an in-memory project file map, matching
/// `computeProjectIndexFromFiles` in the SDK run state.
pub fn compute_project_index_from_files(
    cwd: &std::path::Path,
    project_files: &BTreeMap<String, String>,
) -> ComputedProjectIndex {
    let file_paths: Vec<String> = project_files.keys().cloned().collect();
    if file_paths.is_empty() {
        return ComputedProjectIndex::default();
    }
    let file_tree = build_file_tree(&file_paths);
    let mut reader = ProjectFilesReader {
        files: project_files,
    };
    let data: FileTokenData =
        code_map::get_file_token_scores_sync(cwd, &file_paths, Some(&mut reader), None);
    ComputedProjectIndex {
        file_tree,
        file_token_scores: data.token_scores,
        token_callers: data.token_callers,
    }
}

/// Index a project discovered from disk. With `skip_symbol_index`, only the
/// file tree is built, matching the base3 root behavior.
pub async fn build_discovered_project_index(
    project_root: &std::path::Path,
    skip_symbol_index: bool,
) -> ComputedProjectIndex {
    let file_tree = get_project_file_tree(project_root, None, &[]);
    let file_paths = get_all_file_paths(&file_tree, "");
    if skip_symbol_index || file_paths.is_empty() {
        return ComputedProjectIndex {
            file_tree,
            ..ComputedProjectIndex::default()
        };
    }
    let data = code_map::get_file_token_scores(project_root.to_path_buf(), file_paths).await;
    ComputedProjectIndex {
        file_tree,
        file_token_scores: data.token_scores,
        token_callers: data.token_callers,
    }
}

impl ProjectFileContext {
    pub fn file_tree_context(&self) -> FileTreeContext {
        FileTreeContext {
            file_tree: self.file_tree.clone(),
            file_token_scores: self.file_token_scores.clone(),
            token_callers: self.token_callers.clone(),
        }
    }

    /// Install a computed file tree and symbol index.
    pub fn apply_project_index(&mut self, index: ComputedProjectIndex) {
        self.file_tree = index.file_tree;
        self.file_token_scores = index.file_token_scores;
        self.token_callers = index.token_callers;
    }
}

/// Build a project context with the file tree and symbol index for
/// `project_root`. Knowledge files, git changes, agents, and skills are added
/// by the run-state layer after this step.
pub async fn build_project_file_context(
    project_root: &std::path::Path,
    skip_symbol_index: bool,
) -> ProjectFileContext {
    let index = build_discovered_project_index(project_root, skip_symbol_index).await;
    let root = project_root.to_string_lossy().into_owned();
    let mut context = ProjectFileContext {
        project_root: root.clone(),
        cwd: root,
        ..ProjectFileContext::default()
    };
    context.apply_project_index(index);
    context
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_exposes_the_tree_view_read_subtree_uses() {
        let mut context = ProjectFileContext::default();
        context.file_token_scores.insert(
            "src/main.rs".into(),
            BTreeMap::from([("main".to_string(), 1.0)]),
        );
        let view = context.file_tree_context();
        assert!(view.file_tree.is_empty());
        assert_eq!(view.file_token_scores["src/main.rs"]["main"], 1.0);
        assert!(view.token_callers.is_empty());
    }

    #[test]
    fn builds_nested_tree_with_directories_first() {
        let tree = build_file_tree(&[
            "src/main.rs".to_string(),
            "README.md".to_string(),
            "src/lib.rs".to_string(),
        ]);
        assert_eq!(tree.len(), 2);
        assert!(tree[0].is_directory());
        assert_eq!(tree[0].name, "src");
        assert_eq!(tree[0].children.len(), 2);
        assert_eq!(tree[0].children[0].name, "lib.rs");
        assert_eq!(tree[1].name, "README.md");
    }

    #[test]
    fn indexes_project_files_for_read_files_callers() {
        let files = BTreeMap::from([
            ("src/def.ts".to_string(), "export function foo() {}".to_string()),
            ("src/use.ts".to_string(), "function run() { foo(); }".to_string()),
        ]);
        let index = compute_project_index_from_files(std::path::Path::new("/tmp/proj"), &files);
        assert!(index.file_token_scores["src/def.ts"]["foo"] > 0.0);
        assert_eq!(index.token_callers["src/def.ts"]["foo"], vec!["src/use.ts"]);
        assert_eq!(index.file_tree[0].name, "src");
    }

    #[tokio::test]
    async fn skipped_index_keeps_only_tree() {
        let root = std::env::temp_dir().join(format!("freebuff-context-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.ts"), "function a() {}").unwrap();
        let index = build_discovered_project_index(&root, true).await;
        assert!(!index.file_tree.is_empty());
        assert!(index.file_token_scores.is_empty());
        assert!(index.token_callers.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
