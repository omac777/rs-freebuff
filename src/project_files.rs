//! Project root, chat ids, and per-project chat data directories.
//!
//! Port of the chat-directory part of `cli/src/project-files.ts`. The
//! sponsored project identity write is not wired here.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use time::OffsetDateTime;

static PROJECT_ROOT: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static CURRENT_CHAT_ID: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn project_root_slot() -> &'static Mutex<Option<PathBuf>> {
    PROJECT_ROOT.get_or_init(|| Mutex::new(None))
}

fn current_chat_id_slot() -> &'static Mutex<Option<String>> {
    CURRENT_CHAT_ID.get_or_init(|| Mutex::new(None))
}

/// Resolve the CLI config directory.
pub fn get_config_dir() -> PathBuf {
    if let Ok(configured) = std::env::var("FREEBUFF_CONFIG_DIR")
        && !configured.is_empty()
        && Path::new(&configured).is_absolute()
    {
        return PathBuf::from(configured);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let environment = std::env::var("NEXT_PUBLIC_CB_ENVIRONMENT").unwrap_or_default();
    let dir_name = if environment.is_empty() || environment == "prod" {
        "manicode".to_string()
    } else {
        format!("manicode-{environment}")
    };
    home.join(".config").join(dir_name)
}

fn new_chat_id() -> String {
    let now = OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}-{:02}-{:02}.{:03}Z",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

pub fn set_project_root(dir: &Path) {
    if let Ok(mut slot) = project_root_slot().lock() {
        *slot = Some(dir.to_path_buf());
    }
}

pub fn get_project_root() -> Option<PathBuf> {
    project_root_slot()
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
}

pub fn try_get_project_root() -> Option<PathBuf> {
    get_project_root()
}

pub fn get_current_chat_id() -> String {
    if let Ok(mut slot) = current_chat_id_slot().lock() {
        if let Some(id) = slot.as_ref() {
            return id.clone();
        }
        let id = new_chat_id();
        *slot = Some(id.clone());
        return id;
    }
    new_chat_id()
}

pub fn set_current_chat_id(chat_id: &str) -> String {
    if let Ok(mut slot) = current_chat_id_slot().lock() {
        *slot = Some(chat_id.to_string());
    }
    chat_id.to_string()
}

pub fn start_new_chat() -> String {
    let id = new_chat_id();
    set_current_chat_id(&id)
}

/// Project-specific data directory for a root and config directory.
pub fn project_data_dir(config_dir: &Path, project_root: &Path) -> PathBuf {
    let base_name = project_root
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    config_dir.join("projects").join(base_name)
}

pub fn get_project_data_dir() -> Option<PathBuf> {
    let root = get_project_root()?;
    Some(project_data_dir(&get_config_dir(), &root))
}

fn ensure_chat_directory(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
}

fn mtime_ms(path: &Path) -> f64 {
    fs::metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or(0.0)
}

pub fn most_recent_chat_dir_in(project_data_dir: &Path) -> Option<PathBuf> {
    let chats_dir = project_data_dir.join("chats");
    let entries = fs::read_dir(&chats_dir).ok()?;
    let mut best: Option<(PathBuf, f64)> = None;
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let dir = entry.path();
        let saved_at = mtime_ms(&dir.join("run-state.json"))
            .max(mtime_ms(&dir.join("chat-messages.json")));
        if saved_at > best.as_ref().map(|(_, time)| *time).unwrap_or(0.0) {
            best = Some((dir, saved_at));
        }
    }
    best.map(|(dir, _)| dir)
}

pub fn get_most_recent_chat_dir() -> Option<PathBuf> {
    let data_dir = get_project_data_dir()?;
    most_recent_chat_dir_in(&data_dir)
}

pub fn get_current_chat_dir() -> Option<PathBuf> {
    let data_dir = get_project_data_dir()?;
    let chat_id = get_current_chat_id();
    let dir = data_dir.join("chats").join(chat_id);
    ensure_chat_directory(&dir);
    Some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_uses_project_basename() {
        let dir = project_data_dir(
            Path::new("/home/user/.config/manicode"),
            Path::new("/work/project"),
        );
        assert!(dir.ends_with("projects/project"));
        assert!(!new_chat_id().contains(':'));
    }
}
