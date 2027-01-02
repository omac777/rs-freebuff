//! Approved product brands for individual agentic campaigns.
//! Ported from `common/src/ads/agentic-sponsor-name.ts`.

pub const AGENTIC_SPONSOR_NAMES: &[(&str, &str)] = &[(
    "b6765b87-46a7-48ff-a810-6cf631b1cff9",
    "Splain",
)];

pub fn agentic_sponsor_name(campaign_id: &str, advertiser_name: &str) -> String {
    AGENTIC_SPONSOR_NAMES
        .iter()
        .find(|(id, _)| *id == campaign_id)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| advertiser_name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sponsor_name_overrides_only_known_campaign() {
        assert_eq!(
            agentic_sponsor_name("b6765b87-46a7-48ff-a810-6cf631b1cff9", "Other"),
            "Splain"
        );
        assert_eq!(agentic_sponsor_name("unknown", "Other"), "Other");
    }
}
