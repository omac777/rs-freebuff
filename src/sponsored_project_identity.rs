//! Persistent opaque identity for a local Git project.
//! Ported from `cli/src/utils/sponsored-project-identity.ts`.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use regex::Regex;

const EXCLUDE_LINE: &str = "/.freebuff/";

fn git(root: &Path, args: &[&str]) -> (Option<i32>, String) {
    match Command::new("git").arg("-C").arg(root).args(args).output() {
        Ok(output) => (output.status.code(), String::from_utf8_lossy(&output.stdout).to_string()),
        Err(_) => (None, String::new()),
    }
}

fn local_exclude_path(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git.join("info").join("exclude"));
    }
    if !dot_git.exists() {
        return None;
    }
    let (status, stdout) = git(root, &["rev-parse", "--git-path", "info/exclude"]);
    if status != Some(0) {
        return None;
    }
    let relative = stdout.trim();
    if relative.is_empty() {
        return None;
    }
    let path = Path::new(relative);
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        Some(root.join(path))
    }
}

pub fn exclude_freebuff_directory(root: &Path) {
    let Some(exclude) = local_exclude_path(root) else {
        return;
    };
    let current = fs::read_to_string(&exclude).unwrap_or_default();
    if current.lines().any(|line| line.trim() == EXCLUDE_LINE) {
        return;
    }
    let (status, _) = git(root, &["check-ignore", "-q", ".freebuff/project-id"]);
    if status == Some(0) {
        return;
    }
    if let Some(parent) = exclude.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let separator = if current.is_empty() || current.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&exclude) {
        let _ = write!(
            file,
            "{separator}# Freebuff's local project state\n{EXCLUDE_LINE}\n"
        );
    }
}

fn valid_uuid(value: &str) -> bool {
    Regex::new(r"^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
        .map(|re| re.is_match(value))
        .unwrap_or(false)
}

pub fn ensure_sponsored_project_identity(root: &Path) -> Option<String> {
    if !root.join(".git").exists() {
        return None;
    }
    let directory = root.join(".freebuff");
    let marker = directory.join("project-id");
    match fs::read_to_string(&marker) {
        Ok(current) => {
            let current = current.trim().to_lowercase();
            if !valid_uuid(&current) {
                return None;
            }
            exclude_freebuff_directory(root);
            return Some(current);
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return None,
        Err(_) => {}
    }
    if fs::create_dir_all(&directory).is_err() {
        return None;
    }
    let _ = fs::set_permissions(&directory, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let identity = uuid::Uuid::new_v4().to_string();
    let temporary = directory.join(format!("project-id.tmp-{}", uuid::Uuid::new_v4()));
    let write_result = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .and_then(|mut file| writeln!(file, "{identity}"));
    if write_result.is_err() {
        return None;
    }
    if fs::rename(&temporary, &marker).is_err() {
        let _ = fs::remove_file(&temporary);
        return None;
    }
    exclude_freebuff_directory(root);
    Some(identity)
}
