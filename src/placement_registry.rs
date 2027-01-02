//! The placements ad rail registry and metric dictionary.
//! Ported from `common/src/constants/freebuff-placements.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::android_placements::{ANDROID_AD_PLACEMENTS, ANDROID_AD_SURFACE};
use crate::buffy_placements::BUFFY_WEB_PLACEMENT_ID;
use crate::display_ad_serving::is_display_ad_serving_live;
use crate::ios_placements::{IOS_AD_PLACEMENTS, IOS_AD_SURFACE};
use crate::placement_aliases::{canonical_placement_id, legacy_placement_id};
use crate::web_desktop_placements::{
    desktop_placement_source, is_web_desktop_placement, web_desktop_placement,
};

pub const PLACEMENTS_CONSOLE_ENABLED: bool = true;
pub const MAX_PLACEMENT_CREATIVES_PER_CAMPAIGN: usize = 25;
pub const PLACEMENT_PREVIEW_WIDTHS: &[u32] = &[48, 80, 100];
pub const ACTIVATION_ATTRIBUTION_WINDOW_DAYS: u32 = 30;
pub const ATTRIBUTION_WINDOW_COPY: &str =
    "Activation counts within 30 days of the click";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementFormat {
    Inline,
    Showcase,
    Partner,
    Billboard,
    Branded,
    Bubble,
}

impl PlacementFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            PlacementFormat::Inline => "inline",
            PlacementFormat::Showcase => "showcase",
            PlacementFormat::Partner => "partner",
            PlacementFormat::Billboard => "billboard",
            PlacementFormat::Branded => "branded",
            PlacementFormat::Bubble => "bubble",
        }
    }
}

pub const PLACEMENT_FORMATS: &[&str] = &[
    "inline",
    "showcase",
    "partner",
    "billboard",
    "branded",
    "bubble",
];

pub fn is_catalog_placement_format(format: &str) -> bool {
    format != "branded"
        && format != "bubble"
        && PLACEMENT_FORMATS.contains(&format)
}

pub const SPONSOR_BREAK_FORMATS: &[&str] = &["showcase"];

pub fn is_sponsor_break_format(format: &str) -> bool {
    SPONSOR_BREAK_FORMATS.contains(&format)
}

pub fn is_partner_format(format: &str) -> bool {
    format == "partner"
}

pub fn is_branded_format(format: &str) -> bool {
    format == "branded"
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementSlot {
    pub id: &'static str,
    pub surface: &'static str,
    pub available: bool,
    pub format: PlacementFormat,
}

fn original_slots(live: &HashSet<String>) -> Vec<PlacementSlot> {
    let mut slots = Vec::new();
    for slot in IOS_AD_PLACEMENTS {
        slots.push(PlacementSlot {
            id: slot.id,
            surface: IOS_AD_SURFACE,
            available: slot.available,
            format: PlacementFormat::Inline,
        });
    }
    for slot in ANDROID_AD_PLACEMENTS {
        slots.push(PlacementSlot {
            id: slot.id,
            surface: ANDROID_AD_SURFACE,
            available: slot.available,
            format: PlacementFormat::Inline,
        });
    }
    let fixed: &[(&str, &str, bool, PlacementFormat)] = &[
        ("Waiting-Room-1-CLI", "waiting_room", true, PlacementFormat::Inline),
        ("Waiting-Room-2-CLI", "waiting_room", true, PlacementFormat::Inline),
        ("Waiting-Room-3-CLI", "waiting_room", true, PlacementFormat::Inline),
        ("Waiting-Room-4-CLI", "waiting_room", true, PlacementFormat::Inline),
        ("Inline-After-Agent-CLI", "cli_chat", true, PlacementFormat::Inline),
        ("Inline-Link-After-Agent-CLI", "cli_chat", false, PlacementFormat::Inline),
        ("Inline-After-Agent-Desktop", "cli_chat", true, PlacementFormat::Inline),
        ("Inline-Link-After-Agent-Desktop", "cli_chat", false, PlacementFormat::Inline),
        ("Above-Input-Desktop", "cli_chat", true, PlacementFormat::Inline),
        ("Above-Input-CLI", "cli_chat", true, PlacementFormat::Inline),
        ("Desktop-Showcase", "cli_chat", false, PlacementFormat::Showcase),
        ("Desktop-Buffy-Bubble", "cli_chat", false, PlacementFormat::Bubble),
        ("Desktop-Buffy-Bubble-Image", "cli_chat", false, PlacementFormat::Bubble),
        ("Desktop-Buffy-Bubble-Carousel", "cli_chat", false, PlacementFormat::Bubble),
        ("Desktop-Partner-Skill-Picker", "cli_chat", false, PlacementFormat::Partner),
        ("Desktop-Partner-Composer-PR", "cli_chat", false, PlacementFormat::Partner),
        ("CLI-Partner-Composer-PR", "cli_chat", false, PlacementFormat::Partner),
        ("CLI-Partner-Slash-Review", "cli_chat", false, PlacementFormat::Partner),
        ("Desktop-Partner-Composer-Launch", "cli_chat", false, PlacementFormat::Partner),
        ("CLI-Partner-Composer-Launch", "cli_chat", false, PlacementFormat::Partner),
        ("Desktop-Billboard-Sidebar", "cli_chat", false, PlacementFormat::Billboard),
        ("Desktop-Billboard-Panel", "cli_chat", false, PlacementFormat::Billboard),
    ];
    for (id, surface, available, format) in fixed {
        slots.push(PlacementSlot {
            id,
            surface,
            available: *available,
            format: *format,
        });
    }
    let branded: &[&str] = &[
        "Desktop-Top-Banner",
        "Desktop-Home-Takeover",
        "Desktop-MCP-Featured",
        "CLI-Splash",
        "CLI-Statusline",
        "CLI-Deals",
    ];
    for id in branded {
        slots.push(PlacementSlot {
            id,
            surface: "cli_chat",
            available: is_display_ad_serving_live(id, live),
            format: PlacementFormat::Branded,
        });
    }
    let web_only: &[(&str, &str)] = &[
        ("Legacy-Inline-After-User-Web", "freebuff_web_chat"),
        ("Legacy-Inline-After-Agent-Web", "freebuff_web_chat"),
        ("Above-Input-Mobile", "chat_assistant"),
    ];
    for (id, surface) in web_only {
        slots.push(PlacementSlot {
            id,
            surface,
            available: true,
            format: PlacementFormat::Inline,
        });
    }
    slots
}

fn build_slots(live: &HashSet<String>) -> Vec<PlacementSlot> {
    let originals = original_slots(live);
    let mut slots = originals.clone();
    for slot in &originals {
        if let Some(web_id) = web_desktop_placement(slot.id) {
            let available = if slot.format == PlacementFormat::Branded {
                is_display_ad_serving_live(web_id, live)
            } else {
                slot.available
            };
            slots.push(PlacementSlot {
                id: web_id,
                surface: "freebuff_web_chat",
                available,
                format: slot.format,
            });
        }
    }
    slots.push(PlacementSlot {
        id: BUFFY_WEB_PLACEMENT_ID,
        surface: "freebuff_web_chat",
        available: true,
        format: PlacementFormat::Inline,
    });
    slots
}

static PLACEMENT_SLOTS: LazyLock<Vec<PlacementSlot>> =
    LazyLock::new(|| build_slots(&HashSet::new()));

/// The registry with a test seam for the live display-ad set.
pub fn placement_slots_with_live(live: &HashSet<String>) -> Vec<PlacementSlot> {
    build_slots(live)
}

pub fn placement_slots() -> &'static [PlacementSlot] {
    &PLACEMENT_SLOTS
}

/// The surface a placement id belongs to, or `None` for an unknown id.
pub fn placement_surface(placement_id: &str) -> Option<&'static str> {
    let canonical = canonical_placement_id(placement_id);
    if let Some(slot) = placement_slots().iter().find(|entry| entry.id == canonical) {
        return Some(slot.surface);
    }
    if Regex::new(r"^CLI-Chat-Inline-\d+$")
        .map(|pattern| pattern.is_match(placement_id))
        .unwrap_or(false)
    {
        return Some("cli_chat");
    }
    None
}

/// The format a placement id renders in.
pub fn placement_format(placement_id: &str) -> PlacementFormat {
    let canonical = canonical_placement_id(placement_id);
    placement_slots()
        .iter()
        .find(|entry| entry.id == canonical)
        .map(|slot| slot.format)
        .unwrap_or(PlacementFormat::Inline)
}

pub fn is_sponsor_break_placement(placement_id: &str) -> bool {
    is_sponsor_break_format(placement_format(placement_id).as_str())
}

pub fn is_partner_placement(placement_id: &str) -> bool {
    is_partner_format(placement_format(placement_id).as_str())
}

pub fn is_branded_placement(placement_id: &str) -> bool {
    is_branded_format(placement_format(placement_id).as_str())
}

pub fn partner_placement_ids() -> Vec<String> {
    placement_slots()
        .iter()
        .filter(|slot| slot.format == PlacementFormat::Partner)
        .map(|slot| slot.id.to_string())
        .collect()
}

pub fn billboard_placement_ids() -> Vec<String> {
    placement_slots()
        .iter()
        .filter(|slot| slot.format == PlacementFormat::Billboard)
        .map(|slot| slot.id.to_string())
        .collect()
}

pub fn branded_placement_ids() -> Vec<String> {
    placement_slots()
        .iter()
        .filter(|slot| slot.format == PlacementFormat::Branded)
        .map(|slot| slot.id.to_string())
        .collect()
}

/// Whether a campaign may target this placement id.
pub fn is_targetable_placement(placement_id: &str, live: &HashSet<String>) -> bool {
    let canonical = canonical_placement_id(placement_id);
    placement_slots().iter().any(|slot| slot.id == canonical)
        && !crate::display_ad_serving::is_dark_display_ad_placement(placement_id, live)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsorBreakCreativeLimits {
    pub title_max_length: usize,
    pub body_max_length: usize,
    pub cta_max_length: usize,
}

pub const SPONSOR_BREAK_CREATIVE_LIMITS: SponsorBreakCreativeLimits =
    SponsorBreakCreativeLimits {
        title_max_length: 28,
        body_max_length: 60,
        cta_max_length: 18,
    };

pub const SPONSOR_BREAK_HERO_ASPECT_RATIO: f64 = 16.0 / 10.0;
pub const SPONSOR_BREAK_HERO_ASPECT_RATIO_TOLERANCE: f64 = 0.1;
pub const SPONSOR_BREAK_HERO_MIN_WIDTH: u32 = 1024;
pub const SPONSOR_BREAK_HERO_MIN_HEIGHT: u32 = 640;
pub const SPONSOR_BREAK_HERO_MAX_BYTES: usize = 1024 * 1024;
pub const SPONSOR_BREAK_HERO_MEDIA_TYPES: &[&str] =
    &["image/png", "image/jpeg", "image/webp"];

pub const TRACKED_LINK_PLACEMENT_ID: &str = "tracked-link";
pub const TRACKED_LINK_SURFACE: &str = "tracked_link";
pub const ORGANIC_LINK_PLACEMENT_ID: &str = "organic-link";

const PLACEMENT_FORMAT_LABELS: &[(&str, &str)] = &[
    ("Desktop-Spotlight", "Desktop — Spotlight"),
    ("Desktop-Spotlight:web", "Web — Spotlight"),
    ("Desktop-Showcase", "Desktop — Showcase"),
    ("Desktop-Buffy-Bubble", "Desktop — Buffy chat bubble"),
    ("Desktop-Buffy-Bubble-Image", "Desktop — Buffy chat image"),
    ("Desktop-Buffy-Bubble-Carousel", "Desktop — Buffy chat carousel"),
    ("Desktop-Intermission", "Desktop — Intermission"),
    ("Desktop-Intermission:web", "Web — Intermission"),
    ("Inline-Link-After-Agent-Desktop", "Desktop — Inline link"),
    ("Inline-Link-After-Agent-CLI", "CLI — Inline link"),
    ("Inline-Link-After-Agent-iOS", "iOS — Inline link"),
    ("Inline-Link-After-Agent-Android", "Android — Inline link"),
    ("Inline-After-Buffy-Web", "Web — Buffy"),
    ("Inline-After-Buffy-iOS", "iOS — Buffy"),
    ("Inline-After-Buffy-Android", "Android — Buffy"),
    ("Above-Input-CLI", "CLI — Dock"),
    ("Desktop-Partner-Skill-Picker", "Desktop — Skill picker"),
    ("Desktop-Partner-Composer-PR", "Desktop — Composer (PR intent)"),
    ("CLI-Partner-Composer-PR", "CLI — Composer (PR intent)"),
    ("CLI-Partner-Slash-Review", "CLI — Slash menu (/review)"),
    ("Desktop-Partner-Composer-Launch", "Desktop — Composer (launch intent)"),
    ("CLI-Partner-Composer-Launch", "CLI — Composer (launch intent)"),
    ("Desktop-Billboard-Sidebar", "Desktop — Sidebar billboard"),
    ("Desktop-Billboard-Panel", "Desktop — Right panel billboard"),
    ("Desktop-Top-Banner", "Desktop — Top banner"),
    ("Desktop-Home-Takeover", "Desktop — New chat takeover"),
    ("Desktop-MCP-Featured", "Desktop — Featured MCP servers"),
    ("CLI-Splash", "CLI — Launch splash"),
    ("CLI-Statusline", "CLI — Statusline"),
    ("CLI-Deals", "CLI — /deals"),
];

/// A human label for any `placement_id`.
pub fn placement_slot_label(placement_id: &str) -> String {
    let canonical = canonical_placement_id(placement_id);
    if canonical == "Desktop-Partner-Skill-Picker:web" {
        return "Web — Command menu".to_string();
    }
    if is_web_desktop_placement(&canonical) {
        let source_label = placement_slot_label(&desktop_placement_source(&canonical));
        if let Some(rest) = source_label.strip_prefix("Desktop — ") {
            return format!("Web — {rest}");
        }
        if let Some(rest) = source_label.strip_prefix("Desktop ") {
            return format!("Web — {rest}");
        }
        return source_label;
    }
    if canonical == TRACKED_LINK_PLACEMENT_ID {
        return "Tracked links".to_string();
    }
    if canonical == ORGANIC_LINK_PLACEMENT_ID {
        return "Organic links".to_string();
    }
    if let Some((_, label)) = PLACEMENT_FORMAT_LABELS
        .iter()
        .find(|(id, _)| *id == canonical)
    {
        return (*label).to_string();
    }
    let named = legacy_placement_id(&canonical).unwrap_or_else(|| canonical.clone());
    let mut parts = named.split('-');
    let Some(head) = parts.next() else {
        return placement_id.to_string();
    };
    if head.is_empty() {
        return placement_id.to_string();
    }
    let head_label = format!(
        "{}{}",
        head.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(),
        head.chars().skip(1).collect::<String>()
    );
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        head_label
    } else {
        format!("{head_label} {}", rest.join(" "))
    }
}

pub const PRIMARY_METRICS: &[&str] =
    &["billableClicks", "activations", "spend", "avgCpc", "avgCpa"];
pub const DIAGNOSTIC_METRICS: &[&str] = &["impressions", "clicks", "ctr", "ecpm"];

pub const PLACEMENT_METRIC_LABELS: &[(&str, &str)] = &[
    ("activations", "Billable activations"),
    ("costPerActivation", "Avg CPA"),
    ("spend", "Spend"),
    ("impressions", "Impressions"),
    ("clicks", "Clicks"),
    ("billableClicks", "Billable"),
    ("ctr", "CTR"),
    ("avgCpc", "Avg CPC"),
    ("avgCpa", "Avg CPA"),
    ("ecpm", "Effective CPM"),
];

#[derive(Debug, Clone, Default)]
pub struct PlacementTotals {
    pub activations: f64,
    pub impressions_served: f64,
    pub impressions_viewed: f64,
    pub clicks: f64,
    pub billable_clicks: f64,
    pub spend_cents: f64,
    pub delivery_spend_cents: f64,
    pub invoiced_value_cents: Option<f64>,
    pub invalid_clicks_credited: Option<f64>,
    pub invalid_traffic_credit_cents: Option<f64>,
}

fn ratio(numerator: f64, denominator: f64) -> Option<f64> {
    if !denominator.is_finite() || denominator <= 0.0 {
        return None;
    }
    Some(numerator / denominator)
}

pub fn ctr(totals: &PlacementTotals) -> Option<f64> {
    ratio(totals.clicks, totals.impressions_viewed)
}

pub fn cost_per_activation(totals: &PlacementTotals) -> Option<f64> {
    ratio(totals.spend_cents, totals.activations).map(|each| each / 100.0)
}

pub fn avg_cpc(totals: &PlacementTotals) -> Option<f64> {
    ratio(totals.spend_cents, totals.billable_clicks).map(|each| each / 100.0)
}

pub fn avg_cpa(totals: &PlacementTotals) -> Option<f64> {
    cost_per_activation(totals)
}

pub fn ecpm(totals: &PlacementTotals) -> Option<f64> {
    ratio(totals.spend_cents, totals.impressions_viewed)
        .map(|each| (each / 100.0) * 1000.0)
}

pub fn spend_usd(totals: &PlacementTotals) -> f64 {
    totals.spend_cents / 100.0
}

pub const AD_CAMPAIGN_STATUSES: &[&str] = &[
    "draft",
    "pending_review",
    "rejected",
    "active",
    "paused",
    "ended",
];

pub const PLACEMENT_DISPLAY_STATUSES: &[&str] = &[
    "draft",
    "pending_review",
    "rejected",
    "active",
    "paused",
    "ended",
    "not_funded",
];

pub const PLACEMENT_STATUS_LABELS: &[(&str, &str)] = &[
    ("draft", "Draft"),
    ("pending_review", "In review"),
    ("rejected", "Changes needed"),
    ("active", "Active"),
    ("paused", "Paused"),
    ("ended", "Ended"),
    ("not_funded", "Not serving"),
];

/// A campaign's state as an advertiser reads it.
pub fn placement_display_status(status: &str, billing_active: bool) -> String {
    if status == "active" && !billing_active {
        "not_funded".to_string()
    } else {
        status.to_string()
    }
}

pub fn is_serving(status: &str, billing_active: bool) -> bool {
    status == "active" && billing_active
}

pub const NOT_SERVING_REASONS: &[&str] = &[
    "awaiting_review",
    "rejected",
    "balance_empty",
    "not_funded",
    "paused",
    "flight_ended",
    "no_creatives",
    "daily_cap_spent",
    "total_budget_spent",
];

pub const NOT_SERVING_COPY: &[(&str, &str, Option<&str>)] = &[
    ("awaiting_review", "Awaiting review before this campaign can start serving", None),
    ("rejected", "Every creative was rejected — edit them to resume", Some("Edit creatives")),
    ("balance_empty", "Not serving — your balance reached zero", Some("Top up")),
    ("not_funded", "Approved, but not funded yet", Some("Add funds")),
    ("paused", "Paused — resume to start serving again", Some("Resume")),
    ("flight_ended", "This campaign reached its end date", None),
    ("no_creatives", "No approved creatives to serve", Some("Add a creative")),
    (
        "daily_cap_spent",
        "Paused for today — daily cap reached, resumes at midnight PT",
        Some("Raise daily cap"),
    ),
    (
        "total_budget_spent",
        "This campaign spent its total budget",
        Some("Raise total budget"),
    ),
];

pub const UNDERSPEND_REASONS: &[&str] = &[
    "no_inventory",
    "review_hold",
    "balance_empty",
    "paused",
    "flight_ended",
];

pub const UNDERSPEND_COPY: &[(&str, &str)] = &[
    ("no_inventory", "no matching inventory"),
    ("review_hold", "held for review"),
    ("balance_empty", "balance reached zero"),
    ("paused", "campaign paused"),
    ("flight_ended", "flight ended"),
];

pub const OVERSHOOT_POLICY_COPY: &str =
    "You are never billed above your daily cap or total budget.";

pub const PLACEMENT_DAILY_CAP_MIN_CENTS: i64 = 5_000;
pub const PLACEMENT_DAILY_CAP_MAX_CENTS: i64 = 500_000;
pub const PLACEMENT_DAILY_CAP_DEFAULT_CENTS: i64 = 20_000;
pub const PLACEMENT_DAILY_CAP_MIN_ERROR: &str =
    "Daily budget must be at least $50.";

pub fn clamp_placement_daily_cap_cents(cents: f64) -> i64 {
    if !cents.is_finite() {
        return PLACEMENT_DAILY_CAP_DEFAULT_CENTS;
    }
    (cents.round() as i64).clamp(
        PLACEMENT_DAILY_CAP_MIN_CENTS,
        PLACEMENT_DAILY_CAP_MAX_CENTS,
    )
}

static PLACEMENT_DAILY_CAP_LADDER: LazyLock<Vec<i64>> = LazyLock::new(|| {
    let bands: [(i64, i64); 4] = [
        (10_000, 500),
        (50_000, 2_500),
        (100_000, 10_000),
        (PLACEMENT_DAILY_CAP_MAX_CENTS, 50_000),
    ];
    let mut values = vec![PLACEMENT_DAILY_CAP_MIN_CENTS];
    for (through, step) in bands {
        let mut cents = *values.last().expect("non-empty ladder");
        while cents < through {
            cents = through.min(cents + step);
            values.push(cents);
        }
    }
    values
});

pub fn placement_daily_cap_ladder() -> &'static [i64] {
    &PLACEMENT_DAILY_CAP_LADDER
}

pub fn placement_daily_cap_ladder_index(cents: f64) -> usize {
    let target = clamp_placement_daily_cap_cents(cents);
    let ladder = placement_daily_cap_ladder();
    let mut best = 0;
    for (index, rung) in ladder.iter().enumerate().skip(1) {
        if (rung - target).abs() < (ladder[best] - target).abs() {
            best = index;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffy_placements::{BUFFY_AD_TEXT_MAX_LENGTH, is_buffy_placement};

    #[test]
    fn registry_has_originals_mirrors_and_buffy_web() {
        let slots = placement_slots();
        assert!(slots.iter().any(|slot| slot.id == "Above-Input-Desktop"));
        assert!(slots.iter().any(|slot| slot.id == "Above-Input-Web"));
        assert!(slots.iter().any(|slot| slot.id == "Inline-After-Buffy-Web"));
        assert!(!slots.iter().any(|slot| slot.id == "Desktop-Agentic"));
        assert_eq!(
            placement_surface("CLI-Chat-Inline-3"),
            Some("cli_chat")
        );
        assert_eq!(placement_surface("Desktop-Below-Chat"), Some("cli_chat"));
        assert_eq!(placement_surface("Unknown"), None);
        assert_eq!(placement_format("Desktop-Showcase").as_str(), "showcase");
        assert_eq!(placement_format("Unknown").as_str(), "inline");
        assert!(is_sponsor_break_placement("Desktop-Showcase:web"));
        assert!(is_partner_placement("CLI-Partner-Slash-Review"));
        assert!(is_branded_placement("Desktop-Top-Banner:web"));
        assert_eq!(partner_placement_ids().len(), 6);
        assert_eq!(billboard_placement_ids().len(), 4);
        assert_eq!(branded_placement_ids().len(), 13);
    }

    #[test]
    fn labels_follow_ts_rules() {
        assert_eq!(placement_slot_label("Above-Input-CLI"), "CLI — Dock");
        assert_eq!(
            placement_slot_label("Desktop-Partner-Skill-Picker:web"),
            "Web — Command menu"
        );
        assert_eq!(
            placement_slot_label("Desktop-Showcase:web"),
            "Web — Showcase"
        );
        assert_eq!(placement_slot_label("tracked-link"), "Tracked links");
        assert_eq!(placement_slot_label("waiting-room-1"), "Waiting room 1");
        assert_eq!(
            placement_slot_label("Chat-Below-Chat-Rotating"),
            "Chat Below Chat Rotating"
        );
    }

    #[test]
    fn metrics_and_caps_match_contract() {
        let totals = PlacementTotals {
            billable_clicks: 10.0,
            impressions_viewed: 1000.0,
            clicks: 20.0,
            spend_cents: 5000.0,
            ..PlacementTotals::default()
        };
        assert_eq!(ctr(&totals), Some(0.02));
        assert_eq!(avg_cpc(&totals), Some(5.0));
        assert_eq!(ecpm(&totals), Some(5.0));
        assert_eq!(spend_usd(&totals), 50.0);
        assert_eq!(cost_per_activation(&PlacementTotals::default()), None);
        assert_eq!(clamp_placement_daily_cap_cents(f64::NAN), 20_000);
        assert_eq!(clamp_placement_daily_cap_cents(1.0), 5_000);
        assert_eq!(clamp_placement_daily_cap_cents(9e7), 500_000);
        let ladder = placement_daily_cap_ladder();
        assert_eq!(ladder.first(), Some(&5_000));
        assert_eq!(ladder.last(), Some(&500_000));
        assert_eq!(placement_daily_cap_ladder_index(5_000.0), 0);
        assert_eq!(
            placement_display_status("active", false),
            "not_funded"
        );
        assert!(is_serving("active", true));
        assert!(!is_serving("active", false));
        assert_eq!(
            BUFFY_AD_TEXT_MAX_LENGTH,
            200
        );
        assert!(is_buffy_placement(Some("Inline-After-Buffy-Web")));
    }
}
