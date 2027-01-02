//! The sponsored compute contract: Accept surfaces, active-time metering,
//! sweep deadlines and the server policy.
//! Ported from `common/src/ads/sponsored-compute-contract.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::bundled_agents::FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID;
use crate::sponsored_proposal_target::SponsoredLocalTarget;
use crate::sponsored_run_token::SPONSORED_RUN_TOKEN_TTL_MS;

/// The clients a funded Accept can come from.
pub const SPONSORED_ACCEPT_SURFACES: [&str; 3] = ["desktop", "cli", "web"];

/// The same fact on the read-only preview, a query parameter named like the
/// body field.
pub const SPONSORED_ACCEPT_EXECUTION_SURFACE_PARAM: &str = "clientExecutionSurface";

/// How much ACTIVE time a grant may spend once its run has started.
pub const SPONSORED_COMPUTE_ACTIVE_WINDOW_MS: i64 = 90 * 60_000;

/// The most one gap between two reserved calls can add to a grant's active
/// time.
pub const SPONSORED_ACTIVE_GAP_CAP_MS: i64 = 5 * 60_000;

/// The wall-clock run window (deprecated), equal to the active window.
pub const SPONSORED_COMPUTE_RUN_WINDOW_MS: i64 = SPONSORED_COMPUTE_ACTIVE_WINDOW_MS;

/// How long an accepted grant may wait for its run to start: the hard end of
/// every grant, measured from Accept.
pub const SPONSORED_COMPUTE_START_DEADLINE_MS: i64 = SPONSORED_RUN_TOKEN_TTL_MS as i64;

/// How long past a running off-Cloud run's spend window the server waits
/// before its stale sweep fails the row.
pub const SPONSORED_RUNNING_SWEEP_GRACE_MS: i64 = 30 * 60_000;

/// How long a Freebuff Web Accept may wait for its run to START.
pub const SPONSORED_WEB_START_WINDOW_MS: i64 = 2 * 60 * 60_000;

/// The run-state report a Desktop run sends while it is parked on the user.
pub const SPONSORED_AWAITING_USER_STATE: &str = "awaiting_user";

/// Durable developer-wait interval report state.
pub const SPONSORED_WAIT_INTERVAL_STATE: &str = "wait_interval";

pub const SPONSORED_WAIT_INTERVAL_ACTIONS: [&str; 2] = ["open", "close"];

/// Wait close reasons a hosted runner reports on `waitAction: 'close'`.
pub const SPONSORED_WAIT_CLIENT_OUTCOMES: [&str; 6] = [
    "confirmed",
    "instant_ok",
    "declined",
    "replied",
    "expired",
    "cancelled",
];

/// The value of `FREEBUFF_SPONSORED_COMPUTE_CAMPAIGN_IDS` that admits every
/// campaign.
pub const SPONSORED_COMPUTE_ALL_CAMPAIGNS: &str = "*";

/// One of [`SPONSORED_ACCEPT_SURFACES`].
pub type SponsoredAcceptSurface = &'static str;

/// One of [`SPONSORED_WAIT_INTERVAL_ACTIONS`].
pub type SponsoredWaitIntervalAction = &'static str;

/// One of [`SPONSORED_WAIT_CLIENT_OUTCOMES`].
pub type SponsoredWaitClientOutcome = &'static str;

/// The funded Accept request, as the accepting surface sends it and the route
/// reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredAcceptRequest {
    pub surface: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_desktop_tools: Option<bool>,
    pub run_id: String,
    pub procedure_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<SponsoredLocalTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_execution_surface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_place_execution_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_spec_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversion_tools_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_tool_version: Option<u64>,
}

/// Whether a client on `client_surface` may accept a row minted for
/// `row_surface`. A row with no recorded surface is not a mismatch.
pub fn sponsored_accept_surface_matches_row(
    client_surface: Option<&str>,
    row_surface: Option<&str>,
) -> bool {
    match row_surface {
        None => true,
        Some(row) => client_surface == Some(row),
    }
}

/// The pairing the funded Accept applies, on the server and on Desktop alike.
pub fn accept_client_surface_pairs_with_row(
    client_surface: Option<&str>,
    row_surface: Option<&str>,
) -> bool {
    let windows = "desktop_windows";
    let Some(client) = client_surface else {
        return row_surface != Some(windows);
    };
    if client == windows && row_surface != Some(windows) {
        return false;
    }
    sponsored_accept_surface_matches_row(Some(client), row_surface)
}

/// A grant's active time after one more reserved call at `now_ms`.
pub fn sponsored_active_ms_after_call(
    prev_active_ms: i64,
    last_call_at_ms: Option<i64>,
    now_ms: i64,
) -> i64 {
    let Some(last_call_at_ms) = last_call_at_ms else {
        return prev_active_ms;
    };
    let gap = (now_ms - last_call_at_ms).max(0);
    prev_active_ms + gap.min(SPONSORED_ACTIVE_GAP_CAP_MS)
}

/// Whether a grant has spent its active window.
pub fn sponsored_active_window_spent(active_ms: i64) -> bool {
    active_ms > SPONSORED_COMPUTE_ACTIVE_WINDOW_MS
}

/// The deadline a grant has once its run starts at `started_at_ms`.
pub fn sponsored_compute_run_deadline_ms(
    grant_expires_at_ms: i64,
    started_at_ms: i64,
) -> i64 {
    grant_expires_at_ms.min(started_at_ms + SPONSORED_COMPUTE_RUN_WINDOW_MS)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SponsoredRunActivity {
    pub last_reserved_at_ms: Option<i64>,
    pub awaiting_user_since_ms: Option<i64>,
    /// When the run last stopped waiting on the user (the marker cleared).
    pub resumed_at_ms: Option<i64>,
}

/// When the stale sweep may fail an off-Cloud row that reported `running` at
/// `running_at_ms`.
pub fn sponsored_running_sweep_deadline_ms(
    running_at_ms: i64,
    accepted_at_ms: i64,
    activity: &SponsoredRunActivity,
) -> i64 {
    let token_expiry = accepted_at_ms + SPONSORED_RUN_TOKEN_TTL_MS as i64;
    if activity.awaiting_user_since_ms.is_some() {
        return token_expiry;
    }
    let last_activity = running_at_ms
        .max(activity.last_reserved_at_ms.unwrap_or(0))
        .max(activity.resumed_at_ms.unwrap_or(0));
    (last_activity + SPONSORED_COMPUTE_ACTIVE_WINDOW_MS + SPONSORED_RUNNING_SWEEP_GRACE_MS)
        .min(token_expiry)
}

/// Public response shape. The bearer belongs in host memory, never a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredComputeGrant {
    pub token: String,
    pub proposal_id: String,
    pub run_id: String,
    pub procedure_sha256: String,
    pub model_id: String,
    pub expires_at_ms: i64,
    pub allowance_usd_micros: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_surface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub containment: Option<String>,
}

/// Which campaigns the sponsored runtime may execute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SponsoredComputeCampaigns {
    All,
    Listed { ids: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredComputePolicy {
    pub model_id: String,
    pub campaigns: SponsoredComputeCampaigns,
    pub allowance_usd_micros: i64,
    pub acceptance_price_cents: i64,
    /// The grant's active-time budget once its run has started; not wall time.
    pub ttl_ms: i64,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

static POSITIVE_INT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[1-9][0-9]*$").expect("positive int pattern valid"));
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
        .expect("uuid pattern valid")
});
static MODEL_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9._:/-]+$").expect("model id pattern valid"));

/// Absent preserves the existing paid contract; malformed prices close
/// admission.
pub fn sponsored_compute_acceptance_price_cents(raw: Option<&str>) -> Option<i64> {
    let Some(raw) = raw else {
        return Some(200);
    };
    if !POSITIVE_INT.is_match(raw) {
        return None;
    }
    let cents = raw.parse::<u64>().ok()?;
    (cents <= MAX_SAFE_INTEGER)
        .then(|| i64::try_from(cents).ok())
        .flatten()
}

fn parse_sponsored_compute_campaigns(
    raw: Option<&str>,
) -> Option<SponsoredComputeCampaigns> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Only the whole value. `*,<uuid>` is a typo, and a typo must close
    // admission rather than widen it.
    if trimmed == SPONSORED_COMPUTE_ALL_CAMPAIGNS {
        return Some(SponsoredComputeCampaigns::All);
    }
    let ids: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    if ids.len() > 100 || ids.iter().any(|id| !UUID.is_match(id)) {
        return None;
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let ids = ids
        .into_iter()
        .filter(|id| seen.insert(id))
        .map(str::to_string)
        .collect();
    Some(SponsoredComputeCampaigns::Listed { ids })
}

/// Whether the sponsored runtime may execute this campaign's reviewed
/// procedure.
pub fn sponsored_compute_admits_campaign(
    policy: &SponsoredComputePolicy,
    campaign_id: &str,
) -> bool {
    match &policy.campaigns {
        SponsoredComputeCampaigns::All => UUID.is_match(campaign_id),
        SponsoredComputeCampaigns::Listed { ids } => {
            ids.iter().any(|id| id == campaign_id)
        }
    }
}

/// Server configuration only. An absent or incomplete policy admits nothing.
pub fn read_sponsored_compute_policy(
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<SponsoredComputePolicy> {
    if env("FREEBUFF_SPONSORED_COMPUTE_ENABLED").as_deref() != Some("true") {
        return None;
    }
    let acceptance_price_cents = sponsored_compute_acceptance_price_cents(
        env("FREEBUFF_SPONSORED_COMPUTE_ACCEPTANCE_PRICE_CENTS").as_deref(),
    )?;
    let model_id = env("FREEBUFF_SPONSORED_COMPUTE_MODEL_ID")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())?;
    let campaigns =
        parse_sponsored_compute_campaigns(env("FREEBUFF_SPONSORED_COMPUTE_CAMPAIGN_IDS").as_deref())?;
    if model_id != FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID
        || model_id.encode_utf16().count() > 128
        || !MODEL_ID.is_match(&model_id)
    {
        return None;
    }
    Some(SponsoredComputePolicy {
        model_id,
        campaigns,
        // The configured acceptance fee is the only commercial charge. Compute
        // is an internal, bounded cost of fulfilling that offer, capped here.
        allowance_usd_micros: 2_500_000,
        acceptance_price_cents,
        ttl_ms: SPONSORED_COMPUTE_ACTIVE_WINDOW_MS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAMPAIGN: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn active_time_caps_gaps_and_ignores_first_call() {
        assert_eq!(sponsored_active_ms_after_call(10, None, 500), 10);
        assert_eq!(sponsored_active_ms_after_call(10, Some(1000), 1500), 510);
        assert_eq!(
            sponsored_active_ms_after_call(10, Some(1000), 1_000_000),
            10 + SPONSORED_ACTIVE_GAP_CAP_MS
        );
        assert_eq!(sponsored_active_ms_after_call(10, Some(1000), 500), 10);
        assert!(!sponsored_active_window_spent(SPONSORED_COMPUTE_ACTIVE_WINDOW_MS));
        assert!(sponsored_active_window_spent(
            SPONSORED_COMPUTE_ACTIVE_WINDOW_MS + 1
        ));
    }

    #[test]
    fn surface_pairing_refuses_windows_rows_to_other_clients() {
        assert!(sponsored_accept_surface_matches_row(None, None));
        assert!(sponsored_accept_surface_matches_row(
            Some("desktop_macos"),
            Some("desktop_macos")
        ));
        assert!(!sponsored_accept_surface_matches_row(
            Some("desktop_macos"),
            Some("desktop_linux")
        ));
        assert!(accept_client_surface_pairs_with_row(None, None));
        assert!(accept_client_surface_pairs_with_row(
            None,
            Some("desktop_macos")
        ));
        assert!(!accept_client_surface_pairs_with_row(
            None,
            Some("desktop_windows")
        ));
        assert!(accept_client_surface_pairs_with_row(
            Some("desktop_windows"),
            Some("desktop_windows")
        ));
        assert!(!accept_client_surface_pairs_with_row(
            Some("desktop_windows"),
            None
        ));
        assert!(!accept_client_surface_pairs_with_row(
            Some("desktop_macos"),
            Some("desktop_windows")
        ));
    }

    #[test]
    fn deadlines_follow_active_window_and_token_expiry() {
        let accepted = 1_000_000;
        let token_expiry = accepted + SPONSORED_RUN_TOKEN_TTL_MS as i64;
        let deadline =
            sponsored_running_sweep_deadline_ms(accepted + 1000, accepted, &SponsoredRunActivity::default());
        assert_eq!(
            deadline,
            (accepted + 1000 + SPONSORED_COMPUTE_ACTIVE_WINDOW_MS + SPONSORED_RUNNING_SWEEP_GRACE_MS)
                .min(token_expiry)
        );
        let parked = SponsoredRunActivity {
            awaiting_user_since_ms: Some(accepted + 1000),
            ..SponsoredRunActivity::default()
        };
        assert_eq!(
            sponsored_running_sweep_deadline_ms(accepted + 1000, accepted, &parked),
            token_expiry
        );
        assert_eq!(
            sponsored_compute_run_deadline_ms(token_expiry, token_expiry - 10),
            token_expiry
        );
        assert_eq!(
            sponsored_compute_run_deadline_ms(token_expiry + 10, accepted),
            accepted + SPONSORED_COMPUTE_RUN_WINDOW_MS
        );
    }

    #[test]
    fn acceptance_price_preserves_default_and_closes_bad_values() {
        assert_eq!(sponsored_compute_acceptance_price_cents(None), Some(200));
        assert_eq!(
            sponsored_compute_acceptance_price_cents(Some("250")),
            Some(250)
        );
        for bad in ["0", "01", "-1", "1.5", "", "abc", "9007199254740993"] {
            assert_eq!(sponsored_compute_acceptance_price_cents(Some(bad)), None);
        }
        assert_eq!(
            sponsored_compute_acceptance_price_cents(Some("9007199254740991")),
            Some(9_007_199_254_740_991)
        );
    }

    #[test]
    fn policy_requires_enabled_model_and_campaigns() {
        let env = |values: &[(&str, &str)]| {
            let values: Vec<(String, String)> = values
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect();
            move |key: &str| {
                values
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| value.clone())
            }
        };
        let good = env(&[
            ("FREEBUFF_SPONSORED_COMPUTE_ENABLED", "true"),
            (
                "FREEBUFF_SPONSORED_COMPUTE_MODEL_ID",
                FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID,
            ),
            ("FREEBUFF_SPONSORED_COMPUTE_CAMPAIGN_IDS", CAMPAIGN),
        ]);
        let policy = read_sponsored_compute_policy(&good).expect("policy");
        assert_eq!(policy.allowance_usd_micros, 2_500_000);
        assert_eq!(policy.acceptance_price_cents, 200);
        assert_eq!(policy.ttl_ms, SPONSORED_COMPUTE_ACTIVE_WINDOW_MS);
        assert!(sponsored_compute_admits_campaign(&policy, CAMPAIGN));
        assert!(!sponsored_compute_admits_campaign(&policy, "not-a-uuid"));
        assert_eq!(
            serde_json::to_value(&policy).expect("serializes")["campaigns"],
            serde_json::json!({ "kind": "listed", "ids": [CAMPAIGN] })
        );

        let all = env(&[
            ("FREEBUFF_SPONSORED_COMPUTE_ENABLED", "true"),
            (
                "FREEBUFF_SPONSORED_COMPUTE_MODEL_ID",
                FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID,
            ),
            ("FREEBUFF_SPONSORED_COMPUTE_CAMPAIGN_IDS", "*"),
        ]);
        let policy = read_sponsored_compute_policy(&all).expect("policy");
        assert!(sponsored_compute_admits_campaign(&policy, CAMPAIGN));
        assert!(!sponsored_compute_admits_campaign(&policy, "*"));
    }

    #[test]
    fn accept_request_serializes_optional_fields_only_when_present() {
        let request = SponsoredAcceptRequest {
            surface: "cli".to_string(),
            native_desktop_tools: None,
            run_id: "run-1".to_string(),
            procedure_sha256: "sha256:abc".to_string(),
            target: Some(SponsoredLocalTarget::Workspace {
                workspace_id: "00000000-0000-4000-8000-000000000001".to_string(),
            }),
            client_execution_surface: None,
            in_place_execution_version: Some(1),
            run_spec_version: Some(1),
            conversion_tools_version: Some(2),
            install_tool_version: Some(1),
        };
        let value = serde_json::to_value(&request).expect("serializes");
        assert_eq!(value["surface"], "cli");
        assert_eq!(
            value["target"],
            serde_json::json!({
                "kind": "workspace",
                "workspaceId": "00000000-0000-4000-8000-000000000001"
            })
        );
        assert!(value.get("nativeDesktopTools").is_none());
        assert!(value.get("clientExecutionSurface").is_none());
        assert_eq!(value["inPlaceExecutionVersion"], 1);
    }
}
