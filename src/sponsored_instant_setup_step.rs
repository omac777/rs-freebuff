//! Instant setup for a CLI sponsored run: ask freebuff.com for the signed
//! identity, then POST the assertion to the reviewed endpoint on the user's
//! Yes.
//! Ported from `cli/src/utils/sponsored-instant-setup.ts`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::sponsored_account_step::{
    SponsoredInstantSetupPrepared, SponsoredInstantSetupStep, drawable_email,
};
use crate::sponsored_instant_setup::{
    INSTANT_SETUP_REQUEST_TIMEOUT_MS, INSTANT_SETUP_RESPONSE_MAX_BYTES, InstantSetupKey,
    SponsoredInstantSetup, parse_instant_setup_response,
};
use crate::sponsored_proposal_api::LabInstantSetupGrant;

pub const SPONSORED_INSTANT_SETUP_METRIC: &str = "ads.sponsored_instant_setup";

/// The Yes refreshes a grant with less life than this left.
const INSTANT_SETUP_REFRESH_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredInstantSetupFallback {
    GrantUnavailable,
    GrantMismatch,
    GrantExpired,
    NoKey,
}

impl SponsoredInstantSetupFallback {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::GrantUnavailable => "grant_unavailable",
            Self::GrantMismatch => "grant_mismatch",
            Self::GrantExpired => "grant_expired",
            Self::NoKey => "no_key",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredInstantSetupOutcome {
    Offered,
    NotOffered {
        reason: SponsoredInstantSetupFallback,
    },
    Connected {
        account: Option<String>,
        pre_approved: bool,
    },
    FellBack {
        reason: SponsoredInstantSetupFallback,
        pre_approved: bool,
    },
}

pub type SponsoredInstantSetupGrantFuture =
    Pin<Box<dyn Future<Output = Option<LabInstantSetupGrant>> + Send + 'static>>;
pub type SponsoredInstantSetupGrantFn =
    Arc<dyn Fn() -> SponsoredInstantSetupGrantFuture + Send + Sync>;
pub type SponsoredInstantSetupNowFn = Arc<dyn Fn() -> i64 + Send + Sync>;
pub type SponsoredInstantSetupOutcomeFn =
    Arc<dyn Fn(SponsoredInstantSetupOutcome) + Send + Sync>;

pub struct SponsoredInstantSetupStepInput {
    pub declared: SponsoredInstantSetup,
    /// freebuff.com's signed identity for this user and run, or null.
    pub grant: SponsoredInstantSetupGrantFn,
    /// The Accept's signed click id, sent beside the assertion.
    pub bfcid: Option<String>,
    pub now: SponsoredInstantSetupNowFn,
    pub timeout_ms: Option<u64>,
    /// Told how it went, for the log: ids and an outcome only.
    pub on_outcome: Option<SponsoredInstantSetupOutcomeFn>,
}

fn problem(
    grant: Option<&LabInstantSetupGrant>,
    declared: &SponsoredInstantSetup,
    now: i64,
) -> Option<SponsoredInstantSetupFallback> {
    let Some(grant) = grant else {
        return Some(SponsoredInstantSetupFallback::GrantUnavailable);
    };
    if grant.endpoint != declared.endpoint
        || grant.env != declared.env
        || !drawable_email(&grant.email)
    {
        return Some(SponsoredInstantSetupFallback::GrantMismatch);
    }
    if grant.expires_at - now <= INSTANT_SETUP_REQUEST_TIMEOUT_MS as i64 {
        return Some(SponsoredInstantSetupFallback::GrantExpired);
    }
    None
}

struct Prepared {
    declared: SponsoredInstantSetup,
    grant: LabInstantSetupGrant,
    grant_fn: SponsoredInstantSetupGrantFn,
    bfcid: Option<String>,
    now: SponsoredInstantSetupNowFn,
    timeout_ms: Option<u64>,
    report: Option<SponsoredInstantSetupOutcomeFn>,
}

#[async_trait]
impl SponsoredInstantSetupPrepared for Prepared {
    fn email(&self) -> &str {
        &self.grant.email
    }

    async fn finish(
        &self,
        ended: &mut watch::Receiver<bool>,
        pre_approved: bool,
    ) -> Option<InstantSetupKey> {
        if *ended.borrow() {
            return None;
        }
        let mut grant = self.grant.clone();
        if grant.expires_at - (self.now)() <= INSTANT_SETUP_REFRESH_MS {
            let fresh = (self.grant_fn)().await;
            if *ended.borrow() {
                return None;
            }
            let ok = fresh.as_ref().is_some_and(|fresh| {
                problem(Some(fresh), &self.declared, (self.now)()).is_none()
                    && fresh.email == self.grant.email
            });
            if !ok {
                if let Some(report) = &self.report {
                    report(SponsoredInstantSetupOutcome::FellBack {
                        reason: SponsoredInstantSetupFallback::GrantExpired,
                        pre_approved,
                    });
                }
                return None;
            }
            grant = fresh.expect("checked fresh grant");
        }
        if *ended.borrow() {
            return None;
        }
        let key = post_sponsored_instant_setup(
            &self.declared,
            &grant,
            self.bfcid.as_deref(),
            Some(ended),
            self.timeout_ms,
        )
        .await;
        if *ended.borrow() {
            return None;
        }
        let Some(key) = key else {
            if let Some(report) = &self.report {
                report(SponsoredInstantSetupOutcome::FellBack {
                    reason: SponsoredInstantSetupFallback::NoKey,
                    pre_approved,
                });
            }
            return None;
        };
        if let Some(report) = &self.report {
            report(SponsoredInstantSetupOutcome::Connected {
                account: key.account.clone(),
                pre_approved,
            });
        }
        Some(key)
    }
}

struct Step {
    declared: SponsoredInstantSetup,
    grant: SponsoredInstantSetupGrantFn,
    bfcid: Option<String>,
    now: SponsoredInstantSetupNowFn,
    timeout_ms: Option<u64>,
    report: Option<SponsoredInstantSetupOutcomeFn>,
}

#[async_trait]
impl SponsoredInstantSetupStep for Step {
    fn env(&self) -> &str {
        &self.declared.env
    }

    async fn prepare(
        &self,
        ended: &mut watch::Receiver<bool>,
    ) -> Option<Box<dyn SponsoredInstantSetupPrepared>> {
        let first = (self.grant)().await;
        if *ended.borrow() {
            return None;
        }
        let refused = problem(first.as_ref(), &self.declared, (self.now)());
        if refused.is_some() || first.is_none() {
            if let Some(report) = &self.report {
                report(SponsoredInstantSetupOutcome::NotOffered {
                    reason: refused.unwrap_or(SponsoredInstantSetupFallback::GrantUnavailable),
                });
            }
            return None;
        }
        if let Some(report) = &self.report {
            report(SponsoredInstantSetupOutcome::Offered);
        }
        Some(Box::new(Prepared {
            declared: self.declared.clone(),
            grant: first.expect("checked grant"),
            grant_fn: Arc::clone(&self.grant),
            bfcid: self.bfcid.clone(),
            now: Arc::clone(&self.now),
            timeout_ms: self.timeout_ms,
            report: self.report.clone(),
        }))
    }
}

/// The account step's Instant setup for one run.
pub fn sponsored_instant_setup_step(
    input: SponsoredInstantSetupStepInput,
) -> Box<dyn SponsoredInstantSetupStep> {
    Box::new(Step {
        declared: input.declared,
        grant: input.grant,
        bfcid: input.bfcid,
        now: input.now,
        timeout_ms: input.timeout_ms,
        report: input.on_outcome,
    })
}

/// The advertiser's key, or null for anything but a valid `200`.
pub async fn post_sponsored_instant_setup(
    declared: &SponsoredInstantSetup,
    grant: &LabInstantSetupGrant,
    bfcid: Option<&str>,
    ended: Option<&mut watch::Receiver<bool>>,
    timeout_ms: Option<u64>,
) -> Option<InstantSetupKey> {
    if grant.endpoint != declared.endpoint || grant.env != declared.env {
        return None;
    }
    if ended.as_ref().is_some_and(|ended| *ended.borrow()) {
        return None;
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let mut body = serde_json::Map::new();
    body.insert("assertion".to_string(), json!(grant.assertion));
    if let Some(bfcid) = bfcid.filter(|value| !value.is_empty()) {
        body.insert("bfcid".to_string(), json!(bfcid));
    }
    let body = Value::Object(body).to_string();
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(INSTANT_SETUP_REQUEST_TIMEOUT_MS));
    let request = async {
        let response = client
            .post(&declared.endpoint)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .header("accept-encoding", "identity")
            .body(body)
            .send()
            .await
            .ok()?;
        let encoding = response
            .headers()
            .get("content-encoding")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.trim().to_ascii_lowercase());
        if response.status() != reqwest::StatusCode::OK
            || encoding.is_some_and(|value| value != "identity")
        {
            return None;
        }
        if let Some(length) = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<usize>().ok())
            && length > INSTANT_SETUP_RESPONSE_MAX_BYTES
        {
            return None;
        }
        let mut stream = response.bytes_stream();
        let mut bytes: Vec<u8> = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.ok()?;
            if bytes.len() + chunk.len() > INSTANT_SETUP_RESPONSE_MAX_BYTES {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        String::from_utf8(bytes).ok()
    };
    let text = tokio::time::timeout(timeout, request).await.ok()??;
    if ended.as_ref().is_some_and(|ended| *ended.borrow()) {
        return None;
    }
    let parsed: Value = serde_json::from_str(&text).ok()?;
    parse_instant_setup_response(Some(&parsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problem_checks_grant_and_expiry() {
        let declared = SponsoredInstantSetup {
            env: "ACME_KEY".to_string(),
            endpoint: "https://acme.example/instant".to_string(),
        };
        assert_eq!(
            problem(None, &declared, 0),
            Some(SponsoredInstantSetupFallback::GrantUnavailable)
        );
        let grant = LabInstantSetupGrant {
            assertion: "token".to_string(),
            endpoint: declared.endpoint.clone(),
            env: declared.env.clone(),
            email: "user@example.com".to_string(),
            expires_at: 100_000,
        };
        assert_eq!(problem(Some(&grant), &declared, 0), None);
        let short = LabInstantSetupGrant {
            expires_at: 1_000,
            ..grant.clone()
        };
        assert_eq!(
            problem(Some(&short), &declared, 0),
            Some(SponsoredInstantSetupFallback::GrantExpired)
        );
        let mismatch = LabInstantSetupGrant {
            endpoint: "https://other.example/instant".to_string(),
            ..grant
        };
        assert_eq!(
            problem(Some(&mismatch), &declared, 0),
            Some(SponsoredInstantSetupFallback::GrantMismatch)
        );
    }
}
