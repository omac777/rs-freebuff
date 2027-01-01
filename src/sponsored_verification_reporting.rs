//! Advertiser/admin coverage of sponsored verification.
//! Ported from `common/src/ads/sponsored-verification-reporting.ts`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationRollupRow {
    pub proposal_id: String,
    #[serde(default)]
    pub campaign_id: Option<String>,
    pub latest_verdict: String,
    pub latest_user_facing: String,
    pub sequence: i64,
    #[serde(default)]
    pub contract_sha256: Option<String>,
    pub stale: bool,
    pub test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationCoverage {
    pub accepted_runs: usize,
    pub live_runs: usize,
    pub success: usize,
    pub failed: usize,
    pub pending: usize,
    pub inconclusive: usize,
    pub setup_needed: usize,
    pub code_ready: usize,
    pub no_criteria: usize,
    pub stale: usize,
}

fn has_contract(row: &VerificationRollupRow) -> bool {
    row.contract_sha256.as_deref().is_some_and(|s| !s.is_empty())
}

pub fn summarize_verification_coverage(rows: &[VerificationRollupRow]) -> VerificationCoverage {
    let live: Vec<&VerificationRollupRow> = rows.iter().filter(|row| !row.test).collect();
    let count = |predicate: fn(&VerificationRollupRow) -> bool| {
        live.iter().filter(|row| predicate(row)).count()
    };
    VerificationCoverage {
        accepted_runs: rows.len(),
        live_runs: live.len(),
        success: count(|row| row.latest_user_facing == "success" && !row.stale),
        failed: count(|row| row.latest_user_facing == "failed"),
        pending: count(|row| row.latest_user_facing == "pending"),
        inconclusive: count(|row| {
            row.latest_user_facing == "couldnt_verify" && has_contract(row)
        }),
        setup_needed: count(|row| row.latest_user_facing == "setup_needed"),
        code_ready: count(|row| row.latest_user_facing == "code_ready"),
        no_criteria: count(|row| {
            row.latest_user_facing == "couldnt_verify" && !has_contract(row)
        }),
        stale: count(|row| row.stale),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(user_facing: &str, contract: Option<&str>, stale: bool, test: bool) -> VerificationRollupRow {
        VerificationRollupRow {
            proposal_id: "p".to_string(),
            campaign_id: None,
            latest_verdict: "v".to_string(),
            latest_user_facing: user_facing.to_string(),
            sequence: 1,
            contract_sha256: contract.map(str::to_string),
            stale,
            test,
        }
    }

    #[test]
    fn coverage_counts_live_rows_only() {
        let rows = vec![
            row("success", None, false, false),
            row("success", None, true, false),
            row("couldnt_verify", Some("hash"), false, false),
            row("couldnt_verify", None, false, false),
            row("failed", None, false, true),
        ];
        let coverage = summarize_verification_coverage(&rows);
        assert_eq!(coverage.accepted_runs, 5);
        assert_eq!(coverage.live_runs, 4);
        assert_eq!(coverage.success, 1);
        assert_eq!(coverage.inconclusive, 1);
        assert_eq!(coverage.no_criteria, 1);
        assert_eq!(coverage.stale, 1);
        assert_eq!(coverage.failed, 0);
    }
}
