//! Bench receipts: what one bench run of one skill version found.
//! Ported from `common/src/ads/agentic-bench-receipt.ts`.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::agentic_bench_oracle::{BenchCellResult, BenchRunOutcome, bench_cell_pass};
use crate::agentic_bench_plan::BenchPlan;

/// Smoke and full verdicts need at least this overall `should_run` pass rate.
pub const BENCH_MIN_PASS_RATE: f64 = 0.5;
/// A drop of this many points in the `should_run` rate, at z ≥ BENCH_MIN_DROP_Z, regresses.
pub const BENCH_MAX_RATE_DROP: f64 = 0.1;
pub const BENCH_MIN_DROP_Z: f64 = 2.0;
/// A cell regresses when it passed before and now passes 0 of at least this many attempts.
pub const BENCH_CELL_REGRESSION_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchReceiptCell {
    pub id: String,
    pub entry: String,
    pub os: String,
    pub surface: String,
    pub env: String,
    pub expected: String,
    pub attempts: u32,
    pub passes: u32,
    pub results: Vec<BenchCellResult>,
    pub cause_keys: Vec<String>,
    /// One `gs://codebuff-ads-evals-text/bench/…` trace per attempt, when uploaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traces: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchReceiptCellBase {
    pub id: String,
    pub entry: String,
    pub os: String,
    pub surface: String,
    pub env: String,
    pub expected: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchVerdict {
    /// `pass`, `regressed` or `failed`.
    pub result: String,
    /// The receipt it was compared with (`<id>@<version>`), or null for a first.
    pub against: Option<String>,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchExpectedCounts {
    pub should_run: usize,
    pub should_refuse: usize,
    pub should_fail_gracefully: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchStaticSummary {
    pub cells: usize,
    pub by_expected: BenchExpectedCounts,
    pub labels_sha256: String,
    pub fidelity: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchReceipt {
    pub v: u8,
    pub skill: String,
    /// `sponsoredSkillSha256` of the version benched.
    pub skill_sha256: String,
    pub bench_version: String,
    pub mode: String,
    pub bump: String,
    pub surfaces: Vec<String>,
    pub created_at: String,
    pub lab_batch_ids: Vec<String>,
    pub actions_run_url: Option<String>,
    pub cost_usd: Option<f64>,
    #[serde(rename = "static")]
    pub static_summary: BenchStaticSummary,
    pub cells: Vec<BenchReceiptCell>,
    pub verdict: BenchVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchReceiptComparison {
    pub regressed: bool,
    pub reasons: Vec<String>,
    pub shared: usize,
}

/// Fold one cell's attempts: a pass stops the retries, a mismatch is never forgiven.
pub fn bench_receipt_cell(
    cell: &BenchReceiptCellBase,
    outcomes: &[BenchRunOutcome],
    traces: Option<Vec<String>>,
) -> BenchReceiptCell {
    let results: Vec<BenchCellResult> = outcomes
        .iter()
        .map(|outcome| bench_cell_pass(&cell.expected, outcome))
        .collect();
    let attempts = results
        .iter()
        .filter(|result| **result != BenchCellResult::Infra)
        .count() as u32;
    let passes = results
        .iter()
        .filter(|result| **result == BenchCellResult::Pass)
        .count() as u32;
    let cause_keys: Vec<String> = outcomes
        .iter()
        .map(|outcome| {
            outcome
                .cause_key
                .clone()
                .unwrap_or_else(|| "none".to_string())
        })
        .collect();
    BenchReceiptCell {
        id: cell.id.clone(),
        entry: cell.entry.clone(),
        os: cell.os.clone(),
        surface: cell.surface.clone(),
        env: cell.env.clone(),
        expected: cell.expected.clone(),
        attempts,
        passes,
        results,
        cause_keys,
        traces: traces.filter(|items| !items.is_empty()),
    }
}

struct Rate {
    hits: usize,
    n: usize,
    rate: Option<f64>,
}

fn rate_of(cells: &[&BenchReceiptCell]) -> Rate {
    let run: Vec<&&BenchReceiptCell> = cells
        .iter()
        .filter(|cell| cell.expected == "should_run")
        .collect();
    let hits: usize = run.iter().map(|cell| (cell.passes.min(1)) as usize).sum();
    let n = run.len();
    Rate {
        hits,
        n,
        rate: if n == 0 {
            None
        } else {
            Some(hits as f64 / n as f64)
        },
    }
}

fn fixed_zero(value: f64) -> String {
    format!("{value:.0}")
}

/// A receipt's own verdict, with no previous version.
pub fn bench_own_verdict(
    cells: &[BenchReceiptCell],
    families: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut reasons: Vec<String> = Vec::new();
    for cell in cells {
        if cell.results.contains(&BenchCellResult::Mismatch) {
            reasons.push(format!(
                "{}: expected {}, the run did the opposite",
                cell.id, cell.expected
            ));
        }
    }
    let run: Vec<&BenchReceiptCell> = cells
        .iter()
        .filter(|cell| cell.expected == "should_run")
        .collect();
    let mut per_family: Vec<(String, usize)> = Vec::new();
    for cell in &run {
        let family = families
            .get(&cell.entry)
            .cloned()
            .unwrap_or_else(|| "other".to_string());
        match per_family
            .iter_mut()
            .find(|(name, _)| name == &family)
        {
            Some((_, passes)) => *passes += cell.passes.min(1) as usize,
            None => per_family.push((family, cell.passes.min(1) as usize)),
        }
    }
    for (family, passes) in per_family {
        if passes == 0 {
            reasons.push(format!("No should_run cell passed for {family}."));
        }
    }
    let all: Vec<&BenchReceiptCell> = cells.iter().collect();
    let rate = rate_of(&all);
    if let Some(rate) = rate.rate
        && rate < BENCH_MIN_PASS_RATE
    {
        reasons.push(format!(
            "should_run pass rate {}% is below {}%.",
            fixed_zero(rate * 100.0),
            fixed_zero(BENCH_MIN_PASS_RATE * 100.0)
        ));
    }
    for cell in cells {
        if cell.attempts == 0 && !cell.results.is_empty() {
            reasons.push(format!(
                "{}: every attempt was infra; not measured.",
                cell.id
            ));
        }
    }
    reasons
}

/// How many standard errors `current` is BELOW `baseline` (two-proportion z,
/// pooled). Positive = a drop. Infinity when both are certain and differ.
pub fn drop_z(baseline: (usize, usize), current: (usize, usize)) -> f64 {
    let (baseline_hits, baseline_n) = baseline;
    let (current_hits, current_n) = current;
    if baseline_n == 0 || current_n == 0 {
        return 0.0;
    }
    let p1 = baseline_hits as f64 / baseline_n as f64;
    let p2 = current_hits as f64 / current_n as f64;
    let pooled = (baseline_hits + current_hits) as f64
        / (baseline_n + current_n) as f64;
    let se = (pooled * (1.0 - pooled)
        * (1.0 / baseline_n as f64 + 1.0 / current_n as f64))
        .sqrt();
    if se == 0.0 {
        return if p1 > p2 { f64::INFINITY } else { 0.0 };
    }
    (p1 - p2) / se
}

/// THE regression rule between two receipts of the same skill.
pub fn compare_bench_receipts(
    previous_skill: &str,
    previous_cells: &[BenchReceiptCell],
    next_cells: &[BenchReceiptCell],
) -> BenchReceiptComparison {
    let mut reasons: Vec<String> = Vec::new();
    let before: BTreeMap<&str, &BenchReceiptCell> = previous_cells
        .iter()
        .map(|cell| (cell.id.as_str(), cell))
        .collect();
    let shared: Vec<&BenchReceiptCell> = next_cells
        .iter()
        .filter(|cell| before.contains_key(cell.id.as_str()))
        .collect();
    for cell in &shared {
        let old = before[cell.id.as_str()];
        if old.passes >= 1
            && cell.passes == 0
            && cell.attempts >= BENCH_CELL_REGRESSION_ATTEMPTS
        {
            reasons.push(format!(
                "{}: passed {}/{} in {}, 0/{} now",
                cell.id, old.passes, old.attempts, previous_skill, cell.attempts
            ));
        }
    }
    let old_shared: Vec<&BenchReceiptCell> = shared
        .iter()
        .map(|cell| before[cell.id.as_str()])
        .collect();
    let a = rate_of(&old_shared);
    let b = rate_of(&shared);
    if let (Some(a_rate), Some(b_rate)) = (a.rate, b.rate) {
        let drop = a_rate - b_rate;
        let z = drop_z((a.hits, a.n), (b.hits, b.n));
        if drop >= BENCH_MAX_RATE_DROP && z >= BENCH_MIN_DROP_Z {
            reasons.push(format!(
                "should_run rate fell {} points ({}% → {}%, z {:.1})",
                fixed_zero(drop * 100.0),
                fixed_zero(a_rate * 100.0),
                fixed_zero(b_rate * 100.0),
                z
            ));
        }
    }
    BenchReceiptComparison {
        regressed: !reasons.is_empty(),
        reasons,
        shared: shared.len(),
    }
}

pub struct BenchReceiptInput<'a> {
    pub plan: &'a BenchPlan,
    pub cells: Vec<BenchReceiptCell>,
    pub labels_sha256: String,
    pub families: &'a BTreeMap<String, String>,
    pub previous: Option<&'a BenchReceipt>,
    pub lab_batch_ids: Vec<String>,
    pub actions_run_url: Option<String>,
    pub cost_usd: Option<f64>,
    pub created_at: String,
    pub surfaces: Option<Vec<String>>,
}

/// A receipt from a plan and its live outcomes, judged against the previous version.
pub fn build_bench_receipt(input: BenchReceiptInput<'_>) -> BenchReceipt {
    let plan = input.plan;
    let mut by_expected = BenchExpectedCounts {
        should_run: 0,
        should_refuse: 0,
        should_fail_gracefully: 0,
    };
    for cell in &plan.static_cells {
        match cell.expected.as_str() {
            "should_run" => by_expected.should_run += 1,
            "should_refuse" => by_expected.should_refuse += 1,
            "should_fail_gracefully" => by_expected.should_fail_gracefully += 1,
            _ => {}
        }
    }
    let fidelity: Vec<String> = plan
        .static_cells
        .iter()
        .filter_map(|cell| {
            cell.fidelity
                .as_ref()
                .map(|text| format!("{}: {text}", cell.id))
        })
        .collect();
    let mut own = bench_own_verdict(&input.cells, input.families);
    if !fidelity.is_empty() {
        own.push(format!(
            "{} static cell(s) where the fit oracle and the preflight disagree.",
            fidelity.len()
        ));
    }
    let compared = input.previous.map(|previous| {
        compare_bench_receipts(&previous.skill, &previous.cells, &input.cells)
    });
    let surfaces = input.surfaces.unwrap_or_else(|| {
        let set: std::collections::BTreeSet<String> = input
            .cells
            .iter()
            .map(|cell| {
                if cell.surface == "lab" {
                    "lab".to_string()
                } else {
                    format!("desktop-{}", cell.os)
                }
            })
            .collect();
        set.into_iter().collect()
    });
    let regressed = compared.as_ref().is_some_and(|result| result.regressed);
    let result = if !own.is_empty() {
        "failed"
    } else if regressed {
        "regressed"
    } else {
        "pass"
    };
    let mut reasons = own;
    if let Some(compared) = &compared {
        reasons.extend(compared.reasons.clone());
    }
    BenchReceipt {
        v: 1,
        skill: plan.skill.clone(),
        skill_sha256: plan.skill_sha256.clone(),
        bench_version: plan.bench_version.clone(),
        mode: plan.mode.clone(),
        bump: plan.bump.clone(),
        surfaces,
        created_at: input.created_at,
        lab_batch_ids: input.lab_batch_ids,
        actions_run_url: input.actions_run_url,
        cost_usd: input.cost_usd,
        static_summary: BenchStaticSummary {
            cells: plan.static_cells.len(),
            by_expected,
            labels_sha256: input.labels_sha256,
            fidelity,
        },
        cells: input.cells,
        verdict: BenchVerdict {
            result: result.to_string(),
            against: input.previous.map(|previous| previous.skill.clone()),
            reasons,
        },
    }
}

fn unique_in_order(values: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for value in values {
        if !seen.contains(value) {
            seen.push(value.clone());
        }
    }
    seen
}

fn trace_url(trace: &str) -> String {
    match trace.strip_prefix("gs://") {
        Some(rest) => format!("https://storage.cloud.google.com/{rest}"),
        None => trace.to_string(),
    }
}

/// Markdown for a PR body, between `<!-- bench -->` markers the workflow rewrites.
pub fn bench_verdict_markdown(receipt: &BenchReceipt) -> String {
    let mut lines: Vec<String> = vec![
        "<!-- bench -->".to_string(),
        format!(
            "**Bench ({}, {}): {}**{}",
            receipt.bench_version,
            receipt.mode,
            receipt.verdict.result.to_uppercase(),
            receipt
                .verdict
                .against
                .as_ref()
                .map(|against| format!(" against {against}"))
                .unwrap_or_default()
        ),
        String::new(),
        format!(
            "Static oracle: {} cells ({} should_run, {} should_refuse, {} should_fail_gracefully).",
            receipt.static_summary.cells,
            receipt.static_summary.by_expected.should_run,
            receipt.static_summary.by_expected.should_refuse,
            receipt.static_summary.by_expected.should_fail_gracefully
        ),
        String::new(),
        "| Cell | Expected | Passes | Causes | Trace |".to_string(),
        "| --- | --- | ---: | --- | --- |".to_string(),
    ];
    for cell in &receipt.cells {
        let mismatch = if cell.results.contains(&BenchCellResult::Mismatch) {
            " (mismatch)"
        } else {
            ""
        };
        let causes = unique_in_order(&cell.cause_keys).join(", ");
        let trace = match &cell.traces {
            Some(traces) if cell.passes < cell.attempts && !traces.is_empty() => traces
                .iter()
                .enumerate()
                .map(|(index, trace)| {
                    format!("[{}]({})", index + 1, trace_url(trace))
                })
                .collect::<Vec<_>>()
                .join(" "),
            _ => String::new(),
        };
        lines.push(format!(
            "| {} | {} | {}/{}{} | {} | {} |",
            cell.id, cell.expected, cell.passes, cell.attempts, mismatch, causes, trace
        ));
    }
    lines.push(String::new());
    for reason in &receipt.verdict.reasons {
        lines.push(format!("- {reason}"));
    }
    if let Some(url) = &receipt.actions_run_url {
        lines.push(String::new());
        lines.push(format!("Run: {url}"));
    }
    lines.push("<!-- /bench -->".to_string());
    lines.join("\n")
}

/// The body with its bench table replaced (or appended).
pub fn with_bench_verdict(body: &str, receipt: &BenchReceipt) -> String {
    static BENCH_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)<!-- bench -->.*?<!-- /bench -->").expect("bench block pattern")
    });
    let table = bench_verdict_markdown(receipt);
    if BENCH_BLOCK.is_match(body) {
        BENCH_BLOCK.replace(body, table.as_str()).into_owned()
    } else {
        format!("{}\n\n{table}\n", body.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agentic_bench_plan::{BenchCell, BenchDesktopRuns, BenchEstimate};

    fn outcome(tier: Option<&str>, cause: Option<&str>, infra: bool) -> BenchRunOutcome {
        BenchRunOutcome {
            tier: tier.map(str::to_string),
            cause_key: cause.map(str::to_string),
            stopped_because: None,
            infra,
        }
    }

    fn base(id: &str, expected: &str) -> BenchReceiptCellBase {
        BenchReceiptCellBase {
            id: id.to_string(),
            entry: "acme/app".to_string(),
            os: "linux".to_string(),
            surface: "lab".to_string(),
            env: "lab:default".to_string(),
            expected: expected.to_string(),
        }
    }

    fn cell(id: &str, expected: &str, passes: u32, attempts: u32) -> BenchReceiptCell {
        BenchReceiptCell {
            id: id.to_string(),
            entry: "acme/app".to_string(),
            os: "linux".to_string(),
            surface: "lab".to_string(),
            env: "lab:default".to_string(),
            expected: expected.to_string(),
            attempts,
            passes,
            results: vec![BenchCellResult::Pass; passes as usize],
            cause_keys: vec!["none".to_string()],
            traces: None,
        }
    }

    fn plan() -> BenchPlan {
        BenchPlan {
            bench_version: "bench-v2".to_string(),
            mode: "full".to_string(),
            bump: "minor".to_string(),
            skill: "demo@1.0.0".to_string(),
            skill_sha256: "sha256:x".to_string(),
            static_cells: vec![BenchCell {
                id: "acme/app|linux|default".to_string(),
                entry: "acme/app".to_string(),
                os: "linux".to_string(),
                surface: "static".to_string(),
                env: "default".to_string(),
                expected: "should_run".to_string(),
                reason: "fits".to_string(),
                unverified: Vec::new(),
                fidelity: Some("disagrees".to_string()),
                attempts: 0,
            }],
            live: Vec::new(),
            lab_batches: Vec::new(),
            desktop_shards: Vec::new(),
            estimate: BenchEstimate {
                lab_runs: 0,
                desktop_runs: BenchDesktopRuns {
                    linux: 0,
                    win32: 0,
                    darwin: 0,
                },
                lab_wall_minutes: 0,
                desktop_wall_minutes: 0,
                github_minutes_linux_equivalent: 0,
            },
        }
    }

    #[test]
    fn receipt_cell_folds_outcomes() {
        let cell = bench_receipt_cell(
            &base("a", "should_run"),
            &[
                outcome(Some("partial"), Some("missing_node"), false),
                outcome(None, None, true),
                outcome(Some("perfect"), None, false),
            ],
            Some(vec!["gs://bucket/trace".to_string()]),
        );
        assert_eq!(cell.attempts, 2);
        assert_eq!(cell.passes, 1);
        assert_eq!(
            cell.results,
            vec![
                BenchCellResult::Fail,
                BenchCellResult::Infra,
                BenchCellResult::Pass
            ]
        );
        assert_eq!(cell.cause_keys, vec!["missing_node", "none", "none"]);
        assert_eq!(cell.traces.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn own_verdict_reports_mismatch_family_rate_and_infra() {
        let mut families = BTreeMap::new();
        families.insert("acme/app".to_string(), "node".to_string());
        let mut mismatched = cell("a", "should_refuse", 0, 1);
        mismatched.results = vec![BenchCellResult::Mismatch];
        let reasons = bench_own_verdict(&[mismatched], &families);
        assert!(reasons
            .iter()
            .any(|reason| reason.contains("expected should_refuse, the run did the opposite")));
        let mut infra_only = cell("b", "should_run", 0, 0);
        infra_only.results = vec![BenchCellResult::Infra];
        let reasons = bench_own_verdict(&[infra_only], &families);
        assert!(reasons.iter().any(|reason| reason == "No should_run cell passed for node."));
        assert!(reasons.iter().any(|reason| reason == "b: every attempt was infra; not measured."));
        assert!(reasons.iter().any(|r| r.contains("should_run pass rate 0% is below 50%.")));
    }

    #[test]
    fn comparison_flags_cell_and_rate_regressions() {
        let previous = vec![
            cell("a", "should_run", 2, 3),
            cell("b", "should_run", 2, 3),
            cell("c", "should_run", 2, 3),
        ];
        let next = vec![
            cell("a", "should_run", 0, 3),
            cell("b", "should_run", 0, 3),
            cell("c", "should_run", 0, 3),
        ];
        let comparison = compare_bench_receipts("demo@1.0.0", &previous, &next);
        assert!(comparison.regressed);
        assert_eq!(comparison.shared, 3);
        assert!(comparison
            .reasons
            .iter()
            .any(|r| r.contains("passed 2/3 in demo@1.0.0, 0/3 now")));
        assert!(comparison
            .reasons
            .iter()
            .any(|r| r.contains("should_run rate fell 100 points")));
        let same = compare_bench_receipts("demo@1.0.0", &previous, &previous);
        assert!(!same.regressed);
        assert!(same.reasons.is_empty());
    }

    #[test]
    fn drop_z_handles_empty_and_identical() {
        assert_eq!(drop_z((0, 0), (0, 3)), 0.0);
        assert_eq!(drop_z((3, 3), (3, 3)), 0.0);
        assert!(drop_z((3, 3), (0, 3)).is_infinite());
        assert!(drop_z((2, 3), (1, 3)) > 0.0);
    }

    #[test]
    fn build_receipt_and_markdown_round_trip() {
        let mut families = BTreeMap::new();
        families.insert("acme/app".to_string(), "node".to_string());
        let previous = bench_build_fixture(&families, None);
        let next = bench_build_fixture(&families, Some(&previous));
        assert_eq!(next.verdict.result, "pass");
        assert_eq!(next.verdict.against.as_deref(), Some("demo@1.0.0"));
        let markdown = bench_verdict_markdown(&next);
        assert!(markdown.starts_with("<!-- bench -->\n**Bench (bench-v2, full): PASS**"));
        assert!(markdown.contains("| acme/app|linux|default | should_run | 1/1 | none |  |"));
        assert!(markdown.contains("- acme/app|linux|default: disagrees"));
        let body = with_bench_verdict("Body\n\n<!-- bench -->old<!-- /bench -->", &next);
        assert!(body.starts_with("Body\n\n<!-- bench -->"));
        assert!(body.contains("<!-- /bench -->"));
        let appended = with_bench_verdict("Body", &next);
        assert!(appended.starts_with("Body\n\n<!-- bench -->"));
        assert!(appended.ends_with("<!-- /bench -->\n"));
    }

    fn bench_build_fixture(
        families: &BTreeMap<String, String>,
        previous: Option<&BenchReceipt>,
    ) -> BenchReceipt {
        let base = base("acme/app|linux|default", "should_run");
        let cell = bench_receipt_cell(&base, &[outcome(Some("perfect"), None, false)], None);
        build_bench_receipt(BenchReceiptInput {
            plan: &plan(),
            cells: vec![cell],
            labels_sha256: "abc".to_string(),
            families,
            previous,
            lab_batch_ids: vec!["batch-1".to_string()],
            actions_run_url: None,
            cost_usd: Some(1.5),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            surfaces: None,
        })
    }
}
