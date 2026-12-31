//! Freebuff session relaunch handoff and crash recovery.
//!
//! Port of `cli/src/utils/freebuff-session-relaunch.ts`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::freebuff_session_identity::freebuff_cli_attempt_id;

const LIVE_PREFIX: &str = "freebuff-live-";
const RELAUNCH_TTL_MS: i64 = 120_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreebuffSessionHandoff {
    pub instance_id: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelaunchFile {
    instance_id: String,
    model: String,
    token_key: String,
    saved_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiveRecordFile {
    instance_id: String,
    model: String,
    token_key: String,
    owner_pid: i64,
    expires_at: i64,
}

pub fn token_key(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn parse_instant_ms(value: &str) -> Option<i64> {
    let parsed =
        OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()?;
    Some(parsed.unix_timestamp() * 1000 + i64::from(parsed.millisecond()))
}

fn relaunch_path(config_dir: &Path, launcher_pid: &str) -> Option<PathBuf> {
    let valid = !launcher_pid.is_empty()
        && launcher_pid.chars().all(|ch| ch.is_ascii_digit())
        && !launcher_pid.starts_with('0');
    valid.then(|| config_dir.join(format!("freebuff-relaunch-{launcher_pid}.json")))
}

fn write_owner_only(path: &Path, content: &str) -> bool {
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let Ok(mut file) = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(path)
        else {
            return false;
        };
        file.write_all(content.as_bytes()).is_ok()
    }
    #[cfg(not(unix))]
    {
        fs::write(path, content).is_ok()
    }
}

/// Save the held slot for the launcher's update restart.
pub fn save_freebuff_session_for_relaunch(
    config_dir: &Path,
    launcher_pid: &str,
    handoff: &FreebuffSessionHandoff,
    token: &str,
    now_ms: i64,
) -> bool {
    let Some(path) = relaunch_path(config_dir, launcher_pid) else {
        return false;
    };
    let file = RelaunchFile {
        instance_id: handoff.instance_id.clone(),
        model: handoff.model.clone(),
        token_key: token_key(token),
        saved_at: now_ms,
    };
    let Ok(content) = serde_json::to_string(&file) else {
        return false;
    };
    write_owner_only(&path, &content)
}

/// Consume the launcher handoff for `token`. Always removes the file.
pub fn consume_freebuff_session_relaunch(
    config_dir: &Path,
    launcher_pid: &str,
    token: &str,
    now_ms: i64,
) -> Option<FreebuffSessionHandoff> {
    let path = relaunch_path(config_dir, launcher_pid)?;
    let result = (|| {
        let text = fs::read_to_string(&path).ok()?;
        let value: RelaunchFile = serde_json::from_str(&text).ok()?;
        let age = now_ms - value.saved_at;
        if value.token_key != token_key(token)
            || !(0..RELAUNCH_TTL_MS).contains(&age)
            || freebuff_cli_attempt_id(Some(&value.instance_id)).is_none()
        {
            return None;
        }
        Some(FreebuffSessionHandoff {
            instance_id: value.instance_id,
            model: value.model,
        })
    })();
    let _ = fs::remove_file(&path);
    result
}

fn live_path(config_dir: &Path, pid: i64) -> PathBuf {
    config_dir.join(format!("{LIVE_PREFIX}{pid}.json"))
}

/// Whether a signal 0 to `pid` says the process exists. Only ESRCH is dead.
pub fn is_process_alive(pid: i64) -> bool {
    if pid < 1 {
        return false;
    }
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if result == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

pub fn record_live_freebuff_session(
    config_dir: &Path,
    owner_pid: i64,
    handoff: &FreebuffSessionHandoff,
    expires_at: &str,
    token: &str,
) {
    let Some(expires_at) = parse_instant_ms(expires_at) else {
        return;
    };
    if freebuff_cli_attempt_id(Some(&handoff.instance_id)).is_none() {
        return;
    }
    let record = LiveRecordFile {
        instance_id: handoff.instance_id.clone(),
        model: handoff.model.clone(),
        token_key: token_key(token),
        owner_pid,
        expires_at,
    };
    let Ok(content) = serde_json::to_string(&record) else {
        return;
    };
    write_owner_only(&live_path(config_dir, owner_pid), &content);
}

/// Drop this process's live record (only the named instance, when given).
pub fn forget_live_freebuff_session(config_dir: &Path, owner_pid: i64, instance_id: Option<&str>) {
    let path = live_path(config_dir, owner_pid);
    if let Some(instance_id) = instance_id {
        let Ok(text) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(value) = serde_json::from_str::<LiveRecordFile>(&text) else {
            return;
        };
        if value.instance_id != instance_id {
            return;
        }
    }
    let _ = fs::remove_file(&path);
}

fn read_live_records(config_dir: &Path) -> Vec<(PathBuf, LiveRecordFile)> {
    let Ok(entries) = fs::read_dir(config_dir) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(LIVE_PREFIX) || !name.ends_with(".json") {
            continue;
        }
        let path = config_dir.join(name);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<LiveRecordFile>(&text) else {
            continue;
        };
        if freebuff_cli_attempt_id(Some(&value.instance_id)).is_some() && value.owner_pid >= 1 {
            records.push((path, value));
        }
    }
    records
}

/// Resume the unexpired hour a crashed CLI left behind, if any.
pub fn consume_crashed_freebuff_session(
    config_dir: &Path,
    token: &str,
    now_ms: i64,
    current_pid: i64,
) -> Option<FreebuffSessionHandoff> {
    let key = token_key(token);
    let records = read_live_records(config_dir);
    let mut alive = std::collections::BTreeMap::new();
    let mut alive_of = |pid: i64| -> bool {
        *alive
            .entry(pid)
            .or_insert_with(|| pid == current_pid || is_process_alive(pid))
    };
    let held_by_live_owner: std::collections::BTreeSet<String> = records
        .iter()
        .filter(|(_, record)| alive_of(record.owner_pid))
        .map(|(_, record)| record.instance_id.clone())
        .collect();
    let mut candidates: Vec<(PathBuf, LiveRecordFile)> = Vec::new();
    for (path, record) in records {
        if alive_of(record.owner_pid) {
            continue;
        }
        if record.expires_at <= now_ms {
            let _ = fs::remove_file(&path);
            continue;
        }
        if record.token_key == key && !held_by_live_owner.contains(&record.instance_id) {
            candidates.push((path, record));
        }
    }
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.1.expires_at));
    for (path, record) in candidates {
        let file_name = path.file_name()?.to_string_lossy().to_string();
        let claimed = path.with_file_name(format!("{file_name}.claimed-{current_pid}"));
        if fs::rename(&path, &claimed).is_err() {
            continue;
        }
        let _ = fs::remove_file(&claimed);
        forget_dead_records_for(config_dir, &record.instance_id, &mut alive_of);
        return Some(FreebuffSessionHandoff {
            instance_id: record.instance_id,
            model: record.model,
        });
    }
    None
}

fn forget_dead_records_for(
    config_dir: &Path,
    instance_id: &str,
    alive_of: &mut dyn FnMut(i64) -> bool,
) {
    for (path, record) in read_live_records(config_dir) {
        if record.instance_id == instance_id && !alive_of(record.owner_pid) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// After a handoff resumes an instance, clear dead records of the same claim.
pub fn forget_crash_records_for(config_dir: &Path, instance_id: &str) {
    let mut alive_of = |pid: i64| is_process_alive(pid);
    forget_dead_records_for(config_dir, instance_id, &mut alive_of);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-relaunch-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp config dir");
        dir
    }

    #[test]
    fn token_key_is_stable_hex() {
        let key = token_key("abc");
        assert_eq!(key.len(), 64);
        assert!(key.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(key, token_key("abc"));
        assert_ne!(key, token_key("abd"));
    }

    #[test]
    fn relaunch_handoff_round_trip_and_expiry() {
        let dir = temp_config_dir("handoff");
        let handoff = FreebuffSessionHandoff {
            instance_id: "cli:abc".into(),
            model: "m".into(),
        };
        assert!(save_freebuff_session_for_relaunch(
            &dir, "123", &handoff, "tok", 1000
        ));
        assert_eq!(
            consume_freebuff_session_relaunch(&dir, "123", "tok", 2000),
            Some(handoff.clone())
        );
        // File is removed after consumption.
        assert_eq!(
            consume_freebuff_session_relaunch(&dir, "123", "tok", 2000),
            None
        );
        assert!(save_freebuff_session_for_relaunch(
            &dir, "123", &handoff, "tok", 1000
        ));
        assert_eq!(
            consume_freebuff_session_relaunch(&dir, "123", "tok", 121_000),
            None
        );
        assert!(!save_freebuff_session_for_relaunch(
            &dir, "0", &handoff, "tok", 1000
        ));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn live_record_forget_scoped_to_instance() {
        let dir = temp_config_dir("live");
        let handoff = FreebuffSessionHandoff {
            instance_id: "cli:one".into(),
            model: "m".into(),
        };
        record_live_freebuff_session(
            &dir,
            42,
            &handoff,
            "2030-01-01T00:00:00Z",
            "tok",
        );
        forget_live_freebuff_session(&dir, 42, Some("cli:other"));
        assert!(live_path(&dir, 42).exists());
        forget_live_freebuff_session(&dir, 42, Some("cli:one"));
        assert!(!live_path(&dir, 42).exists());
        let _ = fs::remove_dir_all(dir);
    }
}
