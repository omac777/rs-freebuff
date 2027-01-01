//! Analytics mirror and PostHog denylists.
//! Ported from `common/src/util/log-mirror.ts`.

pub const AXIOM_MIRROR_DENYLIST: &[&str] = &[
    "$snapshot",
    "$autocapture",
    "$heatmap",
    "$$heatmap",
    "$web_vitals",
    "$pageleave",
    "product_active_minute",
];

pub const POSTHOG_DENYLIST: &[&str] = &[
    "ads.impression_recorded",
    "cli.helper_process_flood",
    "desktop.helper_process_flood",
    "desktop.event_loop_health",
    "desktop.shell_gone",
    "desktop.ad_shown",
    "desktop.ad_density",
    "cloud_chat_stream_stage",
    "desktop.shell_lifetime_recovered",
    "desktop.auth_storage",
    "desktop.orchestrator_restart",
    "hook.ran",
    "freebuff.chat_ads.ad_shown",
    "freebuff.chat_title_generated",
    "freebuff.companion",
    "freebuff.notification_inbox",
    "freebuff.attributed",
    "freebuff.reddit_funnel.login",
    "freebuff.reddit_funnel.sign_up",
    "freebuff.reddit_funnel.first_prompt",
    "freebuff.reddit_funnel.retention_1d",
    "freebuff.reddit_funnel.retention_7d",
    "freebuff.reddit_funnel.retention_24d",
    "freebuff.reddit_funnel.gravity_ad_click",
    "cli.fingerprint_generated",
    "api.chat_completions_auth_error",
    "api.chat_completions_validation_error",
    "api.logs_ingest_auth_error",
    "api.logs_ingest_validation_error",
    "api.usage_auth_error",
    "api.ads_auth_error",
    "api.web_search_rate_limited",
    "api.web_fetch_rate_limited",
    "api.web_fetch_error",
    "api.gravity_index_request",
];

pub fn should_mirror_analytics_event(event_name: Option<&str>) -> bool {
    match event_name {
        None | Some("") => true,
        Some(name) => !AXIOM_MIRROR_DENYLIST.contains(&name),
    }
}

pub fn should_send_to_posthog(event_name: Option<&str>) -> bool {
    match event_name {
        None | Some("") => true,
        Some(name) => !POSTHOG_DENYLIST.contains(&name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_is_not_mirrored() {
        assert!(!should_mirror_analytics_event(Some("$snapshot")));
        assert!(should_mirror_analytics_event(Some("message_sent")));
    }

    #[test]
    fn gravity_request_is_not_sent_to_posthog() {
        assert!(!should_send_to_posthog(Some("api.gravity_index_request")));
        assert!(should_send_to_posthog(None));
    }
}
