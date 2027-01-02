//! The bench planner's types, limits and helpers.
//! Ported from `common/src/ads/agentic-bench-plan.ts`.
//! `plan_bench` is added when the bench-v2 pool and snapshots are ported.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::sponsored_skill::sha256_hex;

pub const BENCH_OSES: [&str; 3] = ["linux", "win32", "darwin"];

/// Planner constants: tunables, not env vars.
pub const BENCH_SMOKE_LAB_REPOSITORIES: usize = 10;
/// Live attempts of a full-mode Lab `should_run` cell; a pass stops early.
pub const BENCH_FULL_ATTEMPTS: u32 = 3;
pub const BENCH_FULL_ENVIRONMENT_CELLS: usize = 2;
pub const BENCH_FULL_REFUSAL_CELLS: usize = 3;
pub const BENCH_DESKTOP_DEFAULTS: [(&str, usize, usize); 3] = [
    ("linux", 8, 1),
    ("win32", 12, 1),
    ("darwin", 2, 1),
];
/// Desktop runs per shard (one GitHub job).
pub const BENCH_DESKTOP_SHARD_ENTRIES: usize = 4;
/// Lab chats at once: 3 batches × 3 chats each.
pub const BENCH_LAB_CONCURRENT_RUNS: usize = 9;
pub const BENCH_LAB_RUN_MINUTES: usize = 15;
pub const BENCH_DESKTOP_RUN_MINUTES: usize = 30;

pub fn bench_github_minute_multiplier(os: &str) -> usize {
    match os {
        "win32" => 2,
        "darwin" => 10,
        _ => 1,
    }
}

pub fn bench_desktop_default(os: &str) -> usize {
    BENCH_DESKTOP_DEFAULTS
        .iter()
        .find(|(key, _, _)| *key == os)
        .map(|(_, default, _)| *default)
        .unwrap_or(0)
}

pub fn bench_desktop_per_environment(os: &str) -> usize {
    BENCH_DESKTOP_DEFAULTS
        .iter()
        .find(|(key, _, _)| *key == os)
        .map(|(_, _, per_environment)| *per_environment)
        .unwrap_or(0)
}

/// The cell id: `<entry>|<os>|<env>`, the same across versions and receipts.
pub fn bench_cell_id(entry: &str, os: &str, env: &str) -> String {
    format!("{entry}|{os}|{env}")
}

/// The surfaces a mode and bump require (patch → Lab + Windows; others all).
pub fn bench_surfaces(mode: &str, bump: &str) -> Vec<String> {
    if mode == "smoke" {
        return vec!["lab".to_string()];
    }
    let mut surfaces = vec![
        "lab".to_string(),
        "desktop-linux".to_string(),
        "desktop-win32".to_string(),
    ];
    if bump != "patch" {
        surfaces.push("desktop-darwin".to_string());
    }
    surfaces
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchCell {
    /// `<entry>|<os>|<env>`: the same cell across versions and receipts.
    pub id: String,
    pub entry: String,
    pub os: String,
    /// `lab`, `desktop` or `static`.
    pub surface: String,
    pub env: String,
    pub expected: String,
    pub reason: String,
    pub unverified: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fidelity: Option<String>,
    /// Live attempts planned; 0 for a static-only cell.
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchLabBatchPlan {
    pub environment: String,
    /// `owner/name@<commit>`, as the skill-bench route takes them.
    pub repositories: Vec<String>,
    pub cells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchDesktopShardPlan {
    pub os: String,
    pub env: String,
    /// Pool keys: `owner/name` (cloned at its pin) or `fixture/<name>`.
    pub entries: Vec<String>,
    pub cells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchDesktopRuns {
    pub linux: usize,
    pub win32: usize,
    pub darwin: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchEstimate {
    pub lab_runs: usize,
    pub desktop_runs: BenchDesktopRuns,
    pub lab_wall_minutes: usize,
    pub desktop_wall_minutes: usize,
    pub github_minutes_linux_equivalent: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchPlan {
    pub bench_version: String,
    pub mode: String,
    pub bump: String,
    pub skill: String,
    pub skill_sha256: String,
    /// Every pool entry × OS, default environment, labelled by the oracle.
    pub static_cells: Vec<BenchCell>,
    pub live: Vec<BenchCell>,
    pub lab_batches: Vec<BenchLabBatchPlan>,
    pub desktop_shards: Vec<BenchDesktopShardPlan>,
    pub estimate: BenchEstimate,
}

/// The static labels' fingerprint, which a receipt records and CI recomputes.
pub fn bench_labels_sha256(cells: &[BenchCell]) -> String {
    let mut sorted: Vec<&BenchCell> = cells.iter().collect();
    sorted.sort_by(|left, right| left.id.cmp(&right.id));
    let joined: Vec<String> = sorted
        .iter()
        .map(|cell| format!("{}={}", cell.id, cell.expected))
        .collect();
    sha256_hex(&joined.join("\n"))
}

/// Deterministic pick order: by hash of the skill id (not version) and key.
pub fn bench_by_hash<T, F: Fn(&T) -> String>(
    skill_id: &str,
    salt: &str,
    items: &[T],
    key: F,
) -> Vec<T>
where
    T: Clone,
{
    let mut indexed: Vec<(String, usize, T)> = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            (
                sha256_hex(&format!("{skill_id}|{salt}|{}", key(item))),
                index,
                item.clone(),
            )
        })
        .collect();
    indexed.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    indexed.into_iter().map(|(_, _, item)| item).collect()
}

/// A JSON-safe sorted list of strings helper used by receipts.
pub fn sorted_unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let set: BTreeSet<String> = values.into_iter().collect();
    set.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_follow_mode_and_bump() {
        assert_eq!(bench_surfaces("smoke", "patch"), vec!["lab"]);
        assert_eq!(
            bench_surfaces("full", "patch"),
            vec!["lab", "desktop-linux", "desktop-win32"]
        );
        assert_eq!(
            bench_surfaces("full", "major"),
            vec!["lab", "desktop-linux", "desktop-win32", "desktop-darwin"]
        );
    }

    #[test]
    fn labels_hash_sorts_by_id() {
        let cell = |id: &str, expected: &str| BenchCell {
            id: id.to_string(),
            entry: "e".to_string(),
            os: "linux".to_string(),
            surface: "static".to_string(),
            env: "default".to_string(),
            expected: expected.to_string(),
            reason: String::new(),
            unverified: Vec::new(),
            fidelity: None,
            attempts: 0,
        };
        let cells = vec![cell("b", "should_run"), cell("a", "should_refuse")];
        let expected_hash = sha256_hex("a=should_refuse\nb=should_run");
        assert_eq!(bench_labels_sha256(&cells), expected_hash);
        assert_eq!(bench_cell_id("e", "linux", "default"), "e|linux|default");
    }

    #[test]
    fn by_hash_is_stable_by_skill_and_key() {
        let items = vec![
            "alpha".to_string(),
            "beta".to_string(),
            "gamma".to_string(),
        ];
        let first = bench_by_hash("skill-a", "salt", &items, Clone::clone);
        let second = bench_by_hash("skill-a", "salt", &items, Clone::clone);
        assert_eq!(first, second);
        let mut sorted = first.clone();
        sorted.sort();
        let mut original = items.clone();
        original.sort();
        assert_eq!(sorted, original);
    }
}
