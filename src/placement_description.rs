//! Placement description limits and validation.
//! Ported from `common/src/ads/placement-description.ts`.

use crate::buffy_placements::{BUFFY_AD_TEXT_MAX_LENGTH, is_buffy_placement};
use crate::placement_aliases::canonical_placement_id;
use crate::placement_registry::{
    SPONSOR_BREAK_CREATIVE_LIMITS, placement_format, PlacementFormat,
};
use crate::placement_surfaces::placement_supports_surfaces;

#[derive(Debug, Clone, Default)]
pub struct PlacementDescriptionInput {
    pub placement_ids: Vec<String>,
    pub placement_surfaces: Option<Vec<String>>,
    pub title: Option<String>,
    pub cta: Option<String>,
    pub url: Option<String>,
    pub body: String,
}

fn text_placements(input: &PlacementDescriptionInput) -> Vec<String> {
    input
        .placement_ids
        .iter()
        .map(|id| canonical_placement_id(id))
        .filter(|id| {
            let format = placement_format(id);
            (format == PlacementFormat::Inline || format == PlacementFormat::Showcase)
                && !id.starts_with("Inline-Link-")
                && placement_supports_surfaces(input.placement_surfaces.as_deref(), id)
        })
        .collect()
}

/// One short description limit across text placements.
pub fn placement_description_limit(input: &PlacementDescriptionInput) -> usize {
    let placements = text_placements(input);
    if placements.is_empty() {
        return 500;
    }
    if placements
        .iter()
        .all(|id| is_buffy_placement(Some(id.as_str())))
    {
        return BUFFY_AD_TEXT_MAX_LENGTH;
    }
    SPONSOR_BREAK_CREATIVE_LIMITS.body_max_length
}

/// Existing copy survives unrelated edits.
pub fn placement_description_issue(
    input: &PlacementDescriptionInput,
    previous: Option<&PlacementDescriptionInput>,
) -> Option<String> {
    if text_placements(input).is_empty() {
        return None;
    }
    let body = input.body.trim();
    let limit = placement_description_limit(input);
    if let Some(previous) = previous
        && body == previous.body.trim()
        && limit >= placement_description_limit(previous)
    {
        return None;
    }
    if body
        .chars()
        .any(|ch| matches!(ch, '\r' | '\n' | '\u{2028}' | '\u{2029}'))
    {
        return Some(
            "Keep the description in one paragraph, without line breaks."
                .to_string(),
        );
    }
    if body.encode_utf16().count() > limit {
        return Some(format!(
            "Keep the description to {limit} characters for the selected placements."
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(ids: &[&str], body: &str) -> PlacementDescriptionInput {
        PlacementDescriptionInput {
            placement_ids: ids.iter().map(|id| (*id).to_string()).collect(),
            body: body.to_string(),
            ..PlacementDescriptionInput::default()
        }
    }

    #[test]
    fn limits_follow_selected_formats_and_buffy() {
        assert_eq!(placement_description_limit(&input(&["Desktop-Top-Banner"], "x")), 500);
        assert_eq!(placement_description_limit(&input(&["Desktop-Showcase"], "x")), 60);
        assert_eq!(
            placement_description_limit(&input(&["Inline-After-Buffy-Web"], "x")),
            200
        );
        assert_eq!(
            placement_description_limit(&input(&["Inline-Link-After-Agent-CLI"], "x")),
            500
        );
    }

    #[test]
    fn issues_cover_length_line_breaks_and_previous_copy() {
        let long = "a".repeat(61);
        assert_eq!(
            placement_description_issue(&input(&["Desktop-Showcase"], &long), None).as_deref(),
            Some("Keep the description to 60 characters for the selected placements.")
        );
        assert_eq!(
            placement_description_issue(&input(&["Desktop-Showcase"], "a\nb"), None).as_deref(),
            Some("Keep the description in one paragraph, without line breaks.")
        );
        let previous = input(&["Above-Input-Desktop"], &long);
        let current = input(&["Desktop-Showcase"], &long);
        assert_eq!(placement_description_issue(&current, Some(&previous)), None);
        assert_eq!(
            placement_description_issue(&input(&["Desktop-Top-Banner"], "anything"), None),
            None
        );
    }
}
