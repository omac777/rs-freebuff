//! The skill evaluator's view of a LOCAL run's worktree.
//! Ported from `common/src/ads/sponsored-step-check-context.ts`.
//!
//! Each surface supplies its own file system and sandboxed shell. This module
//! uses the local file system and calls a caller-supplied command runner.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::project_file_tree::{
    FileNodeKind, flatten_tree, get_project_file_tree,
};
use crate::sponsored_skill_checks::{
    SponsoredSkillCheckContext, SponsoredSkillCommandResult, SponsoredSkillScriptRun,
};

/// The largest file a check reads; bigger is treated as absent.
const STEP_CHECK_MAX_FILE_BYTES: u64 = 512 * 1024;
/// A fix is started only while the run's compute grant outlasts it by this much.
pub const SPONSORED_STEP_FIX_MIN_GRANT_MS: u64 = 2 * 60_000;

/// Each project file's size and mtime when the turn started.
pub type SponsoredStepBaseline = BTreeMap<String, String>;

/// `.env.example` and its exact-name siblings: what a run may write.
const ENV_TEMPLATE_NAMES: [&str; 3] = [".env.example", ".env.sample", ".env.template"];

static SAFE_ARG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9_@%+=:,./-]+$").expect("safe arg pattern valid")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredStepShell {
    Posix,
    Powershell,
}

impl SponsoredStepShell {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Posix => "posix",
            Self::Powershell => "powershell",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "posix" => Some(Self::Posix),
            "powershell" => Some(Self::Powershell),
            _ => None,
        }
    }
}

fn posix_basename(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn posix_dirname(path: &str) -> String {
    match path.rfind('/') {
        None => ".".to_string(),
        Some(0) => "/".to_string(),
        Some(index) => path[..index].to_string(),
    }
}

fn stamp(root: &Path, relative: &str) -> Option<String> {
    let metadata = fs::metadata(root.join(relative)).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let mtime_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    Some(format!("{}:{mtime_ms}", metadata.len()))
}

/// Every file in the worktree, plus `.env.example`, `.env.sample` and
/// `.env.template` beside each `package.json` and at the root.
pub fn project_files(root: &Path) -> Vec<String> {
    let tree = get_project_file_tree(root, None, &["/.freebuff/".to_string()]);
    let mut files: Vec<String> = flatten_tree(&tree)
        .into_iter()
        .filter(|node| node.kind == FileNodeKind::File)
        .map(|node| node.file_path)
        .collect();
    let seen: HashSet<String> = files.iter().cloned().collect();
    let mut packages: Vec<String> = files
        .iter()
        .filter(|file| posix_basename(file) == "package.json")
        .map(|file| posix_dirname(file))
        .collect();
    let mut dirs: Vec<String> = vec![".".to_string()];
    let mut seen_dirs: HashSet<String> = dirs.iter().cloned().collect();
    for package in packages.drain(..) {
        if seen_dirs.insert(package.clone()) {
            dirs.push(package);
        }
    }
    for dir in &dirs {
        for name in ENV_TEMPLATE_NAMES {
            let relative = if dir == "." {
                name.to_string()
            } else {
                format!("{dir}/{name}")
            };
            if seen.contains(&relative) {
                continue;
            }
            if stamp(root, &relative).is_some() {
                files.push(relative);
            }
        }
    }
    files
}

/// What "this run changed" is measured against. Taken before the agent's
/// first segment.
pub fn capture_sponsored_step_baseline(root: &Path) -> SponsoredStepBaseline {
    let mut baseline = SponsoredStepBaseline::new();
    for file in project_files(root) {
        if let Some(value) = stamp(root, &file) {
            baseline.insert(file, value);
        }
    }
    baseline
}

/// The project's JavaScript package manager, from which lockfile it has.
pub fn sponsored_package_manager_from_lockfiles(
    mut has: impl FnMut(&str) -> bool,
) -> &'static str {
    if has("bun.lock") || has("bun.lockb") {
        return "bun";
    }
    if has("pnpm-lock.yaml") {
        return "pnpm";
    }
    if has("yarn.lock") {
        return "yarn";
    }
    "npm"
}

fn package_manager_of(root: &Path) -> &'static str {
    sponsored_package_manager_from_lockfiles(|name| stamp(root, name).is_some())
}

/// One argv as a command line, quoted for the shell the broker runs.
pub fn sponsored_step_command_line(argv: &[String], shell: SponsoredStepShell) -> String {
    argv.iter()
        .map(|arg| {
            if SAFE_ARG.is_match(arg) {
                arg.clone()
            } else if shell == SponsoredStepShell::Powershell {
                format!("'{}'", arg.replace('\'', "''"))
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The skill evaluator's view of this run's worktree and sandbox.
pub struct LocalSponsoredStepCheckContext<'a> {
    root: PathBuf,
    baseline: SponsoredStepBaseline,
    run_command: &'a dyn Fn(&str, u64) -> SponsoredSkillCommandResult,
    shell: SponsoredStepShell,
    credential_names: &'a dyn Fn() -> Vec<String>,
    signup_confirmed: &'a dyn Fn() -> bool,
}

impl<'a> LocalSponsoredStepCheckContext<'a> {
    pub fn new(
        workspace_root: PathBuf,
        baseline: SponsoredStepBaseline,
        run_command: &'a dyn Fn(&str, u64) -> SponsoredSkillCommandResult,
        shell: SponsoredStepShell,
        credential_names: &'a dyn Fn() -> Vec<String>,
        signup_confirmed: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            root: workspace_root,
            baseline,
            run_command,
            shell,
            credential_names,
            signup_confirmed,
        }
    }

    fn read_workspace_file(&self, relative: &str) -> Option<String> {
        let absolute = self.root.join(relative);
        let metadata = fs::metadata(&absolute).ok()?;
        if !metadata.is_file() || metadata.len() > STEP_CHECK_MAX_FILE_BYTES {
            return None;
        }
        let bytes = fs::read(&absolute).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl SponsoredSkillCheckContext for LocalSponsoredStepCheckContext<'_> {
    fn files(&self) -> Vec<String> {
        project_files(&self.root)
    }

    fn changed_files(&self) -> Vec<String> {
        let mut changed = Vec::new();
        for file in project_files(&self.root) {
            if let Some(now) = stamp(&self.root, &file)
                && self.baseline.get(&file) != Some(&now)
            {
                changed.push(file);
            }
        }
        changed
    }

    fn read_file(&self, path: &str) -> Option<String> {
        self.read_workspace_file(path)
    }

    fn run_script(&self, script: &str, timeout_seconds: u64) -> SponsoredSkillScriptRun {
        let manifest = self.read_workspace_file("package.json");
        let mut scripts: serde_json::Map<String, Value> = serde_json::Map::new();
        if let Ok(Value::Object(parsed)) =
            serde_json::from_str::<Value>(manifest.as_deref().unwrap_or("{}"))
            && let Some(Value::Object(found)) = parsed.get("scripts")
        {
            scripts = found.clone();
        }
        if scripts.get(script).and_then(Value::as_str).is_none() {
            return SponsoredSkillScriptRun::Missing;
        }
        let pm = package_manager_of(&self.root);
        let command = sponsored_step_command_line(
            &[pm.to_string(), "run".to_string(), script.to_string()],
            self.shell,
        );
        SponsoredSkillScriptRun::Completed((self.run_command)(&command, timeout_seconds))
    }

    fn run_command(
        &self,
        argv: &[String],
        timeout_seconds: u64,
    ) -> SponsoredSkillCommandResult {
        let command = sponsored_step_command_line(argv, self.shell);
        (self.run_command)(&command, timeout_seconds)
    }

    fn credential_provided(&self, env: &str) -> bool {
        (self.credential_names)()
            .iter()
            .any(|name| name == env)
    }

    fn user_confirmed(&self, _check_id: &str) -> bool {
        (self.signup_confirmed)()
    }
}

/// Runs one shell command for the step checks.
pub type SponsoredStepCheckCommandRunner =
    Box<dyn Fn(&str, u64) -> SponsoredSkillCommandResult + Send + Sync>;

/// A step check context that owns its callbacks and baseline, so it can be
/// built before a turn starts and used for the whole turn.
pub struct OwnedSponsoredStepCheckContext {
    root: PathBuf,
    baseline: SponsoredStepBaseline,
    run_command: SponsoredStepCheckCommandRunner,
    credential_names: Box<dyn Fn() -> Vec<String> + Send + Sync>,
    signup_confirmed: Box<dyn Fn() -> bool + Send + Sync>,
}

impl OwnedSponsoredStepCheckContext {
    pub fn new(
        workspace_root: PathBuf,
        run_command: SponsoredStepCheckCommandRunner,
        credential_names: Box<dyn Fn() -> Vec<String> + Send + Sync>,
        signup_confirmed: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        let baseline = capture_sponsored_step_baseline(&workspace_root);
        Self {
            root: workspace_root,
            baseline,
            run_command,
            credential_names,
            signup_confirmed,
        }
    }

    fn read_workspace_file(&self, relative: &str) -> Option<String> {
        let absolute = self.root.join(relative);
        let metadata = fs::metadata(&absolute).ok()?;
        if !metadata.is_file() || metadata.len() > STEP_CHECK_MAX_FILE_BYTES {
            return None;
        }
        let bytes = fs::read(&absolute).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl SponsoredSkillCheckContext for OwnedSponsoredStepCheckContext {
    fn files(&self) -> Vec<String> {
        project_files(&self.root)
    }

    fn changed_files(&self) -> Vec<String> {
        let mut changed = Vec::new();
        for file in project_files(&self.root) {
            if let Some(now) = stamp(&self.root, &file)
                && self.baseline.get(&file) != Some(&now)
            {
                changed.push(file);
            }
        }
        changed
    }

    fn read_file(&self, path: &str) -> Option<String> {
        self.read_workspace_file(path)
    }

    fn run_script(&self, script: &str, timeout_seconds: u64) -> SponsoredSkillScriptRun {
        let manifest = self.read_workspace_file("package.json");
        let mut scripts: serde_json::Map<String, Value> = serde_json::Map::new();
        if let Ok(Value::Object(parsed)) =
            serde_json::from_str::<Value>(manifest.as_deref().unwrap_or("{}"))
            && let Some(Value::Object(found)) = parsed.get("scripts")
        {
            scripts = found.clone();
        }
        if scripts.get(script).and_then(Value::as_str).is_none() {
            return SponsoredSkillScriptRun::Missing;
        }
        let pm = package_manager_of(&self.root);
        let command = sponsored_step_command_line(
            &[pm.to_string(), "run".to_string(), script.to_string()],
            SponsoredStepShell::Posix,
        );
        SponsoredSkillScriptRun::Completed((self.run_command)(&command, timeout_seconds))
    }

    fn run_command(
        &self,
        argv: &[String],
        timeout_seconds: u64,
    ) -> SponsoredSkillCommandResult {
        let command = sponsored_step_command_line(argv, SponsoredStepShell::Posix);
        (self.run_command)(&command, timeout_seconds)
    }

    fn credential_provided(&self, env: &str) -> bool {
        (self.credential_names)()
            .iter()
            .any(|name| name == env)
    }

    fn user_confirmed(&self, _check_id: &str) -> bool {
        (self.signup_confirmed)()
    }
}

fn text_field(value: Option<&Value>, key: &str) -> String {
    value
        .and_then(|value| value.get(key))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// The terminal tool's result, as the skill evaluator reads a command.
pub fn sponsored_step_command_result(raw: &Value) -> SponsoredSkillCommandResult {
    let value = raw
        .as_array()
        .and_then(|items| items.first())
        .and_then(|item| item.get("value"));
    let exit_code = value
        .and_then(|value| value.get("exitCode"))
        .and_then(|code| {
            code.as_i64().or_else(|| {
                code.as_u64()
                    .and_then(|number| i64::try_from(number).ok())
            })
        });
    if let Some(exit_code) = exit_code {
        let output = [text_field(value, "stdout"), text_field(value, "stderr")]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        SponsoredSkillCommandResult {
            exit_code,
            output,
            unavailable: false,
        }
    } else {
        let output = [
            text_field(value, "stdout"),
            text_field(value, "stderr"),
            text_field(value, "message"),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
        SponsoredSkillCommandResult {
            exit_code: 1,
            output,
            unavailable: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quotes_arguments_for_each_shell() {
        let argv = vec!["npm".to_string(), "run".to_string(), "build".to_string()];
        assert_eq!(
            sponsored_step_command_line(&argv, SponsoredStepShell::Posix),
            "npm run build"
        );
        let spaced = vec!["node".to_string(), "has space's".to_string()];
        assert_eq!(
            sponsored_step_command_line(&spaced, SponsoredStepShell::Posix),
            "node 'has space'\\''s'"
        );
        assert_eq!(
            sponsored_step_command_line(&spaced, SponsoredStepShell::Powershell),
            "node 'has space''s'"
        );
    }

    #[test]
    fn package_manager_lockfile_order() {
        let bun = |name: &str| matches!(name, "bun.lock" | "yarn.lock");
        assert_eq!(sponsored_package_manager_from_lockfiles(bun), "bun");
        assert_eq!(
            sponsored_package_manager_from_lockfiles(|name| name == "pnpm-lock.yaml"),
            "pnpm"
        );
        assert_eq!(
            sponsored_package_manager_from_lockfiles(|name| name == "yarn.lock"),
            "yarn"
        );
        assert_eq!(sponsored_package_manager_from_lockfiles(|_| false), "npm");
    }

    #[test]
    fn reads_tool_command_results() {
        let done = sponsored_step_command_result(&json!([{
            "value": { "exitCode": 0, "stdout": "ok", "stderr": "" }
        }]));
        assert_eq!(done.exit_code, 0);
        assert_eq!(done.output, "ok");
        assert!(!done.unavailable);
        let unavailable = sponsored_step_command_result(&json!([{
            "value": { "message": "not started", "stderr": "bad" }
        }]));
        assert_eq!(unavailable.exit_code, 1);
        assert_eq!(unavailable.output, "bad\nnot started");
        assert!(unavailable.unavailable);
        let missing = sponsored_step_command_result(&json!({}));
        assert!(missing.unavailable);
        assert_eq!(missing.output, "");
    }

    #[test]
    fn context_reads_files_and_reports_changes() {
        let root = std::env::temp_dir().join(format!(
            "freebuff-step-context-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/app.ts"), "hello").unwrap();
        fs::write(root.join("package.json"), r#"{"scripts":{"build":"tsc"}}"#).unwrap();
        fs::write(root.join(".env.example"), "KEY=\n").unwrap();
        let baseline = capture_sponsored_step_baseline(&root);
        let files = project_files(&root);
        assert!(files.iter().any(|file| file == "src/app.ts"));
        assert!(files.iter().any(|file| file == ".env.example"));
        let ran = std::cell::RefCell::new(Vec::new());
        let run = |command: &str, _timeout: u64| {
            ran.borrow_mut().push(command.to_string());
            SponsoredSkillCommandResult {
                exit_code: 0,
                output: "ok".to_string(),
                unavailable: false,
            }
        };
        let credentials = || vec!["ACME_KEY".to_string()];
        let confirmed = || true;
        let context = LocalSponsoredStepCheckContext::new(
            root.clone(),
            baseline,
            &run,
            SponsoredStepShell::Posix,
            &credentials,
            &confirmed,
        );
        assert_eq!(context.read_file("src/app.ts").as_deref(), Some("hello"));
        assert!(context.read_file("../outside").is_none());
        assert_eq!(
            context.run_script("build", 120),
            SponsoredSkillScriptRun::Completed(SponsoredSkillCommandResult {
                exit_code: 0,
                output: "ok".to_string(),
                unavailable: false,
            })
        );
        assert_eq!(*ran.borrow(), vec!["npm run build".to_string()]);
        assert_eq!(
            context.run_script("missing", 120),
            SponsoredSkillScriptRun::Missing
        );
        assert!(context.credential_provided("ACME_KEY"));
        assert!(context.user_confirmed("any"));
        fs::write(root.join("src/app.ts"), "changed").unwrap();
        assert_eq!(context.changed_files(), vec!["src/app.ts".to_string()]);
        let _ = fs::remove_dir_all(root);
    }
}
