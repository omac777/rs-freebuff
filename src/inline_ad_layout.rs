//! Inline ad layout: fitting an ad into a fixed character width.
//! Ported from `common/src/ads/inline-ad-layout.ts`.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use crate::terminal_safe_text::sanitize_terminal_text;
use crate::text_layout::char_width;

pub const MIN_INLINE_WIDTH_WITH_DESTINATION: usize = 48;
pub const MIN_INLINE_AD_WIDTH: usize = 20;
pub const MAX_DESC_LINES: usize = 2;
pub const INLINE_AD_DISCLOSURE: &str = "Ad";
pub const INLINE_AD_GAP: usize = 2;
pub const INLINE_AD_LINK_SUFFIX: &str = " ↗";

pub const DOCK_CHROME_WIDTH: usize = 4;
pub const DOCK_CTA_BOX_PADDING: usize = 4;
pub const DOCK_CTA_GAP: usize = 2;
pub const DOCK_CHORD_HINT_MIN_WIDTH: usize = 78;
pub const DOCK_PANEL_MAX_WIDTH: usize = 58;
pub const DOCK_PANEL_MAX_BODY_LINES: usize = 4;
pub const DOCK_PANEL_MAX_BULLETS: usize = 3;
pub const DOCK_EXPANDED_BODY_MAX_LENGTH: usize = 240;
pub const DOCK_BULLET_MAX_LENGTH: usize = 40;
pub const DOCK_DIAGRAM_MAX_LENGTH: usize = 40;
pub const DOCK_SPONSORED_LABEL: &str = "Ad";
pub const DOCK_LABEL_SEPARATOR: &str = " · ";
pub const PARTNER_LINE_DISCLOSURE: &str = "Ad";
pub const PARTNER_LINE_GAP: usize = 2;
pub const MIN_PARTNER_WIDTH_WITH_DESTINATION: usize = 44;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineAdLayoutInput {
    pub ad_text: String,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockAdInput {
    pub ad_text: String,
    pub title: String,
    pub url: String,
    pub cta: Option<String>,
    pub expanded_body: Option<String>,
    pub bullets: Option<Vec<String>>,
    pub diagram: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineAdLayout {
    pub title: String,
    pub description: String,
    pub description_rows: Vec<String>,
    pub description_lines: usize,
    pub description_width: usize,
    pub height: usize,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdDisplayLabel {
    pub text: String,
    pub variant: &'static str,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockAdLayout {
    Card,
    Dock {
        sponsored: &'static str,
        brand: String,
        brand_variant: &'static str,
        headline: String,
        description: String,
        description_rows: Vec<String>,
        description_lines: usize,
        height: usize,
        cta_text: String,
        cta_box_width: usize,
        copy_width: usize,
        chord_hint: String,
    },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DockAdOptions<'a> {
    pub chord_hint: Option<&'a str>,
    pub collapsed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockPanelLayout {
    pub fits: bool,
    pub width: usize,
    pub height: usize,
    pub brand: String,
    pub headline: String,
    pub body_lines: Vec<String>,
    pub diagram: String,
    pub bullets: Vec<String>,
    pub cta_text: String,
    pub dropped: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerLineLayout {
    pub title: String,
    pub label: String,
    pub disclosure: &'static str,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Prefix of `text` holding at most `units` UTF-16 code units.
fn utf16_prefix(text: &str, units: usize) -> &str {
    let mut used = 0usize;
    let mut byte_end = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if used + len > units {
            break;
        }
        used += len;
        byte_end += ch.len_utf8();
    }
    &text[..byte_end]
}

pub fn truncate_to_lines(text: &str, line_width: usize, max_lines: usize) -> String {
    if line_width == 0 {
        return text.to_string();
    }
    let max_chars = line_width * max_lines;
    if utf16_len(text) <= max_chars {
        return text.to_string();
    }
    if max_chars == 0 {
        return "…".to_string();
    }
    format!("{}…", utf16_prefix(text, max_chars - 1))
}

pub fn truncate_to_width(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if utf16_len(text) <= width {
        return text.to_string();
    }
    format!("{}…", utf16_prefix(text, width - 1))
}

pub fn extract_domain(url: &str) -> String {
    match Url::parse(url) {
        Ok(parsed) => parsed
            .host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host).to_string())
            .unwrap_or_else(|| sanitize_terminal_text(url)),
        Err(_) => sanitize_terminal_text(url),
    }
}

/// What the ad shows as its destination.
pub fn get_ad_display_label(title: &str, url: &str) -> AdDisplayLabel {
    let trimmed_url = url.trim();
    if !trimmed_url.is_empty() {
        return AdDisplayLabel {
            text: extract_domain(trimmed_url),
            variant: "domain",
        };
    }
    let trimmed_title = title.trim();
    AdDisplayLabel {
        text: if trimmed_title.is_empty() {
            "Sponsored".to_string()
        } else {
            trimmed_title.to_string()
        },
        variant: "title",
    }
}

/// Fit an ad into `width` columns.
pub fn get_inline_ad_layout(ad: &InlineAdLayoutInput, width: usize) -> InlineAdLayout {
    let content_width = width.saturating_sub(4);
    let display_label = get_ad_display_label(&ad.title, &ad.url);
    let header_trailing_width = INLINE_AD_GAP + utf16_len(INLINE_AD_DISCLOSURE);
    let title_width = content_width.saturating_sub(header_trailing_width);
    let destination_label = if width >= MIN_INLINE_WIDTH_WITH_DESTINATION
        && display_label.variant == "domain"
    {
        display_label.text.clone()
    } else {
        String::new()
    };
    let max_label_width = 24usize.min(content_width / 3);
    let label = truncate_to_width(&destination_label, max_label_width);
    let trailing_width = if label.is_empty() {
        0
    } else {
        INLINE_AD_GAP + utf16_len(&label) + utf16_len(INLINE_AD_LINK_SUFFIX)
    };
    let description_width = content_width.saturating_sub(trailing_width);
    let description = if description_width > 0 {
        ad.ad_text.trim().to_string()
    } else {
        String::new()
    };
    let description_rows = wrap_to_lines(&description, description_width, None);
    let description_lines = description_rows.len().max(1);
    let title = truncate_to_width(
        if ad.title.trim().is_empty() {
            &display_label.text
        } else {
            ad.title.trim()
        },
        title_width,
    );
    InlineAdLayout {
        title,
        description,
        description_rows,
        description_lines,
        description_width,
        height: 3 + description_lines,
        label,
    }
}

fn strip_ansi(text: &str) -> String {
    static ANSI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b\[[0-?]*[ -/]*[@-~]|\x1b[@-_])",
        )
        .expect("ansi pattern valid")
    });
    ANSI.replace_all(text, "").into_owned()
}

fn zero_width(cp: u32) -> bool {
    matches!(
        cp,
        0x0000..=0x001f
            | 0x007f..=0x009f
            | 0x00ad
            | 0x0300..=0x036f
            | 0x061c
            | 0x115f
            | 0x1160
            | 0x17b4
            | 0x17b5
            | 0x180b..=0x180f
            | 0x1ab0..=0x1aff
            | 0x1dc0..=0x1dff
            | 0x200b..=0x200f
            | 0x202a..=0x202e
            | 0x2060..=0x206f
            | 0x20d0..=0x20ff
            | 0x3164
            | 0xfe00..=0xfe0f
            | 0xfe20..=0xfe2f
            | 0xfeff
            | 0xffa0
            | 0xfff0..=0xfff8
            | 0xe0000..=0xe0fff
    )
}

fn emoji_width(cp: u32) -> bool {
    matches!(
        cp,
        0x1f000..=0x1faff
            | 0x2600..=0x27bf
            | 0x2300..=0x23ff
            | 0x2b00..=0x2bff
    )
}

fn segment_width(segment: &str) -> usize {
    let Some(ch) = segment.chars().next() else {
        return 0;
    };
    let cp = ch as u32;
    if zero_width(cp) {
        return 0;
    }
    if emoji_width(cp) {
        return 2;
    }
    char_width(ch)
}

fn string_width(text: &str) -> usize {
    strip_ansi(text)
        .chars()
        .map(|ch| segment_width(ch.encode_utf8(&mut [0u8; 4])))
        .sum()
}

fn push_current(lines: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        lines.push(std::mem::take(current));
    } else {
        current.clear();
    }
}

/// Word-wrap `text` into terminal display columns, keeping every word by
/// default. A word longer than the line is hard-split.
pub fn wrap_to_lines(text: &str, width: usize, max_lines: Option<usize>) -> Vec<String> {
    let max_lines = max_lines.unwrap_or(usize::MAX);
    if width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    'words: for word in words {
        let mut remaining = word.to_string();
        while string_width(&remaining) > width {
            push_current(&mut lines, &mut current);
            if lines.len() > max_lines {
                break 'words;
            }
            let mut end_cols = 0usize;
            let mut byte_end = 0usize;
            for ch in remaining.chars() {
                let mut buf = [0u8; 4];
                let segment = ch.encode_utf8(&mut buf);
                let next_cols = end_cols + segment_width(segment);
                if byte_end > 0 && next_cols > width {
                    break;
                }
                end_cols = next_cols;
                byte_end += ch.len_utf8();
                if end_cols >= width {
                    break;
                }
            }
            let head = remaining[..byte_end].to_string();
            remaining = remaining[byte_end..].to_string();
            lines.push(head);
        }
        if lines.len() > max_lines {
            break 'words;
        }
        if current.is_empty() {
            current = remaining;
        } else if string_width(&current) + 1 + string_width(&remaining) <= width {
            current.push(' ');
            current.push_str(&remaining);
        } else {
            push_current(&mut lines, &mut current);
            if lines.len() > max_lines {
                break 'words;
            }
            current = remaining;
        }
    }
    push_current(&mut lines, &mut current);
    if lines.len() <= max_lines {
        return lines;
    }
    let mut kept: Vec<String> = lines.into_iter().take(max_lines).collect();
    if let Some(last) = kept.last_mut() {
        *last = truncate_to_width(&format!("{last} …"), width);
    }
    kept
}

/// Fit an ad into the resting dock at `width` columns.
pub fn get_dock_ad_layout(
    ad: &DockAdInput,
    width: usize,
    options: Option<DockAdOptions<'_>>,
) -> DockAdLayout {
    if width < MIN_INLINE_WIDTH_WITH_DESTINATION {
        return DockAdLayout::Card;
    }
    let title = ad.title.trim();
    let cta = ad.cta.as_deref().unwrap_or("").trim();
    let ad_text = ad.ad_text.trim();
    let url = ad.url.as_str();
    let interior = width.saturating_sub(DOCK_CHROME_WIDTH);
    let cta_budget = interior / 2;
    let cta_text = truncate_to_width(
        if cta.is_empty() { "Learn more" } else { cta },
        (cta_budget.saturating_sub(DOCK_CTA_BOX_PADDING)).max(1),
    );
    let cta_box_width = cta_budget.min(utf16_len(&cta_text) + DOCK_CTA_BOX_PADDING);
    let copy_width = interior
        .saturating_sub(cta_box_width)
        .saturating_sub(DOCK_CTA_GAP);
    let label = get_ad_display_label(title, url);
    let headline = truncate_to_width(title, copy_width);
    let description_rows = wrap_to_lines(ad_text, copy_width, None);
    let description_lines = description_rows.len().max(1);
    let options = options.unwrap_or_default();
    let collapsed = options.collapsed.unwrap_or(true);
    let raw_hint = options.chord_hint.unwrap_or("").trim();
    let hint_fits = !raw_hint.is_empty() && utf16_len(raw_hint) + 2 < copy_width;
    let chord_hint = if collapsed && width >= DOCK_CHORD_HINT_MIN_WIDTH && hint_fits {
        raw_hint.to_string()
    } else {
        String::new()
    };
    let hint_cost = if chord_hint.is_empty() {
        0
    } else {
        utf16_len(&chord_hint) + 1
    };
    let brand_budget = copy_width
        .saturating_sub(utf16_len(DOCK_SPONSORED_LABEL))
        .saturating_sub(utf16_len(DOCK_LABEL_SEPARATOR))
        .saturating_sub(hint_cost);
    let brand = truncate_to_width(&label.text, brand_budget);
    let height = 3 + usize::from(!headline.is_empty()) + description_lines;
    DockAdLayout::Dock {
        sponsored: DOCK_SPONSORED_LABEL,
        brand,
        brand_variant: label.variant,
        headline,
        description: ad_text.to_string(),
        description_rows,
        description_lines,
        height,
        cta_text,
        cta_box_width,
        copy_width,
        chord_hint,
    }
}

const PANEL_FIXED_HEAD_ROWS: usize = 3;
const PANEL_FIXED_FOOT_ROWS: usize = 1 + 1 + 3;
const PANEL_BORDER_ROWS: usize = 2;
const PANEL_MIN_BODY_LINES: usize = 2;

/// Plan the expanded panel for `available_rows` rows of free space.
pub fn get_dock_panel_layout(
    ad: &DockAdInput,
    width: f64,
    available_rows: usize,
) -> DockPanelLayout {
    let width = width.max(0.0).floor().min(DOCK_PANEL_MAX_WIDTH as f64) as usize;
    let interior_width = width.saturating_sub(DOCK_CHROME_WIDTH);
    let title = ad.title.trim();
    let url = ad.url.as_str();
    let brand_label = get_ad_display_label(title, url);
    let brand = truncate_to_width(
        &brand_label.text,
        interior_width
            .saturating_sub(utf16_len(DOCK_SPONSORED_LABEL))
            .saturating_sub(1),
    );
    let headline = truncate_to_width(title, interior_width);
    let cta_text = truncate_to_width(
        if ad.cta.as_deref().unwrap_or("").trim().is_empty() {
            "Learn more"
        } else {
            ad.cta.as_deref().unwrap_or("").trim()
        },
        interior_width.saturating_sub(6).max(1),
    );
    let expanded_body = ad.expanded_body.as_deref().unwrap_or("").trim();
    let all_body_lines = if !expanded_body.is_empty() {
        wrap_to_lines(
            utf16_prefix(expanded_body, DOCK_EXPANDED_BODY_MAX_LENGTH),
            interior_width,
            Some(DOCK_PANEL_MAX_BODY_LINES),
        )
    } else {
        wrap_to_lines(ad.ad_text.trim(), interior_width, None)
    };
    let raw_diagram = truncate_to_width(
        utf16_prefix(ad.diagram.as_deref().unwrap_or("").trim(), DOCK_DIAGRAM_MAX_LENGTH),
        interior_width,
    );
    let all_bullets: Vec<String> = ad
        .bullets
        .as_ref()
        .map(|bullets| {
            bullets
                .iter()
                .map(|bullet| bullet.trim())
                .filter(|bullet| !bullet.is_empty())
                .take(DOCK_PANEL_MAX_BULLETS)
                .map(|bullet| {
                    truncate_to_width(
                        utf16_prefix(bullet, DOCK_BULLET_MAX_LENGTH),
                        interior_width.saturating_sub(2),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let mut body_lines = all_body_lines;
    let mut diagram = raw_diagram;
    let mut bullets = all_bullets;
    let mut dropped: Vec<&'static str> = Vec::new();
    let total_rows = |body_lines: &[String], diagram: &str, bullets: &[String]| -> usize {
        PANEL_FIXED_HEAD_ROWS
            + body_lines.len()
            + if diagram.is_empty() { 0 } else { 2 }
            + if bullets.is_empty() {
                0
            } else {
                1 + bullets.len()
            }
            + PANEL_FIXED_FOOT_ROWS
            + PANEL_BORDER_ROWS
    };
    if total_rows(&body_lines, &diagram, &bullets) > available_rows && !diagram.is_empty() {
        diagram = String::new();
        dropped.push("diagram");
    }
    if total_rows(&body_lines, &diagram, &bullets) > available_rows && !bullets.is_empty() {
        bullets.clear();
        dropped.push("bullets");
    }
    let expanded_nonempty = !expanded_body.is_empty();
    if total_rows(&body_lines, &diagram, &bullets) > available_rows
        && expanded_nonempty
        && body_lines.len() > PANEL_MIN_BODY_LINES
    {
        body_lines.truncate(PANEL_MIN_BODY_LINES);
        dropped.push("body");
    }
    let height = total_rows(&body_lines, &diagram, &bullets);
    DockPanelLayout {
        fits: width > 0 && height <= available_rows,
        width,
        height,
        brand,
        headline,
        body_lines,
        diagram,
        bullets,
        cta_text,
        dropped,
    }
}

/// Fit a partner row into `width` columns.
pub fn get_partner_line_layout(
    title: &str,
    url: &str,
    width: usize,
) -> PartnerLineLayout {
    let interior = width.saturating_sub(2);
    let display_label = get_ad_display_label(title, url);
    let disclosure_width = PARTNER_LINE_GAP + utf16_len(PARTNER_LINE_DISCLOSURE);
    let destination = if width >= MIN_PARTNER_WIDTH_WITH_DESTINATION
        && display_label.variant == "domain"
    {
        display_label.text
    } else {
        String::new()
    };
    let label_budget = 24usize.min(interior / 3);
    let label = truncate_to_width(&destination, label_budget);
    let title_width = interior
        .saturating_sub(disclosure_width)
        .saturating_sub(if label.is_empty() {
            0
        } else {
            utf16_len(&label) + PARTNER_LINE_GAP
        });
    PartnerLineLayout {
        title: truncate_to_width(title.trim(), title_width),
        label,
        disclosure: PARTNER_LINE_DISCLOSURE,
    }
}

static BRAND_HEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^#[0-9a-f]{6}$").expect("brand hex pattern valid"));

pub fn is_valid_brand_hex(value: Option<&str>) -> bool {
    value.is_some_and(|text| BRAND_HEX.is_match(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_ad_fits_width() {
        let ad = InlineAdLayoutInput {
            ad_text: "Ship faster with Acme today".to_string(),
            title: "Acme".to_string(),
            url: "https://www.acme.example/landing".to_string(),
        };
        let wide = get_inline_ad_layout(&ad, 80);
        assert_eq!(wide.label, "acme.example");
        assert_eq!(wide.description_lines, 1);
        assert_eq!(wide.height, 4);
        let narrow = get_inline_ad_layout(&ad, 40);
        assert_eq!(narrow.label, "");
        let tiny = get_inline_ad_layout(&ad, 20);
        assert!(!tiny.title.is_empty());

        let no_url = InlineAdLayoutInput {
            ad_text: String::new(),
            title: "".to_string(),
            url: "".to_string(),
        };
        assert_eq!(
            get_ad_display_label(&no_url.title, &no_url.url),
            AdDisplayLabel {
                text: "Sponsored".to_string(),
                variant: "title"
            }
        );
        assert_eq!(truncate_to_width("abcdef", 4), "abc…");
        assert_eq!(truncate_to_width("abc", 3), "abc");
        assert_eq!(truncate_to_lines("abcdef", 2, 2), "abc…");
    }

    #[test]
    fn wraps_long_words_and_caps_lines() {
        let lines = wrap_to_lines("alpha beta gamma", 8, None);
        assert_eq!(
            lines,
            vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()]
        );
        let split = wrap_to_lines("abcdefghij", 4, None);
        assert_eq!(
            split,
            vec![
                "abcd".to_string(),
                "efgh".to_string(),
                "ij".to_string()
            ]
        );
        let capped = wrap_to_lines("one two three four five", 5, Some(2));
        assert_eq!(capped.len(), 2);
        assert!(capped[1].ends_with('…'));
        assert!(wrap_to_lines("x", 0, None).is_empty());
    }

    #[test]
    fn dock_card_and_panel_ladder() {
        let ad = DockAdInput {
            ad_text: "Copy text".to_string(),
            title: "Acme".to_string(),
            url: "https://acme.example".to_string(),
            cta: Some("Try it".to_string()),
            expanded_body: Some("One two three four five six seven eight nine ten".to_string()),
            bullets: Some(vec!["One".to_string(), "Two".to_string()]),
            diagram: Some("A -> B".to_string()),
        };
        assert_eq!(get_dock_ad_layout(&ad, 40, None), DockAdLayout::Card);
        let dock = get_dock_ad_layout(
            &ad,
            90,
            Some(DockAdOptions {
                chord_hint: Some("⌘K"),
                collapsed: Some(true),
            }),
        );
        match dock {
            DockAdLayout::Dock {
                brand,
                chord_hint,
                cta_text,
                ..
            } => {
                assert_eq!(brand, "acme.example");
                assert_eq!(chord_hint, "⌘K");
                assert_eq!(cta_text, "Try it");
            }
            _ => panic!("expected dock"),
        }
        let expanded = get_dock_panel_layout(&ad, 100.0, 14);
        assert!(!expanded.fits || expanded.dropped.is_empty() || expanded.height <= 14);
        let too_small = get_dock_panel_layout(&ad, 100.0, 5);
        assert!(!too_small.fits);
        assert!(!too_small.dropped.is_empty());

        let partner = get_partner_line_layout("Acme", "https://www.acme.example", 60);
        assert_eq!(partner.title, "Acme");
        assert_eq!(partner.label, "acme.example");
        assert_eq!(partner.disclosure, "Ad");
        let narrow = get_partner_line_layout("Acme", "https://acme.example", 30);
        assert_eq!(narrow.label, "");
        assert!(is_valid_brand_hex(Some("#A1b2C3")));
        assert!(!is_valid_brand_hex(Some("red")));
        assert!(!is_valid_brand_hex(None));
    }
}
