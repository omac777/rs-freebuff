//! Buffy chat's sponsored message bubble placement metadata.
//! Ported from `common/src/ads/buffy-bubble.ts`.

use serde::Serialize;

pub const BUFFY_BUBBLE_FORMATS: &[&str] = &["text", "image", "carousel"];

pub const BUFFY_BUBBLE_SOURCE_PLACEMENTS: &[(&str, &str)] = &[
    ("text", "Desktop-Buffy-Bubble"),
    ("image", "Desktop-Buffy-Bubble-Image"),
    ("carousel", "Desktop-Buffy-Bubble-Carousel"),
];

pub const BUFFY_BUBBLE_WEB_PLACEMENTS: &[(&str, &str)] = &[
    ("text", "Desktop-Buffy-Bubble:web"),
    ("image", "Desktop-Buffy-Bubble-Image:web"),
    ("carousel", "Desktop-Buffy-Bubble-Carousel:web"),
];

/// The order the thread asks in: the richest look that fills wins a tie.
pub const BUFFY_BUBBLE_REQUEST_ORDER: &[&str] = &["carousel", "image", "text"];

pub const BUFFY_BUBBLE_CAROUSEL_MIN_CARDS: usize = 2;
pub const BUFFY_BUBBLE_CAROUSEL_MAX_CARDS: usize = 5;
pub const BUFFY_BUBBLE_CARD_TITLE_MAX_LENGTH: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuffyBubbleServedCard {
    pub position: u32,
    pub title: String,
    pub url: String,
    pub click_url: String,
    pub image_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuffyBubbleServedFields {
    pub sponsor_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hero_image_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cards: Option<Vec<BuffyBubbleServedCard>>,
}

fn source_placement(format: &str) -> Option<&'static str> {
    BUFFY_BUBBLE_SOURCE_PLACEMENTS
        .iter()
        .find(|(name, _)| *name == format)
        .map(|(_, id)| *id)
}

fn web_placement(format: &str) -> Option<&'static str> {
    BUFFY_BUBBLE_WEB_PLACEMENTS
        .iter()
        .find(|(name, _)| *name == format)
        .map(|(_, id)| *id)
}

pub fn buffy_bubble_format_of(placement_id: &str) -> Option<&'static str> {
    for format in BUFFY_BUBBLE_FORMATS {
        if source_placement(format) == Some(placement_id)
            || web_placement(format) == Some(placement_id)
        {
            return Some(*format);
        }
    }
    None
}

pub fn is_buffy_bubble_placement(placement_id: &str) -> bool {
    buffy_bubble_format_of(placement_id).is_some()
}

/// Web placements of every Buffy bubble look, in format order.
pub fn buffy_bubble_web_placement_ids() -> Vec<&'static str> {
    BUFFY_BUBBLE_WEB_PLACEMENTS
        .iter()
        .map(|(_, id)| *id)
        .collect()
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}

fn weekday_sunday_zero(days: i64) -> i64 {
    // 1970-01-01 was a Thursday (4).
    (days + 4).rem_euclid(7)
}

/// The day number of the `n`th Sunday of a month.
fn nth_sunday(year: i64, month: i64, n: i64) -> i64 {
    let first = days_from_civil(year, month, 1);
    let first_weekday = weekday_sunday_zero(first);
    let offset = (7 - first_weekday) % 7;
    first + offset + (n - 1) * 7
}

/// Pacific (America/Los_Angeles) calendar day for a UTC instant, as YYYY-MM-DD.
fn pacific_day(now_ms: i64) -> String {
    let utc_days = now_ms.div_euclid(86_400_000);
    let (year, _, _) = civil_from_days(utc_days);
    // DST: second Sunday March 02:00 PST = 10:00 UTC; first Sunday November 02:00 PDT = 09:00 UTC.
    let dst_start_ms = nth_sunday(year, 3, 2) * 86_400_000 + 10 * 3_600_000;
    let dst_end_ms = nth_sunday(year, 11, 1) * 86_400_000 + 9 * 3_600_000;
    let is_dst = now_ms >= dst_start_ms && now_ms < dst_end_ms;
    let offset_ms = if is_dst { -7 } else { -8 } * 3_600_000;
    let local_days = (now_ms + offset_ms).div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(local_days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The per-day ad session for Buffy's one endless thread, in Pacific time.
pub fn buffy_bubble_session_id(chat_id: &str, now_ms: i64) -> String {
    format!("buffy:{chat_id}:{}", pacific_day(now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_formats_and_placements() {
        assert_eq!(
            buffy_bubble_format_of("Desktop-Buffy-Bubble-Image:web"),
            Some("image")
        );
        assert_eq!(
            buffy_bubble_format_of("Desktop-Buffy-Bubble-Carousel"),
            Some("carousel")
        );
        assert_eq!(buffy_bubble_format_of("Inline-After-Buffy-Web"), None);
        assert!(is_buffy_bubble_placement("Desktop-Buffy-Bubble"));
        assert_eq!(
            BUFFY_BUBBLE_REQUEST_ORDER,
            &["carousel", "image", "text"]
        );
        assert_eq!(buffy_bubble_web_placement_ids().len(), 3);
    }

    #[test]
    fn session_id_uses_pacific_day() {
        // 2026-01-02T07:59:00Z is 2026-01-01 23:59 PST.
        assert_eq!(
            buffy_bubble_session_id("chat1", 1_767_340_740_000),
            "buffy:chat1:2026-01-01"
        );
        // 2026-07-01T06:59:00Z is 2026-06-30 23:59 PDT.
        assert_eq!(
            buffy_bubble_session_id("chat1", 1_782_889_140_000),
            "buffy:chat1:2026-06-30"
        );
        // 2026-07-01T07:01:00Z is 2026-07-01 00:01 PDT.
        assert_eq!(
            buffy_bubble_session_id("chat1", 1_782_889_260_000),
            "buffy:chat1:2026-07-01"
        );
    }
}
