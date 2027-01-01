//! Git runner and private runtime directory for sponsored runs.
//! Ported from `cli/src/utils/sponsored-git.ts`.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub async fn run_sponsored_git(args: &[&str], cwd: Option<&str>) -> GitResult {
    let mut command = Command::new("git");
    command.args(args);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    match command.output() {
        Ok(output) => GitResult {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        },
        Err(error) => GitResult {
            exit_code: -1,
            stdout: String::new(),
            stderr: format!("git could not be run: {error}"),
        },
    }
}

pub fn sponsored_runtime_dir(project_root: &Path, run_id: &str) -> std::path::PathBuf {
    project_root
        .join(".freebuff")
        .join("sponsored-runtime")
        .join(run_id)
}

pub const SPONSORED_GIT_TIMEOUT: Duration = Duration::from_secs(60);
