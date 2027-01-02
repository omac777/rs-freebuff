//! Run one of a sponsored proposal card's controls and say whether it landed.
//! Ported from `cli/src/utils/sponsored-proposal-control.ts`.

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use crate::ad_report::validate_ad_report_reason;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredProposalControl {
    Dismiss,
    Report,
    NeverAdvertiser,
    OptOut,
}

impl SponsoredProposalControl {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "dismiss" => Some(Self::Dismiss),
            "report" => Some(Self::Report),
            "never-advertiser" => Some(Self::NeverAdvertiser),
            "opt-out" => Some(Self::OptOut),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dismiss => "dismiss",
            Self::Report => "report",
            Self::NeverAdvertiser => "never-advertiser",
            Self::OptOut => "opt-out",
        }
    }
}

#[async_trait(?Send)]
pub trait SponsoredProposalControlDeps {
    fn get_token(&self) -> Option<String>;
    async fn notify(&self, ad: &Value, auth_token: &str) -> Result<(), String>;
    async fn report(&self, proposal_id: &str, auth_token: &str) -> bool;
    async fn dismiss(&self, proposal_id: &str, auth_token: &str) -> bool;
    async fn set_prefs(&self, prefs: &Value, auth_token: &str) -> bool;
}

pub struct SponsoredProposalTarget<'a> {
    pub proposal_id: &'a str,
    pub advertiser_id: &'a str,
    pub report_snapshot: Option<&'a Value>,
}

fn prepared_report(proposal_id: &str, snapshot: Option<&Value>) -> Result<Value, String> {
    let mut object = match snapshot {
        Some(value) => value.as_object().cloned().unwrap_or_else(Map::new),
        None => {
            let mut object = Map::new();
            object.insert("title".into(), json!("Sponsored task offer"));
            object.insert("provider".into(), json!("first_party"));
            object.insert("surface".into(), json!("cli"));
            object.insert("placementId".into(), json!("sponsored-proposal"));
            object.insert("proposalId".into(), json!(proposal_id));
            object
        }
    };
    let reason = object
        .get("reason")
        .and_then(Value::as_str)
        .ok_or_else(|| "Reason must be at least 20 characters".to_string())?;
    let reason = validate_ad_report_reason(reason)?;
    object.insert("reason".into(), json!(reason));
    Ok(Value::Object(object))
}

/// Run one control. `false` means nothing was saved and the card must stay
/// live.
pub async fn run_sponsored_proposal_control(
    control: SponsoredProposalControl,
    proposal: &SponsoredProposalTarget<'_>,
    auth_token: &str,
    deps: &(dyn SponsoredProposalControlDeps + '_),
) -> bool {
    let proposal_id = proposal.proposal_id;
    if control == SponsoredProposalControl::Report {
        if deps.get_token().as_deref() != Some(auth_token) {
            return false;
        }
        let Ok(ad) = prepared_report(proposal_id, proposal.report_snapshot) else {
            return false;
        };
        if deps.notify(&ad, auth_token).await.is_err() {
            return false;
        }
        if deps.get_token().as_deref() != Some(auth_token) {
            return false;
        }
        return deps.report(proposal_id, auth_token).await;
    }
    if control == SponsoredProposalControl::Dismiss {
        return deps.dismiss(proposal_id, auth_token).await;
    }
    let prefs = if control == SponsoredProposalControl::NeverAdvertiser {
        json!({"neverAdvertiserId": proposal.advertiser_id})
    } else {
        json!({"optedOut": true})
    };
    if !deps.set_prefs(&prefs, auth_token).await {
        return false;
    }
    deps.dismiss(proposal_id, auth_token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeDeps {
        token: Option<String>,
        notify_ok: bool,
        report_ok: bool,
        dismiss_ok: bool,
        prefs_ok: bool,
        calls: RefCell<Vec<String>>,
        prefs: RefCell<Vec<Value>>,
    }

    #[async_trait(?Send)]
    impl SponsoredProposalControlDeps for FakeDeps {
        fn get_token(&self) -> Option<String> {
            self.token.clone()
        }
        async fn notify(&self, _ad: &Value, _auth_token: &str) -> Result<(), String> {
            self.calls.borrow_mut().push("notify".into());
            if self.notify_ok { Ok(()) } else { Err("fail".into()) }
        }
        async fn report(&self, _proposal_id: &str, _auth_token: &str) -> bool {
            self.calls.borrow_mut().push("report".into());
            self.report_ok
        }
        async fn dismiss(&self, _proposal_id: &str, _auth_token: &str) -> bool {
            self.calls.borrow_mut().push("dismiss".into());
            self.dismiss_ok
        }
        async fn set_prefs(&self, prefs: &Value, _auth_token: &str) -> bool {
            self.calls.borrow_mut().push("prefs".into());
            self.prefs.borrow_mut().push(prefs.clone());
            self.prefs_ok
        }
    }

    fn proposal() -> SponsoredProposalTarget<'static> {
        SponsoredProposalTarget {
            proposal_id: "p1",
            advertiser_id: "a1",
            report_snapshot: None,
        }
    }

    #[tokio::test]
    async fn preference_failure_stops_before_dismiss() {
        let deps = FakeDeps {
            token: Some("t".into()),
            dismiss_ok: true,
            prefs_ok: false,
            ..Default::default()
        };
        let result = run_sponsored_proposal_control(
            SponsoredProposalControl::NeverAdvertiser,
            &proposal(),
            "t",
            &deps,
        )
        .await;
        assert!(!result);
        assert_eq!(*deps.calls.borrow(), vec!["prefs".to_string()]);
        assert_eq!(
            deps.prefs.borrow()[0],
            json!({"neverAdvertiserId": "a1"})
        );
    }

    #[tokio::test]
    async fn report_needs_matching_token_and_valid_snapshot() {
        let deps = FakeDeps {
            token: Some("t".into()),
            notify_ok: true,
            report_ok: true,
            ..Default::default()
        };
        let short = json!({"reason": "short"});
        let bad = SponsoredProposalTarget {
            proposal_id: "p1",
            advertiser_id: "a1",
            report_snapshot: Some(&short),
        };
        assert!(!run_sponsored_proposal_control(SponsoredProposalControl::Report, &bad, "t", &deps).await);
        assert!(deps.calls.borrow().is_empty());

        let missing_token = json!({"title": "x"});
        let no_reason = SponsoredProposalTarget {
            proposal_id: "p1",
            advertiser_id: "a1",
            report_snapshot: Some(&missing_token),
        };
        assert!(!run_sponsored_proposal_control(SponsoredProposalControl::Report, &no_reason, "t", &deps).await);

        let valid = run_sponsored_proposal_control(
            SponsoredProposalControl::Report,
            &proposal(),
            "t",
            &deps,
        )
        .await;
        assert!(valid);
        assert_eq!(
            *deps.calls.borrow(),
            vec!["notify".to_string(), "report".to_string()]
        );
    }
}
