//! The sponsored consent question: the same words on every surface.
//! Ported from `common/src/ads/sponsored-consent.ts`.

use serde::Serialize;

/// The words after the advertiser's name, with the leading space.
pub const SPONSORED_CONSENT_SENTENCE: &str =
    " wants to integrate itself into this project, on its own branch. Nothing is pushed until you review it.";

/// The in-place question, a different decision from the branch question.
pub const SPONSORED_CONSENT_IN_PLACE_SENTENCE: &str =
    " sponsors this run. Freebuff’s agent edits the files in the folder below and commits nothing, and you can undo it after.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredCardDisclosure {
    pub in_place: &'static str,
}

pub const SPONSORED_CARD_DISCLOSURE: SponsoredCardDisclosure = SponsoredCardDisclosure {
    in_place: "Edits files here, commits nothing, undo anytime",
};

/// The second sentence, shown only where the run has no OS sandbox.
pub const SPONSORED_CONSENT_WINDOWS_FLOOR_SENTENCE: &str =
    "On Windows there is no sandbox. This task runs with your own Windows permissions, and your credentials are hidden from it but not locked away.";

/// What a surface shows when it cannot name who is asking.
pub const SPONSORED_CONSENT_NO_NAME: &str =
    "This dialog could not say who is asking — do not approve.";

pub const SPONSORED_CONSENT_MAX_NAME_CHARS: usize = 80;

fn is_unsafe_display(c: char) -> bool {
    let code = c as u32;
    matches!(
        code,
        0x0000..=0x001f
            | 0x007f..=0x009f
            | 0x061c
            | 0x200b..=0x200f
            | 0x202a..=0x202e
            | 0x2060..=0x2064
            | 0x2066..=0x206f
            | 0x2028
            | 0x2029
            | 0xfeff
    )
}

/// The advertiser's name, safe to render and short enough not to move buttons.
pub fn sponsored_consent_name(advertiser: Option<&str>) -> String {
    let mut escaped = String::new();
    for c in advertiser.unwrap_or("").chars() {
        if is_unsafe_display(c) {
            match c {
                '\n' => escaped.push_str("\\n"),
                '\r' => escaped.push_str("\\r"),
                '\t' => escaped.push_str("\\t"),
                _ => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            }
        } else {
            escaped.push(c);
        }
    }
    let text = escaped.trim();
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() > SPONSORED_CONSENT_MAX_NAME_CHARS {
        let cut = String::from_utf16_lossy(&units[..SPONSORED_CONSENT_MAX_NAME_CHARS]);
        format!("{cut}…")
    } else {
        text.to_string()
    }
}

/// The whole consent sentence as one string.
pub fn sponsored_consent_sentence(advertiser: Option<&str>) -> String {
    let who = sponsored_consent_name(advertiser);
    if who.is_empty() {
        SPONSORED_CONSENT_NO_NAME.to_string()
    } else {
        format!("{who}{SPONSORED_CONSENT_SENTENCE}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_characters_are_escaped() {
        assert_eq!(sponsored_consent_name(Some("a\nb\u{202e}c")), "a\\nb\\u202ec");
    }

    #[test]
    fn empty_name_uses_no_name_copy() {
        assert_eq!(sponsored_consent_sentence(None), SPONSORED_CONSENT_NO_NAME);
        assert_eq!(sponsored_consent_name(Some("  ")), "");
    }
}
