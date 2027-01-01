//! Persistent anonymous analytics id.
//!
//! Port of `cli/src/utils/anonymous-id.ts`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::project_files::get_config_dir;

const ANONYMOUS_ID_FILE: &str = "analytics-id.json";

static CACHED_ANONYMOUS_ID: Mutex<Option<String>> = Mutex::new(None);

fn anonymous_id_path(config_dir: &Path) -> PathBuf {
    config_dir.join(ANONYMOUS_ID_FILE)
}

fn read_persisted_anonymous_id(config_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(anonymous_id_path(config_dir)).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    parsed
        .get("anonymousId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

fn persist_anonymous_id(config_dir: &Path, anonymous_id: &str) {
    let _ = fs::create_dir_all(config_dir);
    let _ = fs::write(
        anonymous_id_path(config_dir),
        serde_json::to_string_pretty(&json!({ "anonymousId": anonymous_id })).unwrap_or_default(),
    );
}

pub fn generate_anonymous_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Return a stable id, reading or minting it on first run, cached per process.
pub fn get_or_create_persistent_anonymous_id() -> String {
    get_or_create_persistent_anonymous_id_in(&get_config_dir())
}

pub fn get_or_create_persistent_anonymous_id_in(config_dir: &Path) -> String {
    if let Ok(cache) = CACHED_ANONYMOUS_ID.lock()
        && let Some(id) = cache.as_ref()
    {
        return id.clone();
    }
    if let Some(existing) = read_persisted_anonymous_id(config_dir) {
        if let Ok(mut cache) = CACHED_ANONYMOUS_ID.lock() {
            *cache = Some(existing.clone());
        }
        return existing;
    }
    rotate_persistent_anonymous_id_in(config_dir)
}

/// Mint and persist a new id, and cache it.
pub fn rotate_persistent_anonymous_id() -> String {
    rotate_persistent_anonymous_id_in(&get_config_dir())
}

pub fn rotate_persistent_anonymous_id_in(config_dir: &Path) -> String {
    let minted = generate_anonymous_id();
    persist_anonymous_id(config_dir, &minted);
    if let Ok(mut cache) = CACHED_ANONYMOUS_ID.lock() {
        *cache = Some(minted.clone());
    }
    minted
}

pub fn reset_anonymous_id_cache() {
    if let Ok(mut cache) = CACHED_ANONYMOUS_ID.lock() {
        *cache = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_rotates_ids() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-anon-id-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        reset_anonymous_id_cache();
        let first = get_or_create_persistent_anonymous_id_in(&dir);
        reset_anonymous_id_cache();
        assert_eq!(get_or_create_persistent_anonymous_id_in(&dir), first);
        let second = rotate_persistent_anonymous_id_in(&dir);
        assert_ne!(first, second);
        let _ = fs::remove_dir_all(&dir);
    }
}
