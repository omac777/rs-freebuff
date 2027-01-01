//! Analytics event allowlist and log-payload conversion.
//! Ported from `common/src/util/analytics-log.ts`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use serde_json::{Map, Value, json};

pub const ANALYTICS_EVENTS: &[&str] = &[
    "project_contribution_viewed",
    "project_contribution_choice_saved",
    "message_sent",
    "freebuff.product_funnel_step",
    "project_event",
    "product_active_minute",
    "cloud_feature_used",
    "cli.app_launched",
    "cli.fingerprint_generated",
    "cli.change_directory",
    "cli.invalid_command",
    "cli.knowledge_file_updated",
    "cli.login",
    "cli.login_started",
    "cli.login_failed",
    "cli.login_timeout",
    "cli.login_aborted",
    "cli.slash_menu_activated",
    "cli.slash_command_used",
    "cli.terminal_broker_spawn_failed",
    "cli.terminal_watchdog_failed",
    "cli.terminal_command_completed",
    "cli.helper_process_flood",
    "cli.helper_outlived_parent",
    "cli.update_codebuff_failed",
    "cli.fatal_crash",
    "cli.feedback_button_hovered",
    "cli.followup_clicked",
    "cli.suggested_prompt_shown",
    "cli.suggested_prompt_clicked",
    "cli.inline_ad_slot_eligible",
    "backend.advisory_lock_contention",
    "backend.transaction_retry_threshold_exceeded",
    "web.signup",
    "auth.login_started",
    "auth.logout_completed",
    "cookie_consent.accepted",
    "cookie_consent.declined",
    "codebuff.referrer_attributed",
    "home.testimonial_clicked",
    "demo_terminal.command_executed",
    "demo_terminal.help_viewed",
    "demo_terminal.theme_changed",
    "toast.shown",
    "api.agent_run_validation_error",
    "api.agent_run_creation_error",
    "api.agent_run_completion_error",
    "api.me_validation_error",
    "api.chat_completions_auth_error",
    "api.chat_completions_validation_error",
    "api.chat_completions_generation_started",
    "api.chat_completions_error",
    "api.usage_auth_error",
    "api.web_search_auth_error",
    "api.web_search_validation_error",
    "api.web_search_error",
    "api.web_search_rate_limited",
    "api.web_fetch_auth_error",
    "api.web_fetch_rate_limited",
    "api.web_fetch_validation_error",
    "api.web_fetch_error",
    "api.listings_auth_error",
    "api.listings_rate_limited",
    "api.listings_validation_error",
    "api.docs_search_request",
    "api.docs_search_auth_error",
    "api.docs_search_validation_error",
    "api.docs_search_error",
    "api.docs_search_rate_limited",
    "api.client_events_auth_error",
    "api.client_events_validation_error",
    "api.gravity_index_request",
    "api.gravity_index_auth_error",
    "api.gravity_index_validation_error",
    "api.gravity_index_error",
    "api.gravity_index_rate_limited",
    "api.feedback_submitted",
    "api.feedback_auth_error",
    "api.feedback_validation_error",
    "feedback.item_ingested",
    "feedback.received",
    "api.logs_ingest_auth_error",
    "api.logs_ingest_validation_error",
    "api.logs_ingest_rate_limited",
    "api.ads_auth_error",
    "ads.fetch_completed",
    "ads.impression_recorded",
    "ads.clicked",
    "ads.first_party_decision",
    "ads.first_party_settlement",
    "ads.gravity_revenue_daily",
    "ads.gravity_reconciliation_daily",
    "ads.first_party_view_ack",
    "ads.dock_expanded",
    "ads.dock_collapsed",
    "advertiser.landing_viewed",
    "advertiser.landing_cta_clicked",
    "advertiser.expert_form_opened",
    "advertiser.expert_form_submitted",
    "advertiser.expert_form_failed",
    "advertiser.signed_in",
    "advertiser.campaign_preview_accepted",
    "advertiser.card_setup_completed",
    "advertiser.campaign_submitted",
    "advertiser.signup_started",
    "advertiser.signup_submitted",
    "advertiser.signup_failed",
    "advertiser.email_verified",
    "advertiser.email_verify_failed",
    "advertiser.agreement_accepted",
    "advertiser.onboarding_step_viewed",
    "advertiser.campaign_prefill_failed",
    "advertiser.campaign_type_selected",
    "advertiser.builder_opened",
    "advertiser.builder_section_touched",
    "advertiser.builder_preview_switched",
    "advertiser.builder_validation_failed",
    "advertiser.builder_abandoned",
    "advertiser.campaign_saved",
    "advertiser.target_cost_guidance_shown",
    "advertiser.target_cost_saved",
    "advertiser.campaign_save_failed",
    "advertiser.creative_saved",
    "advertiser.campaign_lifecycle_action",
    "advertiser.topup_opened",
    "advertiser.topup_checkout_started",
    "advertiser.topup_checkout_failed",
    "advertiser.card_setup_started",
    "advertiser.card_setup_failed",
    "advertiser.api_key_created",
    "advertiser.member_invited",
    "paid_api.page_viewed",
    "paid_api.checkout_started",
    "paid_api.card_setup_started",
    "paid_api.auto_topup_changed",
    "paid_api.key_created",
    "paid_api.key_revoked",
    "paid_api.funded",
    "advertiser.created",
    "advertiser.campaign_approved",
    "advertiser.campaign_rejected",
    "advertiser.campaign_changes_requested",
    "api.token_count_auth_error",
    "api.token_count_validation_error",
    "freebuff.referrer_attributed",
    "freebuff.referral.redeemed",
    "freebuff.referral.redeem_failed",
    "freebuff.referral.sock_signal",
    "freebuff.referral.activated",
    "freebuff.theme_referral_prompt",
    "freebuff.artifact_usage",
    "freebuff.inline_visual",
    "freebuff.companion",
    "freebuff.turn_action_outcome",
    "freebuff.streak.opened",
    "freebuff.dictation.outcome",
    "freebuff.notification_inbox",
    "freebuff.xp.claimed",
    "freebuff.xp.quest_opened",
    "freebuff.ban_appeal.outcome",
    "freebuff.integrations_page",
    "freebuff.get_started_viewed",
    "freebuff.get_started_sign_in_clicked",
    "freebuff.get_started_signed_in",
    "freebuff.email_auth",
    "freebuff.auth_step",
    "freebuff.get_started_eligibility_resolved",
    "freebuff.get_started_connect_github_clicked",
    "freebuff.get_started_web_clicked",
    "freebuff.start_viewed",
    "freebuff.start_sign_in_clicked",
    "freebuff.start_signed_in",
    "freebuff.start_handoff_exposed",
    "freebuff.start_handoff_clicked",
    "freebuff.start_handoff_email_result",
    "freebuff.start_android_store_clicked",
    "freebuff.start_ios_store_clicked",
    "freebuff.start_browser_clicked",
    "freebuff.start_chrome_handoff",
    "freebuff.chat_title_generated",
    "api.freebuff_title_rate_limited",
    "api.freebuff_quick_status_rate_limited",
    "freebuff.cli_install_command_copied",
    "freebuff.enterprise_contact_submitted",
    "freebuff.desktop_download_clicked",
    "freebuff.desktop_welcome_viewed",
    "freebuff.desktop_welcome_exited",
    "freebuff.mobile_app_clicked",
    "mobile.app_opened",
    "freebuff.mobile_ad_acquisition",
    "mobile.review_prompt",
    "mobile.push_tapped",
    "mobile.feature_used",
    "mobile.crash_report",
    "freebuff.web_gate_redirect_clicked",
    "freebuff.web_onboarding_step",
    "freebuff.web_onboarding_finished",
    "$set",
    "freebuff.web_tour_step",
    "freebuff.web_tour_finished",
    "freebuff.cloud_connect_repo_clicked",
    "freebuff.cloud_blank_project_clicked",
    "freebuff.home_install_command_copied",
    "freebuff.home_github_clicked",
    "freebuff.home_install_guide_expanded",
    "freebuff.home_faq_opened",
    "freebuff.store_category_selected",
    "freebuff.store_product_clicked",
    "freebuff.store_product_viewed",
    "freebuff.store_option_selected",
    "freebuff.store_photo_selected",
    "freebuff.store_add_to_cart",
    "freebuff.store_cart_opened",
    "freebuff.store_cart_quantity_changed",
    "freebuff.store_cart_item_removed",
    "freebuff.store_checkout_started",
    "freebuff.store_faq_opened",
    "freebuff.home_hero_surface_chosen",
    "freebuff.home_savings_cta_clicked",
    "freebuff.attributed",
    "freebuff.affiliate.signup",
    "freebuff.affiliate.activation",
    "freebuff.reddit_funnel.login",
    "freebuff.reddit_funnel.sign_up",
    "freebuff.reddit_funnel.first_prompt",
    "freebuff.reddit_funnel.retention_1d",
    "freebuff.reddit_funnel.retention_7d",
    "freebuff.reddit_funnel.retention_24d",
    "freebuff.reddit_funnel.gravity_ad_click",
    "freebuff.chat_ads.experiment_exposed",
    "freebuff.chat_ads.ad_shown",
    "display_ad_clicked",
    "buffy_ad_clicked",
    "agentic_ad_accepted",
    "advertiser_replay_started",
    "desktop.app_launched",
    "desktop.login_started",
    "desktop.login",
    "desktop.login_failed",
    "desktop.logout",
    "desktop.thread_created",
    "desktop.thread_titled",
    "desktop.project_opened",
    "desktop.project_created",
    "desktop.turn_completed",
    "desktop.funnel_step",
    "desktop.acquisition_step",
    "desktop.failed_turn_recovery",
    "desktop.harness_changed",
    "desktop.model_changed",
    "desktop.skill_run",
    "desktop.feature_used",
    "desktop.project_understanding",
    "desktop.codex_resolution",
    "desktop.ad_shown",
    "desktop.ad_density",
    "ads.showcase_presented",
    "desktop.ad_clicked",
    "display_ads.impression",
    "display_ads.click",
    "display_ads.dismiss",
    "display_ads.restore",
    "display_ads.action",
    "desktop.turn_stalled",
    "desktop.turn_background_wait",
    "desktop.event_loop_health",
    "desktop.delivery_conflict_changed",
    "desktop.helper_process_flood",
    "desktop.branch_switch",
    "common.flush_failed",
];

fn analytics_events() -> &'static BTreeSet<&'static str> {
    static SET: OnceLock<BTreeSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| ANALYTICS_EVENTS.iter().copied().collect())
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackableAnalyticsPayload {
    pub event: String,
    pub user_id: String,
    pub properties: Value,
}

fn string_or_none(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn get_user_id(record: &Map<String, Value>, fallback_user_id: Option<&str>) -> Option<String> {
    string_or_none(record.get("userId"))
        .or_else(|| string_or_none(record.get("user_id")))
        .or_else(|| {
            record
                .get("user")
                .and_then(Value::as_object)
                .and_then(|user| string_or_none(user.get("id")))
        })
        .or_else(|| fallback_user_id.map(str::to_string))
}

pub fn get_analytics_event_id(data: Option<&Value>) -> Option<String> {
    let event_id = data?.as_object()?.get("eventId")?.as_str()?;
    analytics_events()
        .contains(event_id)
        .then(|| event_id.to_string())
}

pub fn to_trackable_analytics_payload(
    data: Option<&Value>,
    level: &str,
    msg: &str,
    fallback_user_id: Option<&str>,
) -> Option<TrackableAnalyticsPayload> {
    let record = data?.as_object()?;
    let event_id = get_analytics_event_id(data)?;
    let user_id = get_user_id(record, fallback_user_id)?;
    let mut properties = record.clone();
    properties.insert("level".to_string(), json!(level));
    properties.insert("msg".to_string(), json!(msg));
    Some(TrackableAnalyticsPayload {
        event: event_id,
        user_id,
        properties: Value::Object(properties),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_event_builds_payload() {
        let data = json!({"eventId": "message_sent", "userId": "u1", "count": 2});
        let payload = to_trackable_analytics_payload(Some(&data), "info", "sent", None)
            .expect("payload");
        assert_eq!(payload.event, "message_sent");
        assert_eq!(payload.user_id, "u1");
        assert_eq!(payload.properties.get("level"), Some(&json!("info")));
    }

    #[test]
    fn unknown_event_is_rejected() {
        let data = json!({"eventId": "not.an.event", "userId": "u1"});
        assert!(get_analytics_event_id(Some(&data)).is_none());
    }
}
