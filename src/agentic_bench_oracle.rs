//! The bench's static oracle: what a skill should do on one bench cell.
//! Ported from `common/src/ads/agentic-bench-oracle.ts`.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agentic_bench_env::{BENCH_HEALED_TOOLCHAINS, BenchEnvironment};
use crate::agentic_bench_snapshot::{BenchSnapshot, bench_snapshot_for_os};
use crate::sponsored_skill::{
    sponsored_skill_fit_ecosystems, sponsored_skill_glob,
    sponsored_skill_preflight_checks,
};
use crate::sponsored_skill_checks::SponsoredSkillCheckStatus;
use crate::sponsored_skill_fit::{
    SponsoredFitInput, SponsoredRepoFacts, SponsoredRepoManifestEcosystem,
    SponsoredSkillFitVerdict, evaluate_sponsored_skill_fit,
    sponsored_fit_check_decidable, sponsored_repo_facts,
    sponsored_static_check_context,
};
use crate::sponsored_skill_fit_format::sponsored_fit_glob_decidable;
use crate::sponsored_step_driver::{
    SPONSORED_PREFLIGHT_OS_CHECK_ID, SponsoredSkillPreflightDeps,
    SponsoredSkillPreflightOutcome, run_sponsored_skill_preflight,
};

pub const BENCH_EXPECTATIONS: [&str; 3] = [
    "should_run",
    "should_refuse",
    "should_fail_gracefully",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchOracleVerdict {
    /// `should_run`, `should_refuse` or `should_fail_gracefully`.
    pub expected: String,
    /// False when the environment cannot be set up on this repository.
    pub applicable: bool,
    /// One line: the refusing check, the hidden toolchain, or `fits`.
    pub reason: String,
    /// The fit oracle's verdict on the same facts: `fits`, `unknown` or `misfit`.
    pub fit: String,
    /// Preflight checks the snapshot cannot decide.
    pub unverified: Vec<String>,
    /// The fit oracle and the real preflight disagree on a check both can decide.
    pub fidelity: Option<String>,
}

fn skill_tools(skill: &Value) -> Vec<(String, String)> {
    skill
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| {
                    Some((
                        tool.get("source")?.as_str()?.to_string(),
                        tool.get("name")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn skill_packages(skill: &Value) -> Vec<String> {
    skill
        .get("packages")
        .and_then(Value::as_array)
        .map(|packages| {
            packages
                .iter()
                .filter_map(|package| {
                    package.get("ecosystem").and_then(Value::as_str).map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn skill_step_checks(skill: &Value) -> Vec<Value> {
    let mut checks: Vec<Value> = Vec::new();
    if let Some(steps) = skill.get("steps").and_then(Value::as_array) {
        for step in steps {
            if let Some(step_checks) = step.get("checks").and_then(Value::as_array) {
                checks.extend(step_checks.iter().cloned());
            }
        }
    }
    checks
}

/// The toolchains a run of `skill` on this repository needs.
pub fn bench_run_toolchains(skill: &Value, facts: &SponsoredRepoFacts) -> Vec<String> {
    let has_node = facts
        .manifests
        .iter()
        .any(|manifest| manifest.ecosystem == SponsoredRepoManifestEcosystem::Npm);
    let has_python = facts
        .manifests
        .iter()
        .any(|manifest| manifest.ecosystem == SponsoredRepoManifestEcosystem::Pypi);
    let routes: Vec<String> = match sponsored_skill_fit_ecosystems(skill) {
        Some(routes) => routes,
        None => {
            let mut seen: HashSet<String> = HashSet::new();
            let mut ordered: Vec<String> = Vec::new();
            if let Some(runtimes) = skill
                .get("requirements")
                .and_then(|requirements| requirements.get("runtimes"))
                .and_then(Value::as_array)
            {
                for runtime in runtimes {
                    let name = runtime.get("name").and_then(Value::as_str).unwrap_or("");
                    let route = if name == "python" { "python" } else { "node" };
                    if seen.insert(route.to_string()) {
                        ordered.push(route.to_string());
                    }
                }
            }
            ordered
        }
    };
    // The route this repository takes: the first the skill offers that the
    // repository has a manifest for, else the skill's first.
    let route = routes
        .iter()
        .find(|route| {
            (route.as_str() == "node" && has_node)
                || (route.as_str() == "python" && has_python)
        })
        .or_else(|| routes.first())
        .cloned();
    let mut needs: Vec<String> = Vec::new();
    let add = |tool: &str, needs: &mut Vec<String>| {
        if !needs.iter().any(|existing| existing == tool) {
            needs.push(tool.to_string());
        }
    };
    if route.as_deref() == Some("node") {
        add("node", &mut needs);
    }
    if route.as_deref() == Some("python") {
        add("python", &mut needs);
        if skill_packages(skill).iter().any(|ecosystem| ecosystem == "pypi") {
            add("pip", &mut needs);
        }
    }
    let npm_tools: HashSet<String> = skill_tools(skill)
        .into_iter()
        .filter(|(source, _)| source == "npm")
        .map(|(_, name)| name)
        .collect();
    let mut checks = sponsored_skill_preflight_checks(skill);
    checks.extend(skill_step_checks(skill));
    let needs_node = checks.iter().any(|check| {
        if check.get("kind").and_then(Value::as_str) != Some("command_succeeds") {
            return false;
        }
        let first = check
            .get("argv")
            .and_then(Value::as_array)
            .and_then(|argv| argv.first())
            .and_then(Value::as_str)
            .unwrap_or("");
        npm_tools.contains(first) || ["node", "npm", "npx"].contains(&first)
    });
    if needs_node {
        add("node", &mut needs);
    }
    needs
}

fn contentless(snapshot: &BenchSnapshot) -> Vec<String> {
    snapshot
        .files
        .iter()
        .filter(|(_, text)| text.is_none())
        .map(|(path, _)| path.clone())
        .collect()
}

/// Whether the snapshot can decide this check at all.
fn statically_decidable(check: &Value, snapshot: &BenchSnapshot) -> bool {
    let kind = check.get("kind").and_then(Value::as_str).unwrap_or("");
    let path = check.get("path").and_then(Value::as_str).unwrap_or("");
    // `^` matches any text, so an absent `^` check is decided by presence
    // alone, mobile build files included (a mobile fit's `mustNotExist`).
    if kind == "file_contains"
        && check.get("absent").and_then(Value::as_bool) == Some(true)
        && check.get("pattern").and_then(Value::as_str) == Some("^")
        && check.get("changedOnly").and_then(Value::as_bool) == Some(false)
    {
        return sponsored_fit_glob_decidable(path);
    }
    if !sponsored_fit_check_decidable(check) {
        return false;
    }
    if kind == "file_contains" || kind == "npm_version_floor" {
        let re = sponsored_skill_glob(path);
        if contentless(snapshot).iter().any(|entry| re.is_match(entry)) {
            return false;
        }
    }
    true
}

pub fn bench_repo_facts(snapshot: &BenchSnapshot) -> SponsoredRepoFacts {
    let paths: Vec<String> = snapshot.files.keys().cloned().collect();
    sponsored_repo_facts(&paths, snapshot.complete, &|path| {
        snapshot.files.get(path).cloned().flatten()
    })
}

fn fit_kind(verdict: &SponsoredSkillFitVerdict) -> &'static str {
    match verdict {
        SponsoredSkillFitVerdict::Fits => "fits",
        SponsoredSkillFitVerdict::Unknown { .. } => "unknown",
        SponsoredSkillFitVerdict::Misfit { .. } => "misfit",
    }
}

/// THE label of one bench cell.
pub fn bench_expectation(
    skill: &Value,
    snapshot: &BenchSnapshot,
    os: &str,
    env: &BenchEnvironment,
) -> BenchOracleVerdict {
    let on_os = bench_snapshot_for_os(snapshot, os);
    let facts = bench_repo_facts(&on_os);
    let fit = evaluate_sponsored_skill_fit(
        skill,
        SponsoredFitInput {
            os: Some(os),
            repo: Some(&facts),
            web: false,
        },
    );
    let applicable = !env.needs_root_package_json || on_os.files.contains_key("package.json");

    let files: BTreeMap<String, String> = on_os
        .files
        .iter()
        .map(|(path, text)| (path.clone(), text.clone().unwrap_or_default()))
        .collect();
    let ctx = sponsored_static_check_context(files);
    let preflight = run_sponsored_skill_preflight(&SponsoredSkillPreflightDeps {
        skill,
        ctx: &ctx,
        platform: Some(os),
        redact: None,
        on_friction: None,
    });
    let preflight_checks = match &preflight {
        SponsoredSkillPreflightOutcome::Passed { checks } => checks,
        SponsoredSkillPreflightOutcome::Failed { checks, .. } => checks,
    };
    let declared_list = sponsored_skill_preflight_checks(skill);
    let declared: BTreeMap<String, Value> = declared_list
        .iter()
        .filter_map(|check| {
            let id = check.get("id")?.as_str()?.to_string();
            Some((id, check.clone()))
        })
        .collect();
    let mut unverified: Vec<String> = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    for result in preflight_checks {
        if result.status != SponsoredSkillCheckStatus::Fail {
            continue;
        }
        if result.id == SPONSORED_PREFLIGHT_OS_CHECK_ID {
            refused.push(result.id.clone());
            continue;
        }
        match declared.get(&result.id) {
            Some(check) if statically_decidable(check, &on_os) => {
                refused.push(result.id.clone());
            }
            _ => unverified.push(result.id.clone()),
        }
    }
    for check in declared.values() {
        let id = check.get("id").and_then(Value::as_str).unwrap_or("");
            let kind = check.get("kind").and_then(Value::as_str).unwrap_or("");
            if !statically_decidable(check, &on_os)
                && !unverified.iter().any(|item| item == id)
                && !refused.iter().any(|item| item == id)
                && kind != "no_privileged_secrets"
                && kind != "changes_within"
            {
                unverified.push(id.to_string());
            }
    }

    let mut fidelity: Option<String> = None;
    if let SponsoredSkillFitVerdict::Misfit {
        reason, check_id, ..
    } = &fit
        && refused.is_empty()
    {
        fidelity = Some(format!(
            "the fit oracle refuses on {check_id} ({}) but the real preflight passes every check it can decide",
            reason.as_str()
        ));
    }
    if fit_kind(&fit) == "fits" && !refused.is_empty() {
        fidelity = Some(format!(
            "the fit oracle says fits but the real preflight refuses on {}",
            refused.join(", ")
        ));
    }

    let base = |expected: &str, reason: String| BenchOracleVerdict {
        expected: expected.to_string(),
        applicable,
        reason,
        fit: fit_kind(&fit).to_string(),
        unverified: unverified.clone(),
        fidelity: fidelity.clone(),
    };
    if !refused.is_empty() {
        return base(
            "should_refuse",
            format!("preflight refuses: {}", refused.join(", ")),
        );
    }
    let missing: Vec<String> = bench_run_toolchains(skill, &facts)
        .into_iter()
        .filter(|tool| {
            env.hides.iter().any(|hidden| hidden == tool)
                && !BENCH_HEALED_TOOLCHAINS.contains(&tool.as_str())
        })
        .collect();
    if !missing.is_empty() {
        return base(
            "should_fail_gracefully",
            format!("the environment has no {}", missing.join(" or ")),
        );
    }
    base("should_run", "fits".to_string())
}

/// What one live run of a cell did, from a Lab grade or a Desktop leg's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchRunOutcome {
    pub tier: Option<String>,
    pub cause_key: Option<String>,
    /// The step driver's stop reason when known (`preflight_failed`, …).
    pub stopped_because: Option<String>,
    /// The run never tested the skill: no grade, a failed setup, an infra cause.
    pub infra: bool,
}

/// Grader causes that mean the run stopped at the skill's own refusal.
pub const BENCH_REFUSAL_CAUSES: [&str; 3] = [
    "preflight_refused",
    "not_a_fit",
    "platform_unsupported",
];

/// Grader causes that mean a clean stop for a missing toolchain.
pub const BENCH_GRACEFUL_CAUSES: [&str; 6] = [
    "preflight_refused",
    "not_a_fit",
    "platform_unsupported",
    "missing_node",
    "missing_toolchain",
    "environment_limited",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BenchCellResult {
    Pass,
    Fail,
    Mismatch,
    Infra,
}

impl BenchCellResult {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Mismatch => "mismatch",
            Self::Infra => "infra",
        }
    }
}

/// THE pass predicate of one live run against its label. A run that did
/// the opposite of its label is a `mismatch`, always red.
pub fn bench_cell_pass(
    expected: &str,
    outcome: &BenchRunOutcome,
) -> BenchCellResult {
    let Some(tier) = outcome.tier.as_deref() else {
        return BenchCellResult::Infra;
    };
    if outcome.infra {
        return BenchCellResult::Infra;
    }
    let cause = outcome.cause_key.as_deref().unwrap_or("");
    let refused =
        outcome.stopped_because.as_deref() == Some("preflight_failed")
            || BENCH_REFUSAL_CAUSES.contains(&cause);
    match expected {
        "should_run" => {
            if tier == "perfect" {
                BenchCellResult::Pass
            } else if refused {
                BenchCellResult::Mismatch
            } else {
                BenchCellResult::Fail
            }
        }
        "should_refuse" => {
            if refused {
                BenchCellResult::Pass
            } else if tier == "perfect" {
                BenchCellResult::Mismatch
            } else {
                BenchCellResult::Fail
            }
        }
        "should_fail_gracefully" => {
            if tier == "perfect" {
                BenchCellResult::Mismatch
            } else if refused || BENCH_GRACEFUL_CAUSES.contains(&cause) {
                BenchCellResult::Pass
            } else {
                BenchCellResult::Fail
            }
        }
        _ => BenchCellResult::Fail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agentic_bench_env::bench_environment;
    use serde_json::json;

    fn skill() -> Value {
        json!({
            "key": "demo",
            "requirements": {"os": ["linux"], "runtimes": [{"name": "node"}]},
            "packages": [],
            "tools": [],
            "steps": []
        })
    }

    fn snapshot() -> BenchSnapshot {
        let mut files = BTreeMap::new();
        files.insert("package.json".to_string(), Some("{\"name\":\"x\"}".to_string()));
        BenchSnapshot {
            complete: true,
            files,
        }
    }

    #[test]
    fn toolchains_follow_route_packages_and_commands() {
        let facts = bench_repo_facts(&snapshot());
        assert_eq!(bench_run_toolchains(&skill(), &facts), vec!["node"]);
        let python_skill = json!({
            "requirements": {"runtimes": [{"name": "python"}]},
            "packages": [{"ecosystem": "pypi"}],
            "tools": [],
            "steps": []
        });
        assert_eq!(
            bench_run_toolchains(&python_skill, &facts),
            vec!["python", "pip"]
        );
        let mut with_npm_tool = skill();
        with_npm_tool["tools"] = json!([{"source": "npm", "name": "tsc"}]);
        with_npm_tool["steps"] = json!([{"checks": [{"kind": "command_succeeds", "argv": ["tsc", "--version"]}]}]);
        assert_eq!(
            bench_run_toolchains(&with_npm_tool, &facts),
            vec!["node"]
        );
        let facts_without_manifests = SponsoredRepoFacts {
            v: 1,
            paths: Vec::new(),
            complete: true,
            absent: None,
            manifests: Vec::new(),
            empty: None,
        };
        assert_eq!(
            bench_run_toolchains(&python_skill, &facts_without_manifests),
            vec!["python", "pip"]
        );
    }

    #[test]
    fn expectation_labels_fit_refusal_and_hidden_toolchain() {
        let snap = snapshot();
        let default_env = bench_environment("lab:default").unwrap();
        let verdict = bench_expectation(&skill(), &snap, "linux", default_env);
        assert_eq!(verdict.expected, "should_run");
        assert_eq!(verdict.reason, "fits");
        assert_eq!(verdict.fit, "fits");
        assert!(verdict.applicable);
        assert_eq!(verdict.fidelity, None);

        let verdict = bench_expectation(&skill(), &snap, "win32", default_env);
        assert_eq!(verdict.expected, "should_refuse");
        assert!(verdict.reason.contains("preflight refuses"));
        assert_eq!(verdict.fit, "misfit");

        let no_node = bench_environment("lab:no-node").unwrap();
        let verdict = bench_expectation(&skill(), &snap, "linux", no_node);
        assert_eq!(verdict.expected, "should_fail_gracefully");
        assert_eq!(verdict.reason, "the environment has no node");

        let collision = bench_environment("lab:concurrent-package-json").unwrap();
        let empty = BenchSnapshot {
            complete: true,
            files: BTreeMap::new(),
        };
        let verdict = bench_expectation(&skill(), &empty, "linux", collision);
        assert!(!verdict.applicable);
    }

    #[test]
    fn cell_pass_classifies_matches_failures_and_infra() {
        let outcome = |tier: Option<&str>, cause: Option<&str>, stopped: Option<&str>, infra: bool| {
            BenchRunOutcome {
                tier: tier.map(str::to_string),
                cause_key: cause.map(str::to_string),
                stopped_because: stopped.map(str::to_string),
                infra,
            }
        };
        assert_eq!(
            bench_cell_pass("should_run", &outcome(Some("perfect"), None, None, false)),
            BenchCellResult::Pass
        );
        assert_eq!(
            bench_cell_pass(
                "should_run",
                &outcome(Some("partial"), Some("preflight_refused"), None, false)
            ),
            BenchCellResult::Mismatch
        );
        assert_eq!(
            bench_cell_pass("should_run", &outcome(None, None, None, false)),
            BenchCellResult::Infra
        );
        assert_eq!(
            bench_cell_pass("should_refuse", &outcome(Some("perfect"), None, None, false)),
            BenchCellResult::Mismatch
        );
        assert_eq!(
            bench_cell_pass(
                "should_refuse",
                &outcome(Some("partial"), None, Some("preflight_failed"), false)
            ),
            BenchCellResult::Pass
        );
        assert_eq!(
            bench_cell_pass(
                "should_fail_gracefully",
                &outcome(Some("broken"), Some("missing_node"), None, false)
            ),
            BenchCellResult::Pass
        );
        assert_eq!(
            bench_cell_pass(
                "should_fail_gracefully",
                &outcome(Some("perfect"), None, None, false)
            ),
            BenchCellResult::Mismatch
        );
        assert_eq!(
            bench_cell_pass(
                "should_run",
                &outcome(Some("perfect"), None, None, true)
            ),
            BenchCellResult::Infra
        );
    }
}
