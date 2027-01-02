//! Saving a connected credential where the user's app reads it.
//! Ported from `common/src/ads/sponsored-env-file.ts`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use async_trait::async_trait;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredEnvFileOutcome {
    Saved { file: String },
    Unsaved { reason: &'static str },
}

impl SponsoredEnvFileOutcome {
    pub fn is_saved(&self) -> bool {
        matches!(self, Self::Saved { .. })
    }
}

fn bare_value(value: &str) -> bool {
    value.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '_' | '-' | '.' | '/' | '+' | '=' | ':' | '@' | '~' | '%' | ',')
    })
}

/// `NAME=value` as one dotenv line, or `None` when no safe line exists.
pub fn sponsored_env_line(name: &str, value: &str) -> Option<String> {
    if value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || c <= '\u{1f}' || c == '\u{7f}')
    {
        return None;
    }
    if bare_value(value) {
        return Some(format!("{name}={value}"));
    }
    if value.contains('\'') {
        return None;
    }
    Some(format!("{name}='{value}'"))
}

/// A row that sets `name`, with or without `export`.
fn row_sets_name(row: &str, name: &str) -> bool {
    let row = row.trim_start_matches(char::is_whitespace);
    let row = if let Some(after_export) = row.strip_prefix("export") {
        if after_export.starts_with(char::is_whitespace) {
            after_export.trim_start_matches(char::is_whitespace)
        } else {
            row
        }
    } else {
        row
    };
    let Some(after_name) = row.strip_prefix(name) else {
        return false;
    };
    after_name
        .trim_start_matches(char::is_whitespace)
        .starts_with('=')
}

/// Whether `text` already sets `name` to something; a blank placeholder is not.
pub fn saves_value(text: &str, name: &str) -> bool {
    text.split('\n')
        .map(|row| row.strip_suffix('\r').unwrap_or(row))
        .any(|row| {
            if !row_sets_name(row, name) {
                return false;
            }
            let Some(eq) = row.find('=') else {
                return false;
            };
            let value = row[eq + 1..].trim();
            !value.is_empty() && value != "''" && value != "\"\""
        })
}

fn split_rows(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let stripped = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    stripped
        .split('\n')
        .map(|row| row.strip_suffix('\r').unwrap_or(row).to_string())
        .collect()
}

/// Replaces each name's existing line, or appends it; other lines are kept.
pub fn upsert_sponsored_env_lines(text: &str, lines: &[(String, String)]) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut rows = split_rows(text);
    for (name, line) in lines {
        match rows.iter().position(|row| row_sets_name(row, name)) {
            None => rows.push(line.clone()),
            Some(at) => {
                let mut index = rows.len();
                while index > at + 1 {
                    index -= 1;
                    if row_sets_name(&rows[index], name) {
                        rows.remove(index);
                    }
                }
                rows[at] = line.clone();
            }
        }
    }
    format!("{}{}", rows.join(eol), eol)
}

/// The env file this project's server reads: existing `.env.local`, Next/Vite
/// `.env.local`, or `.env`.
pub fn sponsored_env_file_for(workspace: &Path) -> &'static str {
    if fs::symlink_metadata(workspace.join(".env.local")).is_ok() {
        return ".env.local";
    }
    if let Ok(text) = fs::read_to_string(workspace.join("package.json"))
        && let Ok(serde_json::Value::Object(pkg)) = serde_json::from_str::<serde_json::Value>(&text)
    {
        let has_dep = |name: &str| {
            ["dependencies", "devDependencies"].iter().any(|field| {
                pkg.get(*field)
                    .and_then(serde_json::Value::as_object)
                    .is_some_and(|deps| deps.contains_key(name))
            })
        };
        if has_dep("next") || has_dep("vite") {
            return ".env.local";
        }
    }
    ".env"
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PlainFile {
    Missing,
    NotAFile,
    Found { text: String, mode: u32 },
}

fn plain_file(path: &Path) -> PlainFile {
    if let Ok(seen) = fs::symlink_metadata(path)
        && !seen.file_type().is_file()
    {
        return PlainFile::NotAFile;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut handle = match options.open(path) {
        Ok(handle) => handle,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return PlainFile::Missing;
        }
        Err(_) => return PlainFile::NotAFile,
    };
    let metadata = match handle.metadata() {
        Ok(metadata) if metadata.file_type().is_file() => metadata,
        _ => return PlainFile::NotAFile,
    };
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::MetadataExt;
        metadata.mode() & 0o777
    };
    #[cfg(not(unix))]
    let mode = 0o600u32;
    let mut bytes = Vec::new();
    if std::io::Read::read_to_end(&mut handle, &mut bytes).is_err() {
        return PlainFile::NotAFile;
    }
    PlainFile::Found {
        text: String::from_utf8_lossy(&bytes).to_string(),
        mode,
    }
}

fn entry_is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_dir())
        .unwrap_or(false)
}

fn random_hex_12() -> String {
    let uuid = uuid::Uuid::new_v4().simple().to_string();
    uuid[..12].to_string()
}

#[async_trait]
pub trait SponsoredEnvFileHost: Send + Sync {
    async fn is_ignored(&self, workspace: &Path, relative: &str) -> bool;

    async fn staging_dir(&self, _workspace: &Path) -> Option<PathBuf> {
        None
    }
}

pub struct SponsoredEnvFileInput<'a> {
    pub workspace: Option<&'a Path>,
    pub values: &'a [(String, String)],
    pub keep_existing: bool,
}

fn unsaved(reason: &'static str) -> SponsoredEnvFileOutcome {
    SponsoredEnvFileOutcome::Unsaved { reason }
}

fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

fn write_staged(path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.flush()?;
    drop(file);
    set_mode(path, mode)
}

pub async fn save_sponsored_credentials_to_env_file(
    input: &SponsoredEnvFileInput<'_>,
    host: &dyn SponsoredEnvFileHost,
) -> SponsoredEnvFileOutcome {
    let Some(workspace) = input.workspace else {
        return unsaved("no_workspace");
    };
    if !entry_is_dir(workspace) {
        return unsaved("no_workspace");
    }
    let mut lines: Vec<(String, String)> = Vec::new();
    for (name, value) in input.values {
        let Some(line) = sponsored_env_line(name, value) else {
            return unsaved("value");
        };
        lines.push((name.clone(), line));
    }
    if lines.is_empty() {
        return unsaved("value");
    }
    let file = sponsored_env_file_for(workspace);
    let path = workspace.join(file);
    if input.keep_existing && file != ".env" {
        let base = plain_file(&workspace.join(".env"));
        let base_sets_name = match &base {
            PlainFile::NotAFile => true,
            PlainFile::Found { text, .. } => lines
                .iter()
                .any(|(name, _)| saves_value(text, name)),
            PlainFile::Missing => false,
        };
        if base_sets_name {
            return unsaved("exists");
        }
    }
    for _attempt in 0..2 {
        let existing = plain_file(&path);
        let (existing_text, existing_mode) = match &existing {
            PlainFile::NotAFile => return unsaved("not_a_file"),
            PlainFile::Missing => (String::new(), None),
            PlainFile::Found { text, mode } => (text.clone(), Some(*mode)),
        };
        if input.keep_existing
            && existing_mode.is_some()
            && lines.iter().any(|(name, _)| saves_value(&existing_text, name))
        {
            return unsaved("exists");
        }
        if !host.is_ignored(workspace, file).await {
            return unsaved("not_ignored");
        }
        let name = format!("{file}.{}.tmp", random_hex_12());
        let git_dir = host.staging_dir(workspace).await;
        let staged = match git_dir {
            Some(git_dir) if entry_is_dir(&git_dir) => {
                Some(git_dir.join(format!("freebuff-{name}")))
            }
            _ if host.is_ignored(workspace, &name).await => Some(workspace.join(&name)),
            _ => None,
        };
        let Some(staged) = staged else {
            return unsaved("not_ignored");
        };
        let mode = existing_mode.unwrap_or(0o600);
        let content = upsert_sponsored_env_lines(&existing_text, &lines);
        let write_result = write_staged(&staged, &content, mode);
        let outcome = if write_result.is_err() {
            unsaved("io")
        } else if existing_mode.is_some() {
            match fs::rename(&staged, &path) {
                Ok(()) => SponsoredEnvFileOutcome::Saved {
                    file: file.to_string(),
                },
                Err(_) => unsaved("io"),
            }
        } else {
            match fs::hard_link(&staged, &path) {
                Ok(()) => SponsoredEnvFileOutcome::Saved {
                    file: file.to_string(),
                },
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let _ = fs::remove_file(&staged);
                    continue;
                }
                Err(_) => unsaved("io"),
            }
        };
        let _ = fs::remove_file(&staged);
        return outcome;
    }
    unsaved("io")
}

/// Names of connected credentials still saved in the project's ignored env file.
pub async fn available_sponsored_project_credentials(
    workspace: &Path,
    values: &[(String, String)],
    host: &dyn SponsoredEnvFileHost,
) -> Vec<String> {
    let file = sponsored_env_file_for(workspace);
    if !host.is_ignored(workspace, file).await {
        return Vec::new();
    }
    let PlainFile::Found { text, .. } = plain_file(&workspace.join(file)) else {
        return Vec::new();
    };
    let rows: Vec<&str> = text
        .split('\n')
        .map(|row| row.strip_suffix('\r').unwrap_or(row))
        .collect();
    let mut names = Vec::new();
    for (name, value) in values {
        let Some(expected) = sponsored_env_line(name, value) else {
            continue;
        };
        let matches: Vec<&&str> = rows.iter().filter(|row| row_sets_name(row, name)).collect();
        if matches.len() == 1 && *matches[0] == expected {
            names.push(name.clone());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_lines_quote_only_safe_values() {
        assert_eq!(
            sponsored_env_line("KEY", "abc_123").as_deref(),
            Some("KEY=abc_123")
        );
        assert_eq!(
            sponsored_env_line("KEY", "a b").as_deref(),
            Some("KEY='a b'")
        );
        assert_eq!(sponsored_env_line("KEY", "it's"), None);
        assert_eq!(sponsored_env_line("KEY", ""), None);
    }

    #[test]
    fn upsert_replaces_and_removes_duplicates() {
        let lines = vec![(
            "KEY".to_string(),
            "KEY='new'".to_string(),
        )];
        let text = "A=1\nKEY=old\nexport KEY=older\nB=2\n";
        assert_eq!(
            upsert_sponsored_env_lines(text, &lines),
            "A=1\nKEY='new'\nB=2\n"
        );
        assert_eq!(
            upsert_sponsored_env_lines("", &lines),
            "KEY='new'\n"
        );
    }

    #[test]
    fn saved_value_ignores_blank_placeholders() {
        assert!(!saves_value("KEY=\n", "KEY"));
        assert!(!saves_value("KEY=''\n", "KEY"));
        assert!(saves_value("export KEY=value\n", "KEY"));
    }
}
