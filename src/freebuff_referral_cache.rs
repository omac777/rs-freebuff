//! Process-wide referral cache per access tier.
//!
//! Port of `cli/src/utils/freebuff-referral-cache.ts`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffReferralInfo {
    pub code: String,
    #[serde(default)]
    pub referrer_name: Option<String>,
    #[serde(default)]
    pub qualified_count: i64,
    #[serde(default)]
    pub weekly_sessions_remaining: Option<i64>,
    #[serde(default)]
    pub reset_at: Option<String>,
    #[serde(default)]
    pub github_linked: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ReferralCache {
    referral_by_access_tier: BTreeMap<String, FreebuffReferralInfo>,
}

impl ReferralCache {
    pub fn remember(
        &mut self,
        access_tier: Option<&str>,
        session_status: Option<&str>,
        referral: Option<FreebuffReferralInfo>,
    ) {
        let Some(access_tier) = access_tier else {
            return;
        };
        if let Some(referral) = referral {
            self.referral_by_access_tier
                .insert(access_tier.to_string(), referral);
        } else if session_status == Some("none") {
            self.referral_by_access_tier.remove(access_tier);
        }
    }

    pub fn get_cached(&self, access_tier: Option<&str>) -> Option<FreebuffReferralInfo> {
        access_tier.and_then(|tier| self.referral_by_access_tier.get(tier).cloned())
    }

    pub fn clear(&mut self) {
        self.referral_by_access_tier.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_per_tier_and_clears_on_clean_none() {
        let mut cache = ReferralCache::default();
        let referral = FreebuffReferralInfo {
            code: "abc".into(),
            github_linked: true,
            ..Default::default()
        };
        cache.remember(Some("full"), Some("none"), Some(referral.clone()));
        cache.remember(Some("full"), Some("active"), None);
        assert_eq!(cache.get_cached(Some("full")), Some(referral));
        cache.remember(Some("full"), Some("none"), None);
        assert_eq!(cache.get_cached(Some("full")), None);
        cache.remember(None, Some("none"), None);
        cache.clear();
    }
}
