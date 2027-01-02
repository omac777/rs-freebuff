//! The bench planner's types, limits and helpers.
//! Ported from `common/src/ads/agentic-bench-plan.ts`.
//! `plan_bench` is added when the bench-v2 pool and snapshots are ported.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agentic_ad_lab_bench_v2::{
    LAB_BENCH_V2, LAB_BENCH_V2_VERSION, LabBenchPin, LabBenchV2Entry,
    lab_bench_pin_spec,
};
use crate::agentic_bench_env::{
    BenchEnvironment, bench_default_environment, bench_environments,
};
use crate::agentic_bench_oracle::{
    BenchOracleVerdict, bench_expectation,
};
use crate::agentic_bench_v2_snapshot_data::bench_v2_snapshot;
use crate::sponsored_skill::{sha256_hex, sponsored_skill_key, sponsored_skill_sha256};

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
    #[serde(rename = "static")]
    pub static_cells: Vec<BenchCell>,
    pub live: Vec<BenchCell>,
    pub lab_batches: Vec<BenchLabBatchPlan>,
    pub desktop_shards: Vec<BenchDesktopShardPlan>,
    pub estimate: BenchEstimate,
}

struct PlannerContext<'a> {
    skill: &'a Value,
    verdicts: BTreeMap<String, BenchOracleVerdict>,
}

impl<'a> PlannerContext<'a> {
    fn label(
        &mut self,
        entry: &LabBenchV2Entry,
        os: &str,
        env: &BenchEnvironment,
    ) -> BenchOracleVerdict {
        let id = bench_cell_id(entry.key(), os, &env.key);
        if let Some(verdict) = self.verdicts.get(&id) {
            return verdict.clone();
        }
        let verdict = bench_expectation(
            self.skill,
            bench_v2_snapshot(entry.key()),
            os,
            env,
        );
        self.verdicts.insert(id, verdict.clone());
        verdict
    }
}

fn bench_to_cell(
    entry: &LabBenchV2Entry,
    os: &str,
    surface: &str,
    env_key: &str,
    verdict: &BenchOracleVerdict,
    attempts: u32,
) -> BenchCell {
    BenchCell {
        id: bench_cell_id(entry.key(), os, env_key),
        entry: entry.key().to_string(),
        os: os.to_string(),
        surface: surface.to_string(),
        env: env_key.to_string(),
        expected: verdict.expected.clone(),
        reason: verdict.reason.clone(),
        unverified: verdict.unverified.clone(),
        fidelity: verdict.fidelity.clone(),
        attempts,
    }
}

/// Round-robin over buckets so a pick of n spans stacks, not one bucket.
fn bench_stratified(
    skill_id: &str,
    entries: &[&LabBenchV2Entry],
    n: usize,
) -> Vec<LabBenchV2Entry> {
    let owned: Vec<LabBenchV2Entry> =
        entries.iter().map(|entry| **entry).collect();
    let mut buckets: Vec<(String, Vec<LabBenchV2Entry>)> = Vec::new();
    for entry in bench_by_hash(skill_id, "stratify", &owned, |entry| {
        entry.key().to_string()
    }) {
        let bucket = entry.bucket().to_string();
        match buckets.iter_mut().find(|(name, _)| name == &bucket) {
            Some((_, list)) => list.push(entry),
            None => buckets.push((bucket, vec![entry])),
        }
    }
    let bucket_names: Vec<String> =
        buckets.iter().map(|(name, _)| name.clone()).collect();
    let order = bench_by_hash(skill_id, "buckets", &bucket_names, Clone::clone);
    let mut out: Vec<LabBenchV2Entry> = Vec::new();
    loop {
        let any = order.iter().any(|bucket| {
            buckets
                .iter()
                .find(|(name, _)| name == bucket)
                .is_some_and(|(_, list)| !list.is_empty())
        });
        if out.len() >= n || !any {
            break;
        }
        for bucket in &order {
            if let Some((_, list)) =
                buckets.iter_mut().find(|(name, _)| name == bucket)
                && !list.is_empty()
            {
                let next = list.remove(0);
                if out.len() < n {
                    out.push(next);
                }
            }
        }
    }
    out
}

fn add_live_cell(
    context: &mut PlannerContext<'_>,
    live: &mut Vec<BenchCell>,
    entry: &LabBenchV2Entry,
    os: &str,
    env: &BenchEnvironment,
    attempts: u32,
) -> bool {
    let verdict = context.label(entry, os, env);
    if !verdict.applicable {
        return false;
    }
    let id = bench_cell_id(entry.key(), os, &env.key);
    if live.iter().any(|cell| cell.id == id) {
        return false;
    }
    live.push(bench_to_cell(
        entry,
        os,
        &env.surface,
        &env.key,
        &verdict,
        attempts,
    ));
    true
}

fn runs_on(
    context: &mut PlannerContext<'_>,
    entry: &LabBenchV2Entry,
    os: &str,
    env: &BenchEnvironment,
) -> bool {
    context.label(entry, os, env).expected == "should_run"
}

/// Which cells one bench run of a skill covers, and which run live.
pub fn plan_bench(
    skill: &Value,
    mode: &str,
    bump: Option<&str>,
    pool: Option<&[LabBenchV2Entry]>,
) -> BenchPlan {
    let bump = bump.unwrap_or("patch");
    let pool = pool.unwrap_or(LAB_BENCH_V2);
    let skill_id = skill
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut context = PlannerContext {
        skill,
        verdicts: BTreeMap::new(),
    };

    let mut static_cells: Vec<BenchCell> = Vec::new();
    for entry in pool {
        for os in BENCH_OSES {
            let surface = if os == "linux" { "lab" } else { "desktop" };
            let env = bench_default_environment(surface, os)
                .expect("default bench environment");
            let verdict = context.label(entry, os, env);
            static_cells.push(bench_to_cell(
                entry,
                os,
                "static",
                "default",
                &verdict,
                0,
            ));
        }
    }

    let live_tiers: &[&str] = if mode == "sweep" {
        &["core", "extended"]
    } else {
        &["core"]
    };
    let live_pool: Vec<&LabBenchV2Entry> = pool
        .iter()
        .filter(|entry| live_tiers.contains(&entry.tier()))
        .collect();
    let lab_pool: Vec<&LabBenchV2Entry> = live_pool
        .iter()
        .filter(|entry| entry.kind() == "github")
        .copied()
        .collect();
    let lab_default = bench_default_environment("lab", "linux")
        .expect("lab default environment");

    let mut lab_should_run: Vec<&LabBenchV2Entry> = Vec::new();
    for entry in &lab_pool {
        if runs_on(&mut context, entry, "linux", lab_default) {
            lab_should_run.push(entry);
        }
    }

    let mut live: Vec<BenchCell> = Vec::new();
    if mode == "smoke" {
        for entry in bench_stratified(
            skill_id,
            &lab_should_run,
            BENCH_SMOKE_LAB_REPOSITORIES,
        ) {
            add_live_cell(&mut context, &mut live, &entry, "linux", lab_default, 1);
        }
    } else {
        let attempts = if mode == "full" {
            BENCH_FULL_ATTEMPTS
        } else {
            1
        };
        for entry in &lab_should_run {
            add_live_cell(&mut context, &mut live, entry, "linux", lab_default, attempts);
        }
    }

    // Lab environment cases, sampled where the skill runs.
    let lab_envs: Vec<&BenchEnvironment> = bench_environments()
        .iter()
        .filter(|env| {
            env.surface == "lab"
                && env.key != lab_default.key
                && (mode != "smoke" || env.tier == "smoke")
        })
        .collect();
    let per_env = if mode == "smoke" {
        1
    } else {
        BENCH_FULL_ENVIRONMENT_CELLS
    };
    for env in lab_envs {
        let mut picked = 0usize;
        for entry in bench_by_hash(skill_id, &env.key, &lab_should_run, |entry| {
            entry.key().to_string()
        }) {
            if picked >= per_env {
                break;
            }
            if add_live_cell(&mut context, &mut live, entry, "linux", env, 1) {
                picked += 1;
            }
        }
    }

    // Live refusals: the skill must stop itself on a repository it does not fit.
    if mode != "smoke" {
        let mut refusing: Vec<&LabBenchV2Entry> = Vec::new();
        for entry in &lab_pool {
            if context.label(entry, "linux", lab_default).expected == "should_refuse"
            {
                refusing.push(entry);
            }
        }
        let chosen = bench_by_hash(skill_id, "refuse", &refusing, |entry| {
            entry.key().to_string()
        });
        for entry in chosen.iter().take(BENCH_FULL_REFUSAL_CELLS) {
            add_live_cell(&mut context, &mut live, entry, "linux", lab_default, 1);
        }
    }

    // Desktop shards.
    let surfaces = bench_surfaces(mode, bump);
    for os in BENCH_OSES {
        if !surfaces.contains(&format!("desktop-{os}")) {
            continue;
        }
        let envs: Vec<&BenchEnvironment> = bench_environments()
            .iter()
            .filter(|env| env.surface == "desktop" && env.os == os)
            .collect();
        let base = bench_default_environment("desktop", os)
            .expect("desktop default environment");
        let mut should_run: Vec<&LabBenchV2Entry> = Vec::new();
        for entry in &live_pool {
            if runs_on(&mut context, entry, os, base) {
                should_run.push(entry);
            }
        }
        for entry in bench_stratified(skill_id, &should_run, bench_desktop_default(os)) {
            add_live_cell(&mut context, &mut live, &entry, os, base, 1);
        }
        for env in envs.into_iter().filter(|env| env.key != base.key) {
            let mut picked = 0usize;
            for entry in bench_by_hash(skill_id, &env.key, &should_run, |entry| {
                entry.key().to_string()
            }) {
                if picked >= bench_desktop_per_environment(os) {
                    break;
                }
                if add_live_cell(&mut context, &mut live, entry, os, env, 1) {
                    picked += 1;
                }
            }
        }
    }

    // Lab batches: one per environment, split to the Lab's caps.
    let mut lab_batches: Vec<BenchLabBatchPlan> = Vec::new();
    let mut by_env: Vec<(String, Vec<&BenchCell>)> = Vec::new();
    for cell in live.iter().filter(|cell| cell.surface == "lab") {
        match by_env.iter_mut().find(|(key, _)| key == &cell.env) {
            Some((_, cells)) => cells.push(cell),
            None => by_env.push((cell.env.clone(), vec![cell])),
        }
    }
    let chunk_size = crate::agentic_ad_lab_batch::LAB_BATCH_MAX_REPOSITORIES
        .min(crate::agentic_ad_lab_batch::LAB_BATCH_MAX_RUNS);
    for (env_key, cells) in &by_env {
        let env = bench_environments()
            .iter()
            .find(|env| env.key == *env_key)
            .expect("lab environment");
        let lab_environment = env.lab.clone().expect("lab environment key");
        for chunk in cells.chunks(chunk_size) {
            let mut repositories: Vec<String> = Vec::new();
            for cell in chunk {
                let entry = pool
                    .iter()
                    .find(|entry| entry.key() == cell.entry)
                    .expect("pool entry");
                let LabBenchV2Entry::Github(repo) = entry else {
                    panic!("{} is not on GitHub.", cell.entry);
                };
                let pin = LabBenchPin {
                    full_name: repo.full_name,
                    commit: repo.commit,
                    formerly: repo.formerly,
                };
                repositories.push(lab_bench_pin_spec(&pin));
            }
            lab_batches.push(BenchLabBatchPlan {
                environment: lab_environment.clone(),
                repositories,
                cells: chunk.iter().map(|cell| cell.id.clone()).collect(),
            });
        }
    }

    let mut desktop_shards: Vec<BenchDesktopShardPlan> = Vec::new();
    for cell in live.iter().filter(|cell| cell.surface == "desktop") {
        let shard = desktop_shards.iter_mut().find(|shard| {
            shard.os == cell.os
                && shard.env == cell.env
                && shard.entries.len() < BENCH_DESKTOP_SHARD_ENTRIES
        });
        match shard {
            Some(shard) => {
                shard.entries.push(cell.entry.clone());
                shard.cells.push(cell.id.clone());
            }
            None => desktop_shards.push(BenchDesktopShardPlan {
                os: cell.os.clone(),
                env: cell.env.clone(),
                entries: vec![cell.entry.clone()],
                cells: vec![cell.id.clone()],
            }),
        }
    }

    let lab_runs: usize = live
        .iter()
        .filter(|cell| cell.surface == "lab")
        .map(|cell| cell.attempts as usize)
        .sum();
    let desktop_runs = BenchDesktopRuns {
        linux: live
            .iter()
            .filter(|cell| cell.surface == "desktop" && cell.os == "linux")
            .count(),
        win32: live
            .iter()
            .filter(|cell| cell.surface == "desktop" && cell.os == "win32")
            .count(),
        darwin: live
            .iter()
            .filter(|cell| cell.surface == "desktop" && cell.os == "darwin")
            .count(),
    };
    let github_minutes_linux_equivalent = BENCH_OSES
        .iter()
        .map(|os| {
            let runs = match *os {
                "win32" => desktop_runs.win32,
                "darwin" => desktop_runs.darwin,
                _ => desktop_runs.linux,
            };
            runs * BENCH_DESKTOP_RUN_MINUTES * bench_github_minute_multiplier(os)
        })
        .sum::<usize>();
    let lab_wall_minutes =
        lab_runs.div_ceil(BENCH_LAB_CONCURRENT_RUNS) * BENCH_LAB_RUN_MINUTES;
    let desktop_wall_minutes = desktop_shards
        .iter()
        .map(|shard| shard.entries.len() * BENCH_DESKTOP_RUN_MINUTES)
        .max()
        .unwrap_or(0);
    BenchPlan {
        bench_version: LAB_BENCH_V2_VERSION.to_string(),
        mode: mode.to_string(),
        bump: bump.to_string(),
        skill: sponsored_skill_key(skill),
        skill_sha256: sponsored_skill_sha256(skill),
        static_cells,
        live,
        lab_batches,
        desktop_shards,
        estimate: BenchEstimate {
            lab_runs,
            desktop_runs,
            lab_wall_minutes,
            desktop_wall_minutes,
            github_minutes_linux_equivalent,
        },
    }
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
    fn smoke_plan_covers_the_pool_on_three_oses() {
        let skill = serde_json::json!({
            "id": "demo",
            "version": "1.0.0",
            "requirements": {"os": ["linux", "win32", "darwin"], "runtimes": [{"name": "node"}]},
            "packages": [],
            "tools": [],
            "steps": []
        });
        let plan = plan_bench(&skill, "smoke", None, None);
        assert_eq!(plan.bench_version, "bench-v2");
        assert_eq!(plan.mode, "smoke");
        assert_eq!(plan.bump, "patch");
        assert_eq!(plan.static_cells.len(), LAB_BENCH_V2.len() * BENCH_OSES.len());
        assert!(plan.estimate.lab_runs <= 12);
        assert!(plan.desktop_shards.is_empty());
        assert!(plan
            .lab_batches
            .iter()
            .all(|batch| batch.cells.len() <= 30));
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
