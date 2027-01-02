//! The in-flight record of a sponsored run, and the boot sweep that reads it.
//! Ported from `cli/src/utils/sponsored-run-inflight.ts`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::private_state::{atomic_private_write, private_state_file};
use crate::sponsored_in_place::{SPONSORED_PARTIAL_EDITS_COPY, sponsored_partial_edits_diagnostic};
use crate::sponsored_run_token::SPONSORED_RUN_TOKEN_TTL_MS;

pub const SPONSORED_INFLIGHT_VERSION: u32 = 1;

/// One run this process owns while it spends the sponsor's compute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredInflightRecord {
    pub version: u32,
    pub proposal_id: String,
    pub run_id: String,
    pub run_token: String,
    pub pid: i64,
    pub started_at_ms: i64,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The run's port onto its in-flight records.
pub trait SponsoredInflightPort {
    fn list(&self) -> Vec<SponsoredInflightRecord>;
    fn put(&self, record: &SponsoredInflightRecord);
    fn remove(&self, run_id: &str);
    fn pid(&self) -> i64;
    fn is_alive(&self, pid: i64) -> bool;
}

/// The sentence a partial-edits run's card shows: the shared copy, plus the
/// one remedy a terminal has that Desktop's conversation does not name.
pub fn sponsored_cli_partial_edits_failure_reason(how: &str) -> String {
    let copy = match how {
        "failed" => SPONSORED_PARTIAL_EDITS_COPY.failed,
        _ => SPONSORED_PARTIAL_EDITS_COPY.interrupted,
    };
    format!("{copy} Run /ads:undo to revert them.")
}

/// The no-edits verdict of a run found at launch without one.
pub const SPONSORED_ORPHANED_RUN_DIAGNOSTIC: &str =
    "app-quit: the CLI exited without reporting a verdict (found at launch)";

const SPONSORED_ORPHANED_TURN_HOW: &str =
    "turn closed: the CLI exited without reporting a verdict (found at launch)";

const SPONSORED_ORPHANED_NO_EDITS_FAILURE: &str =
    "The sponsored task stopped when Freebuff closed, before it changed anything. Nothing was changed in your project.";

/// The failed report for a run whose process ended without one, read off the
/// receipts that process left on disk. `changed_receipts` returns the number
/// of changed receipts for the run.
pub fn orphaned_sponsored_run_report(
    run_id: &str,
    changed_receipts: &dyn Fn(&str) -> usize,
) -> Value {
    let edited = changed_receipts(run_id);
    if edited > 0 {
        json!({
            "state": "failed",
            "failureReason": sponsored_cli_partial_edits_failure_reason("interrupted"),
            "diagnosticReason": sponsored_partial_edits_diagnostic(
                SPONSORED_ORPHANED_TURN_HOW,
                edited as i64,
            ),
        })
    } else {
        json!({
            "state": "failed",
            "failureReason": SPONSORED_ORPHANED_NO_EDITS_FAILURE,
            "diagnosticReason": SPONSORED_ORPHANED_RUN_DIAGNOSTIC,
        })
    }
}

/// Whether `pid` names a live process.
pub fn sponsored_pid_is_alive(pid: i64) -> bool {
    if pid <= 0 || pid > i64::from(i32::MAX) {
        return false;
    }
    // SAFETY: `kill(pid, 0)` sends no signal and only checks existence.
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if result == 0 {
        return true;
    }
    let errno = std::io::Error::last_os_error().raw_os_error();
    errno != Some(libc::ESRCH)
}

pub struct SweepSponsoredInflightInput<'a> {
    pub inflight: &'a dyn SponsoredInflightPort,
    pub changed_receipts: &'a dyn Fn(&str) -> usize,
    pub has_outbox_report: &'a dyn Fn(&str) -> bool,
    pub token_available: bool,
    pub now: i64,
    pub enqueue: &'a mut dyn FnMut(&SponsoredInflightRecord, &Value),
}

/// Report every run whose process ended without a verdict. The record is
/// removed only after `enqueue` puts the report in the outbox. Returns the run
/// ids it reported.
pub fn sweep_sponsored_inflight_runs(input: &mut SweepSponsoredInflightInput<'_>) -> Vec<String> {
    let mut reported = Vec::new();
    for record in input.inflight.list() {
        if record.pid == input.inflight.pid() {
            continue;
        }
        if input.inflight.is_alive(record.pid) {
            continue;
        }
        if (input.has_outbox_report)(&record.run_id) {
            input.inflight.remove(&record.run_id);
            continue;
        }
        if input.now - record.started_at_ms > SPONSORED_RUN_TOKEN_TTL_MS as i64 {
            input.inflight.remove(&record.run_id);
            continue;
        }
        if !input.token_available {
            continue;
        }
        let update = orphaned_sponsored_run_report(&record.run_id, input.changed_receipts);
        (input.enqueue)(&record, &update);
        input.inflight.remove(&record.run_id);
        reported.push(record.run_id.clone());
    }
    reported
}

fn is_inflight_record(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.get("version").and_then(Value::as_u64) == Some(u64::from(SPONSORED_INFLIGHT_VERSION))
        && object.get("proposalId").is_some_and(Value::is_string)
        && object.get("runId").is_some_and(Value::is_string)
        && object.get("runToken").is_some_and(Value::is_string)
        && object.get("pid").is_some_and(Value::is_number)
        && object.get("startedAtMs").is_some_and(Value::is_number)
}

/// Tolerant: an unreadable or foreign record is `None`, never an error.
pub fn parse_sponsored_inflight_record(raw: Option<&str>) -> Option<SponsoredInflightRecord> {
    let raw = raw?;
    let value: Value = serde_json::from_str(raw).ok()?;
    if !is_inflight_record(&value) {
        return None;
    }
    let to_ms = |key: &str| -> Option<i64> {
        let number = value.get(key)?.as_f64()?;
        if number.is_finite() { Some(number as i64) } else { None }
    };
    Some(SponsoredInflightRecord {
        version: SPONSORED_INFLIGHT_VERSION,
        proposal_id: value.get("proposalId")?.as_str()?.to_string(),
        run_id: value.get("runId")?.as_str()?.to_string(),
        run_token: value.get("runToken")?.as_str()?.to_string(),
        pid: to_ms("pid")?,
        started_at_ms: to_ms("startedAtMs")?,
    })
}

/// Where every project's in-flight records live.
pub fn sponsored_inflight_base_directory() -> PathBuf {
    crate::config_dir::try_get_config_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("freebuff"))
        .join("sponsored-inflight")
}

static UUID_LIKE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[0-9a-f-]{36}$").expect("uuid-like pattern valid"));

fn inflight_file_stem(run_id: &str) -> String {
    if UUID_LIKE.is_match(run_id) {
        run_id.to_lowercase()
    } else {
        sha256_hex(run_id.as_bytes())
    }
}

/// One project's in-flight records by its key: `<base>/<key>/<runId>.json`.
#[derive(Debug, Clone)]
pub struct SponsoredInflightKeyStore {
    directory: PathBuf,
}

impl SponsoredInflightKeyStore {
    pub fn new(base: impl AsRef<Path>, key: &str) -> Self {
        Self {
            directory: base.as_ref().join(key),
        }
    }

    fn target(&self, run_id: &str) -> PathBuf {
        self.directory
            .join(format!("{}.json", inflight_file_stem(run_id)))
    }
}

impl SponsoredInflightPort for SponsoredInflightKeyStore {
    fn list(&self) -> Vec<SponsoredInflightRecord> {
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return Vec::new();
        };
        let mut records = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || !name.ends_with(".json") {
                continue;
            }
            let raw = fs::read_to_string(entry.path()).ok();
            if let Some(record) = parse_sponsored_inflight_record(raw.as_deref()) {
                records.push(record);
            }
        }
        records.sort_by(|left, right| {
            left.started_at_ms
                .cmp(&right.started_at_ms)
                .then_with(|| left.run_id.cmp(&right.run_id))
        });
        records
    }

    fn put(&self, record: &SponsoredInflightRecord) {
        let stem = inflight_file_stem(&record.run_id);
        let target = self.target(&record.run_id);
        let serialized = serde_json::to_string(record).unwrap_or_default();
        let _ = atomic_private_write(&self.directory, &stem, &target, &serialized);
    }

    fn remove(&self, run_id: &str) {
        let _ = fs::remove_file(self.target(run_id));
    }

    fn pid(&self) -> i64 {
        i64::from(std::process::id())
    }

    fn is_alive(&self, pid: i64) -> bool {
        sponsored_pid_is_alive(pid)
    }
}

/// One project's in-flight records, by its root.
pub fn sponsored_inflight_store(project_root: &Path, base: Option<&Path>) -> SponsoredInflightKeyStore {
    let base = base
        .map(Path::to_path_buf)
        .unwrap_or_else(sponsored_inflight_base_directory);
    let key = private_state_file(&base, project_root)
        .map(|file| file.key)
        .unwrap_or_else(|_| sha256_hex(project_root.to_string_lossy().as_bytes()));
    SponsoredInflightKeyStore::new(&base, &key)
}

/// The project keys that have an in-flight directory under `base`.
pub fn sponsored_inflight_keys(base: Option<&Path>) -> Vec<String> {
    let base = base
        .map(Path::to_path_buf)
        .unwrap_or_else(sponsored_inflight_base_directory);
    let Ok(entries) = fs::read_dir(&base) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            (name.len() == 64 && name.chars().all(|c| c.is_ascii_hexdigit())).then_some(name)
        })
        .collect()
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// A small in-memory port for callers and tests that do not use the disk.
#[derive(Default)]
pub struct SponsoredInflightMemory {
    pub records: Vec<SponsoredInflightRecord>,
    pub pid: i64,
    pub alive: Vec<i64>,
}

impl SponsoredInflightPort for SponsoredInflightMemory {
    fn list(&self) -> Vec<SponsoredInflightRecord> {
        self.records.clone()
    }

    fn put(&self, record: &SponsoredInflightRecord) {
        let _ = record;
    }

    fn remove(&self, run_id: &str) {
        let _ = run_id;
    }

    fn pid(&self) -> i64 {
        self.pid
    }

    fn is_alive(&self, pid: i64) -> bool {
        self.alive.contains(&pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(run_id: &str, pid: i64, started: i64) -> SponsoredInflightRecord {
        SponsoredInflightRecord {
            version: SPONSORED_INFLIGHT_VERSION,
            proposal_id: "p".into(),
            run_id: run_id.into(),
            run_token: "t".into(),
            pid,
            started_at_ms: started,
        }
    }

    #[test]
    fn record_parsing_is_tolerant() {
        let raw = json!({
            "version": 1,
            "proposalId": "p",
            "runId": "r",
            "runToken": "t",
            "pid": 42,
            "startedAtMs": 100
        })
        .to_string();
        let parsed = parse_sponsored_inflight_record(Some(&raw)).expect("record");
        assert_eq!(parsed.run_id, "r");
        assert_eq!(parsed.pid, 42);
        assert!(parse_sponsored_inflight_record(Some("{\"version\":2}")).is_none());
        assert!(parse_sponsored_inflight_record(None).is_none());
        assert!(parse_sponsored_inflight_record(Some("nope")).is_none());
    }

    #[test]
    fn orphan_report_uses_changed_receipts() {
        let edited = orphaned_sponsored_run_report("r", &|_| 2);
        assert_eq!(edited["state"], "failed");
        assert!(
            edited["failureReason"]
                .as_str()
                .expect("reason")
                .contains("/ads:undo")
        );
        assert!(
            edited["diagnosticReason"]
                .as_str()
                .expect("diag")
                .contains("partial changes")
        );
        let clean = orphaned_sponsored_run_report("r", &|_| 0);
        assert_eq!(clean["diagnosticReason"], SPONSORED_ORPHANED_RUN_DIAGNOSTIC);
    }

    #[test]
    fn sweep_skips_own_pid_alive_and_reported() {
        struct Port {
            records: std::cell::RefCell<Vec<SponsoredInflightRecord>>,
            alive: Vec<i64>,
            removed: std::cell::RefCell<Vec<String>>,
        }
        impl SponsoredInflightPort for Port {
            fn list(&self) -> Vec<SponsoredInflightRecord> {
                self.records.borrow().clone()
            }
            fn put(&self, _record: &SponsoredInflightRecord) {}
            fn remove(&self, run_id: &str) {
                self.removed.borrow_mut().push(run_id.to_string());
            }
            fn pid(&self) -> i64 {
                10
            }
            fn is_alive(&self, pid: i64) -> bool {
                self.alive.contains(&pid)
            }
        }
        let port = Port {
            records: std::cell::RefCell::new(vec![
                record("own", 10, 1_000),
                record("alive", 20, 1_000),
                record("reported", 30, 1_000),
                record("orphan", 40, 1_000),
                record("stale", 50, 0),
            ]),
            alive: vec![20],
            removed: std::cell::RefCell::new(Vec::new()),
        };
        let mut enqueued = Vec::new();
        let mut enqueue = |record: &SponsoredInflightRecord, update: &Value| {
            enqueued.push((record.run_id.clone(), update.clone()));
        };
        let has_report = |run_id: &str| run_id == "reported";
        let mut input = SweepSponsoredInflightInput {
            inflight: &port,
            changed_receipts: &|_| 0,
            has_outbox_report: &has_report,
            token_available: true,
            now: 1_000 + SPONSORED_RUN_TOKEN_TTL_MS as i64 + 1_000,
            enqueue: &mut enqueue,
        };
        // Move the orphan's start so it is inside the token TTL.
        port.records.borrow_mut()[3].started_at_ms =
            input.now - 1_000;
        let reported = sweep_sponsored_inflight_runs(&mut input);
        assert_eq!(reported, vec!["orphan".to_string()]);
        assert_eq!(enqueued.len(), 1);
        assert_eq!(port.removed.borrow().as_slice(), &["reported".to_string(), "orphan".to_string(), "stale".to_string()]);
    }
}
