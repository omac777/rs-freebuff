//! Project file context, ported from `common/src/util/file.ts`
//! (`ProjectFileContext`).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::project_file_tree::{FileTreeNode, FileTreeContext};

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

impl ProjectFileContext {
    pub fn file_tree_context(&self) -> FileTreeContext {
        FileTreeContext {
            file_tree: self.file_tree.clone(),
            file_token_scores: self.file_token_scores.clone(),
        }
    }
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
    }
}
