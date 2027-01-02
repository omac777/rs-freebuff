//! Saved Buffy ad snapshot validation and link expiry.
//! Ported from `common/src/ads/buffy-history.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::buffy_bubble::buffy_bubble_web_placement_ids;
use crate::buffy_placements::BUFFY_PLACEMENT_SOURCES;
use crate::mobile_placements::is_mobile_ad_placement;

pub const BUFFY_AD_BODY_MAX: usize = 48 * 1024;

static CREATIVE_IMAGE_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^/api/ads/first-party/creative-image/[0-9a-fA-F-]{36}$")
        .expect("creative image path pattern valid")
});
static TRACKING_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^/api/(?:ads/first-party/(?:click|impression)|gravity/(?:click|impression))/[A-Za-z0-9._~%!()*'/-]+(?:\?card=[0-4])?$",
    )
    .expect("tracking path pattern valid")
});

fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_https_clean_url(value: &str) -> bool {
    if js_len(value) > 4096 {
        return false;
    }
    let Ok(parsed) = Url::parse(value) else {
        return false;
    };
    parsed.scheme() == "https" && parsed.username().is_empty() && parsed.password().is_none()
}

fn valid_image_url(value: &str) -> bool {
    CREATIVE_IMAGE_PATH.is_match(value) || is_https_clean_url(value)
}

fn valid_tracking_url(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    if is_https_clean_url(value) {
        return true;
    }
    js_len(value) <= 8192 && TRACKING_PATH.is_match(value)
}

fn placement_ids() -> Vec<String> {
    let mut ids: Vec<String> = BUFFY_PLACEMENT_SOURCES
        .iter()
        .map(|(placement, _)| (*placement).to_string())
        .collect();
    for id in buffy_bubble_web_placement_ids() {
        ids.push(id.to_string());
    }
    ids
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuffyHistoryAdCard {
    pub position: u32,
    pub title: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_url: Option<String>,
    pub image_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuffyHistoryAdInput {
    pub placement_id: String,
    pub provider: String,
    pub title: String,
    pub ad_text: String,
    pub cta: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brand_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sponsor_name: Option<String>,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imp_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hero_image_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cards: Option<Vec<BuffyHistoryAdCard>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuffyHistoryAd {
    #[serde(flatten)]
    pub ad: BuffyHistoryAdInput,
    pub saved_at: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SavedBuffyAd {
    pub ad: BuffyHistoryAd,
    pub created: bool,
}

fn optional_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
    max: usize,
    issues: &mut Vec<String>,
) -> Option<Option<String>> {
    match object.get(key) {
        None => Some(None),
        Some(Value::String(text)) if js_len(text) <= max => Some(Some(text.clone())),
        Some(_) => {
            issues.push(format!("{key}: invalid string"));
            None
        }
    }
}

fn required_trimmed_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
    max: usize,
    issues: &mut Vec<String>,
) -> String {
    match object.get(key) {
        Some(Value::String(text)) if js_len(text) <= max => text.clone(),
        _ => {
            issues.push(format!("{key}: invalid string"));
            String::new()
        }
    }
}

fn optional_url(
    object: &serde_json::Map<String, Value>,
    key: &str,
    validator: fn(&str) -> bool,
    issues: &mut Vec<String>,
) -> Option<String> {
    match object.get(key) {
        None => None,
        Some(Value::String(text)) if validator(text) => Some(text.clone()),
        Some(_) => {
            issues.push(format!("{key}: invalid url"));
            None
        }
    }
}

fn parse_cards(
    object: &serde_json::Map<String, Value>,
    issues: &mut Vec<String>,
) -> Option<Vec<BuffyHistoryAdCard>> {
    let value = object.get("cards")?;
    let Some(items) = value.as_array() else {
        issues.push("cards: expected array".to_string());
        return None;
    };
    if items.len() > 5 {
        issues.push("cards: too many cards".to_string());
        return None;
    }
    let mut cards = Vec::with_capacity(items.len());
    for item in items {
        let Some(card) = item.as_object() else {
            issues.push("cards: expected object".to_string());
            continue;
        };
        let position = match card.get("position").and_then(Value::as_f64) {
            Some(number)
                if number.fract() == 0.0 && (0.0..=4.0).contains(&number) =>
            {
                number as u32
            }
            _ => {
                issues.push("cards.position: invalid".to_string());
                0
            }
        };
        let title = required_trimmed_string(card, "title", 300, issues);
        let url = match card.get("url").and_then(Value::as_str) {
            Some(text) if is_https_clean_url(text) => text.to_string(),
            _ => {
                issues.push("cards.url: invalid url".to_string());
                String::new()
            }
        };
        let click_url = optional_url(card, "clickUrl", valid_tracking_url, issues);
        let image_url = match card.get("imageUrl").and_then(Value::as_str) {
            Some(text) if valid_image_url(text) => text.to_string(),
            _ => {
                issues.push("cards.imageUrl: invalid url".to_string());
                String::new()
            }
        };
        cards.push(BuffyHistoryAdCard {
            position,
            title,
            url,
            click_url,
            image_url,
        });
    }
    Some(cards)
}

fn parse_input_fields(
    value: &Value,
    issues: &mut Vec<String>,
) -> BuffyHistoryAdInput {
    let Some(object) = value.as_object() else {
        issues.push("expected object".to_string());
        return BuffyHistoryAdInput {
            placement_id: String::new(),
            provider: String::new(),
            title: String::new(),
            ad_text: String::new(),
            cta: String::new(),
            brand_name: None,
            sponsor_name: None,
            url: String::new(),
            click_url: None,
            imp_url: None,
            favicon: None,
            hero_image_url: None,
            cards: None,
        };
    };
    let placement_id = match object.get("placementId").and_then(Value::as_str) {
        Some(id) if placement_ids().iter().any(|known| known == id) => id.to_string(),
        _ => {
            issues.push("placementId: invalid placement".to_string());
            String::new()
        }
    };
    let provider = match object.get("provider").and_then(Value::as_str) {
        Some(provider @ ("gravity" | "first_party" | "house")) => provider.to_string(),
        _ => {
            issues.push("provider: invalid option".to_string());
            String::new()
        }
    };
    let title = required_trimmed_string(object, "title", 300, issues);
    let ad_text = required_trimmed_string(object, "adText", 4000, issues);
    let cta = required_trimmed_string(object, "cta", 120, issues);
    let brand_name = optional_string(object, "brandName", 200, issues).flatten();
    let sponsor_name = optional_string(object, "sponsorName", 200, issues).flatten();
    let url = match object.get("url").and_then(Value::as_str) {
        Some(text) if is_https_clean_url(text) => text.to_string(),
        _ => {
            issues.push("url: invalid url".to_string());
            String::new()
        }
    };
    let click_url = optional_url(object, "clickUrl", valid_tracking_url, issues);
    let imp_url = optional_url(object, "impUrl", valid_tracking_url, issues);
    let favicon = optional_url(object, "favicon", valid_image_url, issues);
    let hero_image_url = optional_url(object, "heroImageUrl", valid_image_url, issues);
    let cards = parse_cards(object, issues);

    let uses_local_image = favicon.as_deref().is_some_and(|value| value.starts_with('/'))
        || hero_image_url
            .as_deref()
            .is_some_and(|value| value.starts_with('/'))
        || cards.as_ref().is_some_and(|cards| {
            cards.iter().any(|card| card.image_url.starts_with('/'))
        });
    if provider != "first_party" && uses_local_image {
        issues.push("Only first-party ads may use local creative images".to_string());
    }

    BuffyHistoryAdInput {
        placement_id,
        provider,
        title,
        ad_text,
        cta,
        brand_name,
        sponsor_name,
        url,
        click_url,
        imp_url,
        favicon,
        hero_image_url,
        cards,
    }
}

pub fn parse_buffy_history_ad_input(
    value: &Value,
) -> Result<BuffyHistoryAdInput, Vec<String>> {
    let mut issues = Vec::new();
    let input = parse_input_fields(value, &mut issues);
    if issues.is_empty() {
        Ok(input)
    } else {
        Err(issues)
    }
}

pub fn parse_buffy_history_ad(
    value: &Value,
) -> Result<BuffyHistoryAd, Vec<String>> {
    let mut issues = Vec::new();
    let input = parse_input_fields(value, &mut issues);
    let saved_at = value
        .as_object()
        .and_then(|object| object.get("savedAt"))
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite());
    if saved_at.is_none() {
        issues.push("savedAt: expected finite number".to_string());
    }
    if issues.is_empty() {
        Ok(BuffyHistoryAd {
            ad: input,
            saved_at: saved_at.unwrap_or(0.0),
        })
    } else {
        Err(issues)
    }
}

/// Web and hosted Desktop can open saved destinations, but only the
/// originating app can redeem a native first-party click. Gravity links work
/// across devices.
pub fn buffy_history_ad_links(ad: &BuffyHistoryAd, now: f64) -> BuffyHistoryAd {
    let tracking_ms = if ad.ad.provider == "first_party" {
        72.0
    } else {
        24.0
    } * 60.0
        * 60_000.0;
    let native_click =
        ad.ad.provider == "first_party" && is_mobile_ad_placement(Some(&ad.ad.placement_id));
    if !native_click && now - ad.saved_at < tracking_ms {
        return ad.clone();
    }
    let mut linked = ad.clone();
    linked.ad.click_url = Some(linked.ad.url.clone());
    if let Some(cards) = linked.ad.cards.as_mut() {
        for card in cards {
            card.click_url = Some(card.url.clone());
        }
    }
    linked
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({
            "placementId": "Desktop-Buffy-Bubble",
            "provider": "first_party",
            "title": "Acme",
            "adText": "Try Acme today",
            "cta": "Open",
            "url": "https://acme.example/",
            "clickUrl": "/api/ads/first-party/click/abc?card=2",
            "favicon": "/api/ads/first-party/creative-image/00000000-0000-4000-8000-000000000001",
            "cards": [{
                "position": 0,
                "title": "One",
                "url": "https://acme.example/a",
                "imageUrl": "https://cdn.example/a.png"
            }],
            "savedAt": 1000.0
        })
    }

    #[test]
    fn validates_snapshot_and_local_creative_rule() {
        let parsed = parse_buffy_history_ad(&valid()).expect("valid");
        assert_eq!(parsed.ad.title, "Acme");
        assert_eq!(parsed.saved_at, 1000.0);
        let mut gravity = valid();
        gravity["provider"] = json!("gravity");
        let errors = parse_buffy_history_ad(&gravity).expect_err("local image refused");
        assert!(errors.iter().any(|issue| issue.contains("Only first-party")));
        let mut unknown = valid();
        unknown["placementId"] = json!("Desktop-Unknown");
        assert!(parse_buffy_history_ad(&unknown).is_err());
        let mut bad_tracking = valid();
        bad_tracking["clickUrl"] = json!("/api/ads/first-party/click/bad?card=9");
        assert!(parse_buffy_history_ad(&bad_tracking).is_err());
    }

    #[test]
    fn links_expire_after_tracking_window() {
        let ad = parse_buffy_history_ad(&valid()).expect("valid");
        let mut cleared = ad.clone();
        cleared.ad.click_url = None;
        cleared.ad.cards.as_mut().expect("cards")[0].click_url = None;
        let kept = buffy_history_ad_links(&cleared, 1_000.0 + 60_000.0);
        assert_eq!(kept.ad.click_url, None);
        let hour = 60.0 * 60_000.0;
        let expired = buffy_history_ad_links(&cleared, 1_000.0 + 72.0 * hour + 1.0);
        assert_eq!(expired.ad.click_url.as_deref(), Some("https://acme.example/"));
        assert_eq!(
            expired.ad.cards.expect("cards")[0].click_url.as_deref(),
            Some("https://acme.example/a")
        );
    }
}
