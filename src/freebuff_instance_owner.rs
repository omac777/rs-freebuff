//! Legacy single-session instance owner record.
//!
//! Port of `cli/src/utils/freebuff-instance-owner.ts`.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::freebuff_session_identity::freebuff_cli_attempt_id;
use crate::freebuff_session_relaunch::token_key;

const OWNER_FILE: &str = "freebuff-instance-owner.json";

pub struct FreebuffInstanceOwner {
    pub instance_id: String,
    pub pid: i64,
    pub token_key: Option<String>,
}

fn owner_path(config_dir: &Path) -> std::path::PathBuf {
    config_dir.join(OWNER_FILE)
}

fn read_owner(config_dir: &Path) -> Option<FreebuffInstanceOwner> {
    let text = fs::read_to_string(owner_path(config_dir)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let instance_id = value.get("instanceId")?.as_str()?.to_string();
    let pid = value.get("pid")?.as_i64()?;
    Some(FreebuffInstanceOwner {
        instance_id,
        pid,
        token_key: value
            .get("tokenKey")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn is_process_running(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if result == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn record_freebuff_instance_owner(
    config_dir: &Path,
    pid: i64,
    instance_id: &str,
    token: Option<&str>,
) {
    let _ = fs::create_dir_all(config_dir);
    let mut object = serde_json::Map::new();
    object.insert("instanceId".into(), Value::String(instance_id.to_string()));
    object.insert("pid".into(), Value::from(pid));
    if let Some(token) = token.filter(|token| !token.is_empty()) {
        object.insert("tokenKey".into(), Value::String(token_key(token)));
    }
    if let Ok(text) = serde_json::to_string_pretty(&Value::Object(object)) {
        let _ = fs::write(owner_path(config_dir), text);
    }
}

pub fn is_freebuff_instance_owned_by_dead_local_process(
    config_dir: &Path,
    instance_id: &str,
) -> bool {
    let Some(owner) = read_owner(config_dir) else {
        return false;
    };
    owner.instance_id == instance_id && !is_process_running(owner.pid)
}

/// The legacy hour a dead local CLI left behind, if this account matches.
pub fn dead_legacy_freebuff_owner(
    config_dir: &Path,
    current_pid: i64,
    token: &str,
) -> Option<String> {
    let owner = read_owner(config_dir)?;
    if owner.instance_id.is_empty()
        || freebuff_cli_attempt_id(Some(&owner.instance_id)).is_some()
    {
        return None;
    }
    if owner
        .token_key
        .as_deref()
        .is_some_and(|key| key != token_key(token))
    {
        return None;
    }
    if owner.pid <= 0
        || owner.pid == current_pid
        || crate::freebuff_session_relaunch::is_process_alive(owner.pid)
    {
        return None;
    }
    Some(owner.instance_id)
}

pub fn forget_freebuff_instance_owner(config_dir: &Path, instance_id: &str) {
    if read_owner(config_dir).is_none_or(|owner| owner.instance_id != instance_id) {
        return;
    }
    let _ = fs::remove_file(owner_path(config_dir));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-owner-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn owner_record_read_and_forget() {
        let dir = temp_config_dir("basic");
        record_freebuff_instance_owner(&dir, 123, "legacy-id", Some("tok"));
        assert!(!is_freebuff_instance_owned_by_dead_local_process(
            &dir, "legacy-id"
        ));
        // Wrong account gets nothing.
        assert_eq!(dead_legacy_freebuff_owner(&dir, 999, "other"), None);
        forget_freebuff_instance_owner(&dir, "other");
        assert!(owner_path(&dir).exists());
        forget_freebuff_instance_owner(&dir, "legacy-id");
        assert!(!owner_path(&dir).exists());
        let _ = fs::remove_dir_all(dir);
    }
}
