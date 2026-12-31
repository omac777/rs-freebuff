//! Project file context, ported from `common/src/util/file.ts`
//! (`ProjectFileContext`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};
use tokio::process::Command;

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

/// Project `git_changes` down to the exportable aggregate contract. Never
/// includes paths, branch names, or raw patch fields.
pub fn to_repo_snapshot(git_changes: &GitChanges) -> Option<Value> {
    let mut object = serde_json::Map::new();
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            object.insert(key.to_string(), value);
        }
    };
    put("gitAvailable", git_changes.git_available.map(Value::Bool));
    put(
        "repositoryVisibility",
        git_changes
            .repository_visibility
            .as_ref()
            .map(|value| Value::String(value.clone())),
    );
    put("fileCount", git_changes.file_count.map(|value| json!(value)));
    put(
        "fileCountIsLowerBound",
        git_changes.file_count_is_lower_bound.map(Value::Bool),
    );
    put(
        "testFileCount",
        git_changes.test_file_count.map(|value| json!(value)),
    );
    put("commitCount", git_changes.commit_count.map(|value| json!(value)));
    put(
        "historyIsShallow",
        git_changes.history_is_shallow.map(Value::Bool),
    );
    put(
        "historyScanTruncated",
        git_changes.history_scan_truncated.map(Value::Bool),
    );
    if !git_changes.commit_date_percentiles.is_empty() {
        put(
            "commitDatePercentiles",
            Some(json!(git_changes.commit_date_percentiles)),
        );
    }
    put(
        "mergedPullRequestCount",
        git_changes
            .merged_pull_request_count
            .map(|value| json!(value)),
    );
    put(
        "humanContributorCount",
        git_changes.human_contributor_count.map(|value| json!(value)),
    );
    put(
        "botContributorCount",
        git_changes.bot_contributor_count.map(|value| json!(value)),
    );
    put(
        "contributorCount",
        git_changes.contributor_count.map(|value| json!(value)),
    );
    put(
        "changedFileCount",
        git_changes.changed_file_count.map(|value| json!(value)),
    );
    put(
        "changedFileScanTruncated",
        git_changes.changed_file_scan_truncated.map(Value::Bool),
    );
    if object.is_empty() {
        None
    } else {
        Some(Value::Object(object))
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
    let file_paths = get_all_file_paths(&index.file_tree, "");
    let knowledge_files = load_knowledge_files_from_paths(project_root, &file_paths);
    let home_dir = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let user_knowledge_files = home_dir
        .as_deref()
        .map(load_user_knowledge_files)
        .unwrap_or_default();
    let test_file_count = file_paths
        .iter()
        .filter(|path| is_test_file_path(path))
        .count();
    let file_count_is_lower_bound =
        file_paths.len() >= crate::tools::ignore::DEFAULT_MAX_FILES;
    let git_changes = get_git_changes(
        project_root,
        file_paths.len(),
        file_count_is_lower_bound,
        test_file_count,
    )
    .await;
    let mut context = ProjectFileContext {
        project_root: root.clone(),
        cwd: root,
        knowledge_files,
        user_knowledge_files,
        git_changes,
        system_info: get_system_info(),
        ..ProjectFileContext::default()
    };
    context.apply_project_index(index);
    context
}


pub const KNOWLEDGE_FILE_NAMES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const KNOWLEDGE_FILE_NAMES_LOWERCASE: [&str; 2] = ["agents.md", "claude.md"];
const MAX_CHANGED_FILES: usize = 25;
const MAX_GIT_PATH_OUTPUT_CHARS: usize = 500_000;
const MAX_SUBPROCESS_OUTPUT_CHARS: usize = 10_000_000;
const SUBPROCESS_TRUNCATION_MARKER: &str = "\n[output truncated]";

fn file_name_of(path: &str) -> &str {
    path.rsplit('/').next_back().unwrap_or(path)
}

/// Match `isKnowledgeFile`: AGENTS.md, CLAUDE.md, and `*.knowledge.md`.
pub fn is_knowledge_file(file_path: &str) -> bool {
    let file_name = file_name_of(file_path).to_lowercase();
    KNOWLEDGE_FILE_NAMES_LOWERCASE.contains(&file_name.as_str())
        || file_name.ends_with(".knowledge.md")
}

fn select_highest_priority_knowledge_file(candidates: &[String]) -> Option<String> {
    for priority_name in KNOWLEDGE_FILE_NAMES_LOWERCASE {
        if let Some(found) = candidates
            .iter()
            .find(|file| file.to_lowercase().ends_with(priority_name))
        {
            return Some(found.clone());
        }
    }
    None
}

/// Select one knowledge file per directory: AGENTS.md first, then CLAUDE.md.
pub fn select_knowledge_file_paths(all_file_paths: &[String]) -> Vec<String> {
    let mut by_directory: Vec<(String, Vec<String>)> = Vec::new();
    for file_path in all_file_paths {
        if !is_knowledge_file(file_path) {
            continue;
        }
        let directory = match file_path.rsplit_once('/') {
            Some((directory, _)) => directory.to_string(),
            None => ".".to_string(),
        };
        if let Some((_, files)) = by_directory.iter_mut().find(|(dir, _)| *dir == directory) {
            files.push(file_path.clone());
        } else {
            by_directory.push((directory, vec![file_path.clone()]));
        }
    }
    let mut selected = Vec::new();
    for (_, files) in by_directory {
        if let Some(file) = select_highest_priority_knowledge_file(&files) {
            selected.push(file);
        }
    }
    selected
}

/// Read the selected knowledge files under `cwd`.
pub fn load_knowledge_files_from_paths(
    cwd: &Path,
    file_paths: &[String],
) -> BTreeMap<String, String> {
    let mut knowledge_files = BTreeMap::new();
    for file_path in select_knowledge_file_paths(file_paths) {
        if let Ok(content) = std::fs::read_to_string(cwd.join(&file_path)) {
            knowledge_files.insert(file_path, content);
        }
    }
    knowledge_files
}

/// Load the highest-priority hidden knowledge file from the home directory.
pub fn load_user_knowledge_files(home_dir: &Path) -> BTreeMap<String, String> {
    let mut user_knowledge_files = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(home_dir) else {
        return user_knowledge_files;
    };
    let mut candidates: BTreeMap<String, String> = BTreeMap::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some(name_without_dot) = name.strip_prefix('.') else {
            continue;
        };
        let lower_name = name_without_dot.to_lowercase();
        if KNOWLEDGE_FILE_NAMES_LOWERCASE.contains(&lower_name.as_str()) {
            candidates.insert(lower_name, name);
        }
    }
    for priority_name in KNOWLEDGE_FILE_NAMES_LOWERCASE {
        if let Some(actual_name) = candidates.get(priority_name)
            && let Ok(content) = std::fs::read_to_string(home_dir.join(actual_name))
        {
            user_knowledge_files.insert(format!("~/{actual_name}"), content);
            break;
        }
    }
    user_knowledge_files
}

/// Match `isTestFilePath` for repository test-count metadata.
pub fn is_test_file_path(file_path: &str) -> bool {
    const TEST_DIRECTORIES: [&str; 6] = ["__tests__", "__specs__", "test", "tests", "spec", "specs"];
    let normalized = file_path.replace('\\', "/");
    let mut segments: Vec<&str> = normalized.split('/').collect();
    let Some(file_name) = segments.pop() else {
        return false;
    };
    if segments.iter().any(|segment| {
        TEST_DIRECTORIES.contains(&segment.to_lowercase().as_str())
    }) {
        return true;
    }
    let lower = file_name.to_lowercase();
    let test_dot = Regex::new(r"\.(?:test|tests|spec|specs|cy)\.").expect("valid regex");
    let test_prefix = Regex::new(r"^(?:test|spec)_[^.]+\.[^.]+$").expect("valid regex");
    let test_suffix = Regex::new(r"_(?:test|tests|spec|specs)\.[^.]+$").expect("valid regex");
    let test_only = Regex::new(r"^(?:test|tests|spec|specs)\.[^.]+$").expect("valid regex");
    let camel = Regex::new(r"(?:Test|Tests|TestCase|Spec)\.[^.]+$").expect("valid regex");
    test_dot.is_match(&lower)
        || test_prefix.is_match(&lower)
        || test_suffix.is_match(&lower)
        || test_only.is_match(&lower)
        || camel.is_match(file_name)
}

/// Chrome executable search from the reference system-info helper.
pub fn find_chrome_executable() -> Option<PathBuf> {
    let paths: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Google Chrome Beta.app/Contents/MacOS/Google Chrome Beta",
            "/Applications/Google Chrome Dev.app/Contents/MacOS/Google Chrome Dev",
            "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ]
    } else if cfg!(target_os = "linux") {
        &[
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/google-chrome-beta",
            "/usr/bin/google-chrome-unstable",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/snap/bin/chromium",
        ]
    } else {
        &[]
    };
    paths
        .iter()
        .map(PathBuf::from)
        .find(|path| path.exists())
}

/// Current machine details for the system prompt.
pub fn get_system_info() -> SystemInfo {
    let homedir = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    let cpus = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1);
    SystemInfo {
        platform: std::env::consts::OS.to_string(),
        shell: "bash".to_string(),
        node_version: String::new(),
        arch: std::env::consts::ARCH.to_string(),
        homedir,
        cpus,
        chrome_available: find_chrome_executable().is_some(),
    }
}

#[derive(Debug, Clone)]
struct GitOutput {
    stdout: String,
    truncated: bool,
}

fn truncate_subprocess_output(text: String, max_chars: usize) -> GitOutput {
    if text.chars().count() <= max_chars {
        return GitOutput {
            stdout: text,
            truncated: false,
        };
    }
    let prefix: String = text.chars().take(max_chars).collect();
    GitOutput {
        stdout: format!("{prefix}{SUBPROCESS_TRUNCATION_MARKER}"),
        truncated: true,
    }
}

fn complete_git_output(output: &GitOutput) -> String {
    if !output.truncated {
        return output.stdout.clone();
    }
    let prefix = output
        .stdout
        .strip_suffix(SUBPROCESS_TRUNCATION_MARKER)
        .unwrap_or(&output.stdout);
    match prefix.rfind('\n') {
        Some(index) => prefix[..index].to_string(),
        None => String::new(),
    }
}

async fn run_git_output(
    cwd: &Path,
    args: &[&str],
    max_chars: usize,
) -> Option<GitOutput> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    Some(truncate_subprocess_output(stdout, max_chars))
}

async fn run_gh_visibility(cwd: &Path) -> Option<String> {
    let future = Command::new("gh")
        .args(["repo", "view", "--json", "visibility", "--jq", ".visibility"])
        .current_dir(cwd)
        .output();
    let output = tokio::time::timeout(Duration::from_millis(1_000), future)
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[derive(Debug, Default, PartialEq, Eq)]
struct HistoryStats {
    human_contributor_count: usize,
    bot_contributor_count: usize,
    merged_pull_request_count: usize,
    commit_date_percentiles: Option<BTreeMap<String, String>>,
}

fn parse_history_stats(output: &str) -> HistoryStats {
    let bot_pattern = Regex::new(
        r"(?i)(?:\[bot\]|(?:^|[\s._+/@-])(?:bot|dependabot|renovate|github-actions|codecov|coveralls|greenkeeper|mergify|semantic-release|release-please)(?:$|[\s._+/@-]))",
    )
    .expect("valid bot regex");
    let noreply_pattern = Regex::new(
        r"(?i)^(?:(\d+)\+)?([^@]+)@users\.noreply\.github\.com$",
    )
    .expect("valid noreply regex");
    let merge_pr = Regex::new(r"(?i)^Merge pull request #(\d+)\b").expect("valid regex");
    let squash_pr = Regex::new(r"(?i)\(#(\d+)\)\s*$").expect("valid regex");
    let pull_request = Regex::new(r"(?i)\(pull request #(\d+)\)\s*$").expect("valid regex");

    let mut contributors: BTreeMap<String, bool> = BTreeMap::new();
    let mut merged_pull_requests: BTreeSet<String> = BTreeSet::new();
    let mut commit_dates: Vec<String> = Vec::new();
    for line in output.split('\n') {
        let mut parts = line.splitn(4, '\t');
        let raw_name = parts.next().unwrap_or("");
        let raw_email = parts.next().unwrap_or("");
        let raw_date = parts.next().unwrap_or("");
        let raw_subject = parts.next().unwrap_or("");
        let name = raw_name.trim();
        let email = raw_email.trim().to_lowercase();
        let date = raw_date.trim();
        let subject = raw_subject.trim();
        if name.is_empty() && email.is_empty() {
            continue;
        }
        if date.len() == 10
            && date.as_bytes()[4] == b'-'
            && date.as_bytes()[7] == b'-'
            && date.chars().enumerate().all(|(index, ch)| {
                matches!(index, 4 | 7) || ch.is_ascii_digit()
            })
        {
            commit_dates.push(date.to_string());
        }
        let github_email = if let Some(captures) = noreply_pattern.captures(&email) {
            let user = captures.get(2).map(|m| m.as_str()).unwrap_or("");
            format!("{user}@users.noreply.github.com")
        } else {
            email.clone()
        };
        let key = if !github_email.is_empty() {
            github_email
        } else {
            name.to_lowercase()
        };
        let is_bot = bot_pattern.is_match(&format!("{name} {email}"));
        let entry = contributors.entry(key).or_insert(false);
        *entry = *entry || is_bot;
        for pattern in [&merge_pr, &squash_pr, &pull_request] {
            if let Some(captures) = pattern.captures(subject)
                && let Some(id) = captures.get(1)
            {
                merged_pull_requests.insert(id.as_str().to_string());
                break;
            }
        }
    }
    let bot_contributor_count = contributors.values().filter(|is_bot| **is_bot).count();
    commit_dates.sort();
    let percentile = |value: f64| -> Option<String> {
        if commit_dates.is_empty() {
            return None;
        }
        let index = if value == 0.0 {
            0
        } else {
            (value * commit_dates.len() as f64).ceil() as usize - 1
        };
        commit_dates.get(index.min(commit_dates.len() - 1)).cloned()
    };
    let p0 = percentile(0.0);
    let p25 = percentile(0.25);
    let p50 = percentile(0.5);
    let p75 = percentile(0.75);
    let p100 = percentile(1.0);
    let commit_date_percentiles = match (p0, p25, p50, p75, p100) {
        (Some(p0), Some(p25), Some(p50), Some(p75), Some(p100)) => Some(BTreeMap::from([
            ("p0".to_string(), p0),
            ("p25".to_string(), p25),
            ("p50".to_string(), p50),
            ("p75".to_string(), p75),
            ("p100".to_string(), p100),
        ])),
        _ => None,
    };
    HistoryStats {
        human_contributor_count: contributors.len().saturating_sub(bot_contributor_count),
        bot_contributor_count,
        merged_pull_request_count: merged_pull_requests.len(),
        commit_date_percentiles,
    }
}

/// Collect the compact repository summary for the system prompt.
pub async fn get_git_changes(
    cwd: &Path,
    file_count: usize,
    file_count_is_lower_bound: bool,
    test_file_count: usize,
) -> GitChanges {
    let branch = run_git_output(cwd, &["rev-parse", "--abbrev-ref", "HEAD"], MAX_SUBPROCESS_OUTPUT_CHARS);
    let unstaged = run_git_output(
        cwd,
        &["diff", "--name-only", "--"],
        MAX_GIT_PATH_OUTPUT_CHARS,
    );
    let staged = run_git_output(
        cwd,
        &["diff", "--cached", "--name-only", "--"],
        MAX_GIT_PATH_OUTPUT_CHARS,
    );
    let untracked = run_git_output(
        cwd,
        &["ls-files", "--others", "--exclude-standard"],
        MAX_GIT_PATH_OUTPUT_CHARS,
    );
    let commit_count = run_git_output(
        cwd,
        &["rev-list", "--count", "HEAD"],
        MAX_SUBPROCESS_OUTPUT_CHARS,
    );
    let history = run_git_output(
        cwd,
        &[
            "log",
            "--use-mailmap",
            "--format=%aN%x09%aE%x09%cs%x09%s",
            "HEAD",
        ],
        MAX_SUBPROCESS_OUTPUT_CHARS,
    );
    let shallow = run_git_output(
        cwd,
        &["rev-parse", "--is-shallow-repository"],
        MAX_SUBPROCESS_OUTPUT_CHARS,
    );
    let visibility = run_gh_visibility(cwd);
    let (branch, unstaged, staged, untracked, commit_count, history, shallow, visibility) = tokio::join!(
        branch,
        unstaged,
        staged,
        untracked,
        commit_count,
        history,
        shallow,
        visibility
    );
    let path_results = [&unstaged, &staged, &untracked];
    let mut changed: BTreeSet<String> = BTreeSet::new();
    for output in path_results.into_iter().flatten() {
        for line in complete_git_output(output).split('\n') {
            let line = line.trim();
            if !line.is_empty() {
                changed.insert(line.to_string());
            }
        }
    }
    let changed_files: Vec<String> = changed.into_iter().collect();
    let changed_file_count = changed_files.len();
    let changed_file_scan_truncated = path_results
        .iter()
        .any(|result| result.as_ref().is_some_and(|output| output.truncated));
    let git_available = path_results.iter().any(|result| result.is_some());
    let visibility_value = visibility.unwrap_or_default().to_lowercase();
    let repository_visibility = if matches!(visibility_value.as_str(), "public" | "private" | "internal") {
        visibility_value
    } else {
        "unknown".to_string()
    };
    let history_stats = history
        .as_ref()
        .map(|output| parse_history_stats(&complete_git_output(output)));
    GitChanges {
        git_available: Some(git_available),
        branch: branch
            .as_ref()
            .map(|output| output.stdout.trim().to_string())
            .filter(|value| !value.is_empty()),
        changed_files: Some(changed_files.into_iter().take(MAX_CHANGED_FILES).collect()),
        changed_file_count: Some(changed_file_count),
        changed_file_scan_truncated: Some(changed_file_scan_truncated),
        repository_visibility: Some(repository_visibility),
        commit_count: commit_count.and_then(|output| output.stdout.trim().parse::<usize>().ok()),
        history_is_shallow: shallow.map(|output| output.stdout.trim() == "true"),
        commit_date_percentiles: if history.as_ref().is_some_and(|output| output.truncated) {
            BTreeMap::new()
        } else {
            history_stats
                .as_ref()
                .and_then(|stats| stats.commit_date_percentiles.clone())
                .unwrap_or_default()
        },
        merged_pull_request_count: history_stats
            .as_ref()
            .map(|stats| stats.merged_pull_request_count),
        human_contributor_count: history_stats
            .as_ref()
            .map(|stats| stats.human_contributor_count),
        bot_contributor_count: history_stats
            .as_ref()
            .map(|stats| stats.bot_contributor_count),
        history_scan_truncated: history.as_ref().map(|output| output.truncated),
        contributor_count: history_stats.as_ref().map(|stats| {
            stats.human_contributor_count + stats.bot_contributor_count
        }),
        file_count: Some(file_count),
        file_count_is_lower_bound: Some(file_count_is_lower_bound),
        test_file_count: Some(test_file_count),
        status: None,
        diff: None,
        diff_cached: None,
        last_commit_messages: None,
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

    #[test]
    fn knowledge_file_priority_picks_agents_over_claude_per_directory() {
        let paths = vec![
            "AGENTS.md".to_string(),
            "CLAUDE.md".to_string(),
            "docs/CLAUDE.md".to_string(),
            "docs/AGENTS.md".to_string(),
            "src/auth.knowledge.md".to_string(),
            "README.md".to_string(),
        ];
        assert_eq!(
            select_knowledge_file_paths(&paths),
            vec!["AGENTS.md".to_string(), "docs/AGENTS.md".to_string()]
        );
        assert!(is_knowledge_file("src/auth.knowledge.md"));
        assert!(!is_knowledge_file("src/readme.md"));
    }

    #[test]
    fn test_file_paths_match_common_conventions() {
        assert!(is_test_file_path("src/a.test.ts"));
        assert!(is_test_file_path("tests/core.ts"));
        assert!(is_test_file_path("pkg/HandlerTest.java"));
        assert!(!is_test_file_path("src/main.rs"));
    }

    #[test]
    fn repo_snapshot_keeps_aggregates_and_drops_paths_and_patches() {
        let changes = GitChanges {
            git_available: Some(true),
            branch: Some("feature/secret".to_string()),
            changed_files: Some(vec!["src/private.ts".to_string()]),
            changed_file_count: Some(1),
            changed_file_scan_truncated: Some(false),
            repository_visibility: Some("private".to_string()),
            commit_count: Some(4471),
            history_is_shallow: Some(false),
            history_scan_truncated: Some(false),
            commit_date_percentiles: BTreeMap::from([(
                "p50".to_string(),
                "2023-01-09".to_string(),
            )]),
            merged_pull_request_count: Some(812),
            human_contributor_count: Some(34),
            bot_contributor_count: Some(2),
            contributor_count: Some(36),
            file_count: Some(8123),
            file_count_is_lower_bound: Some(false),
            test_file_count: Some(611),
            status: Some("On branch feature/secret".to_string()),
            diff: Some("diff --git a/src/private.ts b/src/private.ts".to_string()),
            diff_cached: None,
            last_commit_messages: Some("Raise the floor".to_string()),
        };
        let snapshot = to_repo_snapshot(&changes).unwrap();
        let text = snapshot.to_string();
        for forbidden in [
            "branch",
            "changedFiles",
            "status",
            "diff",
            "lastCommitMessages",
            "feature/secret",
            "private.ts",
            "Raise the floor",
        ] {
            assert!(!text.contains(forbidden), "{forbidden}");
        }
        assert_eq!(snapshot["gitAvailable"], true);
        assert_eq!(snapshot["fileCount"], 8123);
        assert_eq!(snapshot["commitDatePercentiles"]["p50"], "2023-01-09");
        assert_eq!(to_repo_snapshot(&GitChanges::default()), None);
    }

    #[test]
    fn history_stats_count_contributors_and_merge_subjects() {
        let output = "Alice\talice@example.com\t2024-01-01\tInitial\n\
Alice\talice@example.com\t2024-02-01\tMerge pull request #42 from x\n\
dependabot[bot]\t49699333+dependabot[bot]@users.noreply.github.com\t2024-03-01\tBump\n\
Bob\tbob@example.com\t2024-04-01\tFix (#43)";
        let stats = parse_history_stats(output);
        assert_eq!(stats.human_contributor_count, 2);
        assert_eq!(stats.bot_contributor_count, 1);
        assert_eq!(stats.merged_pull_request_count, 2);
        let dates = stats.commit_date_percentiles.expect("percentiles");
        assert_eq!(dates["p0"], "2024-01-01");
        assert_eq!(dates["p100"], "2024-04-01");
    }
}
