//! Advisory selection and admission policy helpers.
//!
//! Port of `common/src/util/freebuff-model-selection.ts`.

use crate::compiled_models::{
    is_freebuff_limited_tier_plan_only_model_id, is_freebuff_subscription_pro_model_id,
};
use crate::freebuff_session_pools::{
    apply_freebucks_price_changes, freebucks_row_price, get_freebuff_model_meter,
    FreebuffFreebucksInfo,
};

pub use crate::compiled_models::{FREEBUFF_PLAN_REQUIRED_LABEL as PLAN_REQUIRED_LABEL, FREEBUFF_PLAN_REQUIRED_LINE as PLAN_REQUIRED_LINE};

pub fn freebuff_plan_required(
    model_id: &str,
    has_paid_subscription: bool,
    freebucks: Option<&FreebuffFreebucksInfo>,
    access_tier: Option<&str>,
) -> bool {
    if has_paid_subscription {
        return false;
    }
    if let Some(verdict) = freebucks.and_then(|info| info.plan_required_model_ids.as_ref()) {
        return verdict.iter().any(|id| id == model_id);
    }
    if access_tier == Some("limited") && is_freebuff_limited_tier_plan_only_model_id(model_id) {
        return true;
    }
    is_freebuff_subscription_pro_model_id(Some(model_id))
}

pub fn freebuff_session_untimed(
    model_id: Option<&str>,
    freebucks: Option<&FreebuffFreebucksInfo>,
) -> bool {
    let Some(model_id) = model_id else {
        return false;
    };
    freebucks
        .and_then(|info| info.untimed_model_ids.as_ref())
        .is_some_and(|ids| ids.iter().any(|id| id == model_id))
}

#[derive(Debug, Clone, PartialEq)]
pub enum FreebucksRowIntent {
    Allow {
        price: Option<f64>,
        wallet_spend: f64,
    },
    Paywall {
        price: f64,
        wallet_spend: f64,
    },
    Confirm {
        price: Option<f64>,
        wallet_spend: Option<f64>,
        claim_earned: bool,
    },
}

/// Advisory row intent. `None` is a legacy/absent snapshot, `Some(None)` is a
/// wire null (spending consent required before admission).
pub fn freebucks_row_intent(
    freebucks: Option<Option<&FreebuffFreebucksInfo>>,
    model_id: &str,
    active_model_id: Option<&str>,
    now_ms: i64,
) -> FreebucksRowIntent {
    let meter = get_freebuff_model_meter(Some(model_id), freebucks, None, None, now_ms);
    let price = meter.budget.as_ref().map(|budget| budget.price);
    if Some(model_id) == active_model_id {
        return FreebucksRowIntent::Allow {
            price,
            wallet_spend: 0.0,
        };
    }
    if let Some(None) = freebucks {
        return FreebucksRowIntent::Confirm {
            price: None,
            wallet_spend: None,
            claim_earned: false,
        };
    }
    let Some(info) = freebucks.flatten() else {
        return FreebucksRowIntent::Allow {
            price,
            wallet_spend: 0.0,
        };
    };
    let Some(price) = price else {
        return FreebucksRowIntent::Allow {
            price: None,
            wallet_spend: 0.0,
        };
    };
    if !meter.can_start {
        return FreebucksRowIntent::Paywall {
            price,
            wallet_spend: 0.0,
        };
    }
    if info.spend_without_asking == Some(true) {
        return FreebucksRowIntent::Allow {
            price: Some(price),
            wallet_spend: 0.0,
        };
    }
    if info.balance < price && info.quota_exempt == Some(true) {
        return FreebucksRowIntent::Allow {
            price: Some(price),
            wallet_spend: 0.0,
        };
    }
    let wallet_spend = (price - info.daily.remaining).max(0.0);
    if info.balance < price {
        return FreebucksRowIntent::Confirm {
            price: Some(price),
            wallet_spend: Some(wallet_spend),
            claim_earned: true,
        };
    }
    if active_model_id.is_some() || wallet_spend > 0.0 {
        FreebucksRowIntent::Confirm {
            price: Some(price),
            wallet_spend: Some(wallet_spend),
            claim_earned: false,
        }
    } else {
        FreebucksRowIntent::Allow {
            price: Some(price),
            wallet_spend,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FreebucksSendWalletSpend {
    pub price: f64,
    pub wallet_spend: f64,
    pub affordable: bool,
}

pub fn freebucks_send_wallet_spend(
    freebucks: Option<&FreebuffFreebucksInfo>,
    model_id: &str,
    section: Option<&str>,
    now_ms: i64,
) -> Option<FreebucksSendWalletSpend> {
    let freebucks = freebucks?;
    let info = apply_freebucks_price_changes(freebucks, now_ms);
    let quoted = info.prices.get(model_id).copied();
    let (price, _) = freebucks_row_price(Some(&info), model_id, quoted, section);
    let price = price?;
    let affordable = info.quota_exempt == Some(true)
        || info.balance + info.claimable_grant_freebucks.unwrap_or(0.0) >= price;
    if info.spend_without_asking == Some(true) {
        return Some(FreebucksSendWalletSpend {
            price,
            wallet_spend: 0.0,
            affordable,
        });
    }
    if info.quota_exempt == Some(true) && info.balance < price {
        return Some(FreebucksSendWalletSpend {
            price,
            wallet_spend: 0.0,
            affordable,
        });
    }
    Some(FreebucksSendWalletSpend {
        price,
        wallet_spend: (price - info.daily.remaining.max(0.0)).max(0.0),
        affordable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freebuff_session_pools::FreebuffFreebucksWindow;
    use std::collections::BTreeMap;

    fn info() -> FreebuffFreebucksInfo {
        FreebuffFreebucksInfo {
            balance: 10.0,
            daily: FreebuffFreebucksWindow {
                limit: 10.0,
                spent: 5.0,
                remaining: 5.0,
                reset_at: String::new(),
                ..Default::default()
            },
            prices: BTreeMap::from([("m".into(), 10.0)]),
            ..Default::default()
        }
    }

    #[test]
    fn plan_required_uses_server_verdict_first() {
        let mut info = info();
        info.plan_required_model_ids = Some(vec!["m".into()]);
        assert!(freebuff_plan_required("m", false, Some(&info), None));
        assert!(!freebuff_plan_required("m", true, Some(&info), None));
        assert!(freebuff_plan_required(
            "openai/gpt-6-luna",
            false,
            None,
            Some("limited")
        ));
    }

    #[test]
    fn row_intent_and_wallet_spend() {
        let info = info();
        assert_eq!(
            freebucks_row_intent(Some(Some(&info)), "m", None, 0),
            FreebucksRowIntent::Confirm {
                price: Some(10.0),
                wallet_spend: Some(5.0),
                claim_earned: false,
            }
        );
        assert_eq!(
            freebucks_row_intent(Some(None), "m", None, 0),
            FreebucksRowIntent::Confirm {
                price: None,
                wallet_spend: None,
                claim_earned: false,
            }
        );
        let spend = freebucks_send_wallet_spend(Some(&info), "m", None, 0).unwrap();
        assert_eq!(spend.wallet_spend, 5.0);
        assert!(spend.affordable);
    }
}
