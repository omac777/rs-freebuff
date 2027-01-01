//! Inline link ad style, request plan and link text.
//! Ported from `cli/src/ads/inline-link-ad.ts`.

use regex::Regex;

pub const CLI_INLINE_LINK_AD_LIVE: bool = false;
pub const CLI_INLINE_LINK_PLACEMENT_ID: &str = "Inline-Link-After-Agent-CLI";
pub const CLI_INLINE_LINK_MAX_CHARS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliInlineAdStyle {
    Card,
    Link,
}

pub fn cli_inline_ad_style(policy_style: Option<&str>, gate: bool) -> CliInlineAdStyle {
    if gate && policy_style == Some("link") {
        CliInlineAdStyle::Link
    } else {
        CliInlineAdStyle::Card
    }
}

pub fn inline_ad_request_plan(
    card_placement_id: &str,
    link_placement_id: Option<&str>,
    policy_style: Option<&str>,
    gate: bool,
) -> (CliInlineAdStyle, String) {
    if let Some(link_id) = link_placement_id {
        let style = cli_inline_ad_style(policy_style, gate);
        if style == CliInlineAdStyle::Link {
            return (style, link_id.to_string());
        }
    }
    (CliInlineAdStyle::Card, card_placement_id.to_string())
}

fn first_sentence(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let abbreviation = Regex::new(r"(?i)(?:^|\s)(?:e\.g|i\.e|etc|vs|approx|incl|inc|no)\.$")
        .ok()?;
    for i in 0..chars.len() {
        if !matches!(chars[i], '.' | '!' | '?') {
            continue;
        }
        let mut j = i + 1;
        let mut spaces = 0;
        while j < chars.len() && chars[j].is_whitespace() {
            spaces += 1;
            j += 1;
        }
        if spaces == 0 || j >= chars.len() {
            continue;
        }
        let next = chars[j];
        if !(next.is_uppercase() || next.is_ascii_digit()) {
            continue;
        }
        let candidate: String = chars[..=i].iter().collect();
        if !abbreviation.is_match(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn inline_link_text(
    ad_text: Option<&str>,
    title: Option<&str>,
    cta: Option<&str>,
    max: usize,
) -> String {
    if max == 0 {
        return String::new();
    }
    let whitespace = Regex::new(r"\s+").ok();
    let source = [ad_text, title, cta]
        .into_iter()
        .flatten()
        .map(|value| {
            let collapsed = whitespace
                .as_ref()
                .map_or_else(|| value.to_string(), |re| re.replace_all(value, " ").to_string());
            collapsed.trim().to_string()
        })
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let char_count = source.chars().count();
    let sentence = if char_count > max {
        first_sentence(&source)
    } else {
        None
    };
    let text = match sentence {
        Some(sentence) if sentence.chars().count() <= max => sentence,
        _ => source,
    };
    let count = text.chars().count();
    if count <= max {
        if let Some(stripped) = text.strip_suffix('.')
            && !stripped.ends_with('.')
        {
            return stripped.to_string();
        }
        return text;
    }
    if max == 1 {
        return "…".to_string();
    }
    let cut: String = text.chars().take(max - 1).collect();
    let space = cut.rfind(' ');
    let base = match space {
        Some(pos) if pos + 1 > max / 2 => cut[..pos].to_string(),
        _ => cut,
    };
    let trailing = Regex::new(r"[\s,;:.-]+$").ok();
    let trimmed = trailing
        .as_ref()
        .map_or_else(|| base.clone(), |re| re.replace(&base, "").to_string());
    format!("{trimmed}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_style_needs_both_gates() {
        assert_eq!(cli_inline_ad_style(Some("link"), false), CliInlineAdStyle::Card);
        assert_eq!(cli_inline_ad_style(Some("link"), true), CliInlineAdStyle::Link);
        assert_eq!(cli_inline_ad_style(Some("card"), true), CliInlineAdStyle::Card);
    }

    #[test]
    fn link_text_cuts_between_words() {
        let text = inline_link_text(Some("Short ad copy."), None, None, 80);
        assert_eq!(text, "Short ad copy");
        let long = inline_link_text(Some("word ".repeat(40).as_str()), None, None, 20);
        assert!(long.ends_with('…'));
        assert!(long.chars().count() <= 20);
    }
}
