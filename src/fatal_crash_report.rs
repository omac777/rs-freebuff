//! Fatal crash report persistence for the next launch.
//!
//! Port of `cli/src/utils/fatal-crash-report.ts`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::config_dir::try_get_config_dir;
use crate::project_files::get_config_dir;

const REPORT_FILE: &str = "last-fatal-crash.json";
const MAX_MESSAGE_CHARS: usize = 300;
const MAX_STACK_FRAMES: usize = 20;
const MAX_STACK_CHARS: usize = 4_000;
const MAX_REPORT_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FatalCrashReport {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_name: Option<String>,
    pub error_message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    pub crashed_version: String,
    pub platform: String,
    pub arch: String,
    pub uptime_seconds: i64,
    pub crashed_at: String,
    pub held_freebuff_session: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CrashErrorDetails {
    pub name: Option<String>,
    pub message: String,
    pub stack: Option<String>,
}

pub struct FatalCrashContext<'a> {
    pub held_freebuff_session: bool,
    pub version: Option<&'a str>,
    pub now_ms: Option<i64>,
    pub uptime_seconds: Option<i64>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn iso_from_ms(ms: i64) -> String {
    let Ok(now) = OffsetDateTime::from_unix_timestamp_nanos((ms as i128) * 1_000_000) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

fn node_platform() -> String {
    match std::env::consts::OS {
        "macos" => "darwin".to_string(),
        "windows" => "win32".to_string(),
        other => other.to_string(),
    }
}

fn node_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "x64".to_string(),
        "aarch64" => "arm64".to_string(),
        other => other.to_string(),
    }
}

fn process_uptime_seconds() -> i64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    start.elapsed().as_secs() as i64
}

pub fn build_fatal_crash_report(
    label: &str,
    error: &CrashErrorDetails,
    context: &FatalCrashContext<'_>,
) -> FatalCrashReport {
    let stack = error.stack.as_ref().map(|stack| {
        let text = stack
            .lines()
            .take(MAX_STACK_FRAMES + 1)
            .collect::<Vec<_>>()
            .join("\n");
        text.chars().take(MAX_STACK_CHARS).collect::<String>()
    });
    FatalCrashReport {
        label: label.to_string(),
        error_name: error.name.clone(),
        error_message: error
            .message
            .chars()
            .take(MAX_MESSAGE_CHARS)
            .collect(),
        stack,
        crashed_version: context
            .version
            .map(str::to_string)
            .or_else(|| {
                std::env::var("CODEBUFF_CLI_VERSION")
                    .ok()
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or_else(|| "dev".to_string()),
        platform: node_platform(),
        arch: node_arch(),
        uptime_seconds: context
            .uptime_seconds
            .unwrap_or_else(process_uptime_seconds),
        crashed_at: iso_from_ms(context.now_ms.unwrap_or_else(now_ms)),
        held_freebuff_session: context.held_freebuff_session,
    }
}

fn report_path(dir: &Path) -> PathBuf {
    dir.join(REPORT_FILE)
}

/// Write the crash report synchronously and owner-only; never panics.
pub fn record_fatal_crash_sync(
    label: &str,
    error: &CrashErrorDetails,
    context: &FatalCrashContext<'_>,
    dir: Option<&Path>,
) {
    let target = match dir {
        Some(dir) => dir.to_path_buf(),
        None => try_get_config_dir().unwrap_or_else(|_| get_config_dir()),
    };
    let _ = fs::create_dir_all(&target);
    let report = build_fatal_crash_report(label, error, context);
    let body = serde_json::to_string(&report).unwrap_or_default();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut file) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(report_path(&target))
        {
            let _ = file.write_all(body.as_bytes());
        }
    }
    #[cfg(not(unix))]
    {
        let _ = fs::write(report_path(&target), body);
    }
}

/// Read and delete the previous launch's crash report, if fresh enough.
pub fn take_previous_fatal_crash(
    dir: Option<&Path>,
    now: i64,
) -> Option<FatalCrashReport> {
    let target = match dir {
        Some(dir) => dir.to_path_buf(),
        None => try_get_config_dir().unwrap_or_else(|_| get_config_dir()),
    };
    let file = report_path(&target);
    let raw = fs::read_to_string(&file).ok()?;
    let _ = fs::remove_file(&file);
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let label = value.get("label")?.as_str()?;
    let error_message = value.get("errorMessage")?.as_str()?;
    if label.is_empty() && error_message.is_empty() {
        return None;
    }
    let crashed_at_text = value.get("crashedAt")?.as_str()?;
    let crashed_at =
        OffsetDateTime::parse(crashed_at_text, &time::format_description::well_known::Rfc3339)
            .ok()?;
    let crashed_at_ms: i64 =
        (crashed_at.unix_timestamp_nanos() / 1_000_000).try_into().ok()?;
    if now - crashed_at_ms > MAX_REPORT_AGE_MS {
        return None;
    }
    serde_json::from_value::<FatalCrashReport>(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_takes_fresh_report() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-crash-report-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let error = CrashErrorDetails {
            name: Some("Error".into()),
            message: "boom".into(),
            stack: Some("a\nb".into()),
        };
        let context = FatalCrashContext {
            held_freebuff_session: true,
            version: Some("1.2.3"),
            now_ms: Some(1_000_000),
            uptime_seconds: Some(12),
        };
        record_fatal_crash_sync("fatal", &error, &context, Some(&dir));
        let report = take_previous_fatal_crash(Some(&dir), 1_000_001).unwrap();
        assert_eq!(report.label, "fatal");
        assert_eq!(report.error_message, "boom");
        assert_eq!(report.crashed_version, "1.2.3");
        assert_eq!(report.uptime_seconds, 12);
        assert!(take_previous_fatal_crash(Some(&dir), 1_000_002).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
