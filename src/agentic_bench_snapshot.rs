//! The static oracle's view of a bench entry.
//! Ported from `common/src/ads/agentic-bench-snapshot.ts`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BenchSnapshot {
    /// Every fit file at the pin is in `files` (none cut by the cap).
    pub complete: bool,
    /// Repo-relative path to text. `None`: the file is there but its text is
    /// not kept (lockfiles).
    pub files: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BenchSnapshots {
    pub version: String,
    pub entries: BTreeMap<String, BenchSnapshot>,
}

pub const BENCH_SNAPSHOT_MAX_PATHS: usize = 400;
pub const BENCH_SNAPSHOT_FILE_BYTES: usize = 64 * 1024;

fn windows_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            other => out.push(other),
        }
    }
    out
}

/// A snapshot's text as a Windows checkout (`core.autocrlf=true`) holds it.
pub fn bench_snapshot_for_os(snapshot: &BenchSnapshot, os: &str) -> BenchSnapshot {
    if os != "win32" {
        return snapshot.clone();
    }
    BenchSnapshot {
        complete: snapshot.complete,
        files: snapshot
            .files
            .iter()
            .map(|(path, text)| {
                (
                    path.clone(),
                    text.as_deref().map(windows_newlines),
                )
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_os_rewrites_newlines_and_keeps_none() {
        let mut files = BTreeMap::new();
        files.insert("a.ts".to_string(), Some("line1\nline2\r\n".to_string()));
        files.insert("lock.json".to_string(), None);
        let snapshot = BenchSnapshot {
            complete: true,
            files,
        };
        assert_eq!(bench_snapshot_for_os(&snapshot, "linux"), snapshot);
        let windows = bench_snapshot_for_os(&snapshot, "win32");
        assert_eq!(
            windows.files.get("a.ts").cloned().flatten(),
            Some("line1\r\nline2\r\n".to_string())
        );
        assert_eq!(windows.files.get("lock.json"), Some(&None));
    }
}
