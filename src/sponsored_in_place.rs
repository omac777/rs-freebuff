//! The in-place execution contract for sponsored offers.
//! Ported from `common/src/ads/sponsored-in-place.ts`.

use serde::Serialize;
use serde_json::Value;

pub const SPONSORED_IN_PLACE_VERSION: u64 = 1;

/// Whether the wire value is exactly the in-place version number.
pub fn client_runs_sponsored_in_place(value: Option<&Value>) -> bool {
    let Some(Value::Number(number)) = value else {
        return false;
    };
    number.as_i64() == Some(1)
        || number.as_u64() == Some(1)
        || number.as_f64() == Some(1.0)
}

/// Whether a generic row with a workspace target was offered in place.
pub fn sponsored_row_offered_in_place(
    delivery_kind: Option<&str>,
    target_kind: Option<&str>,
) -> bool {
    delivery_kind == Some("generic") && target_kind == Some("workspace")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredTurnEnding {
    Completed,
    Stopped,
    Closed,
    Interrupted,
    Error,
    GrantExpired,
}

impl SponsoredTurnEnding {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "completed" => Some(Self::Completed),
            "stopped" => Some(Self::Stopped),
            "closed" => Some(Self::Closed),
            "interrupted" => Some(Self::Interrupted),
            "error" => Some(Self::Error),
            "grant_expired" => Some(Self::GrantExpired),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Stopped => "stopped",
            Self::Closed => "closed",
            Self::Interrupted => "interrupted",
            Self::Error => "error",
            Self::GrantExpired => "grant_expired",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredInPlaceVerdict {
    Delivered,
    PartialEdits,
    NoEdits,
    ModelNeverRan,
}

impl SponsoredInPlaceVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Delivered => "delivered",
            Self::PartialEdits => "partial_edits",
            Self::NoEdits => "no_edits",
            Self::ModelNeverRan => "model_never_ran",
        }
    }
}

/// The verdict an in-place turn earns.
pub fn sponsored_in_place_verdict(
    ending: SponsoredTurnEnding,
    edited_file_count: i64,
    model_ran: Option<bool>,
    verified_native_outcome: bool,
) -> SponsoredInPlaceVerdict {
    if verified_native_outcome
        && model_ran == Some(true)
        && ending == SponsoredTurnEnding::Completed
    {
        return SponsoredInPlaceVerdict::Delivered;
    }
    if edited_file_count > 0 && model_ran != Some(false) {
        return if ending == SponsoredTurnEnding::Completed {
            SponsoredInPlaceVerdict::Delivered
        } else {
            SponsoredInPlaceVerdict::PartialEdits
        };
    }
    if model_ran == Some(false) {
        SponsoredInPlaceVerdict::ModelNeverRan
    } else {
        SponsoredInPlaceVerdict::NoEdits
    }
}

pub const SPONSORED_PARTIAL_EDITS_MARKER: &str = "partial changes";

/// The diagnostic reason of a turn that ended early with edits.
pub fn sponsored_partial_edits_diagnostic(how: &str, file_count: i64) -> String {
    let clause = if how.starts_with("turn completed") {
        "verification failed"
    } else {
        "the turn ended early"
    };
    let plural = if file_count == 1 { "" } else { "s" };
    format!(
        "{how}; {clause}, so its partial changes ({file_count} file{plural}) were left in the workspace and not reported as delivered"
    )
}

pub struct SponsoredPartialEditsCopy {
    pub interrupted: &'static str,
    pub failed: &'static str,
}

pub const SPONSORED_PARTIAL_EDITS_COPY: SponsoredPartialEditsCopy = SponsoredPartialEditsCopy {
    interrupted:
        "The sponsored task was interrupted before it finished. The changes it made before it stopped are still in your files: review them, or undo them from the conversation above.",
    failed:
        "The sponsored task failed before it finished. The changes it made before it stopped are still in your files: review them, or undo them from the conversation above.",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdict_gives_partial_edits_for_early_end_with_changes() {
        assert_eq!(
            sponsored_in_place_verdict(
                SponsoredTurnEnding::Completed,
                2,
                Some(true),
                false
            ),
            SponsoredInPlaceVerdict::Delivered
        );
        assert_eq!(
            sponsored_in_place_verdict(
                SponsoredTurnEnding::Closed,
                2,
                Some(true),
                false
            ),
            SponsoredInPlaceVerdict::PartialEdits
        );
        assert_eq!(
            sponsored_in_place_verdict(
                SponsoredTurnEnding::Completed,
                0,
                Some(false),
                true
            ),
            SponsoredInPlaceVerdict::ModelNeverRan
        );
    }

    #[test]
    fn diagnostic_uses_singular_file_count() {
        assert_eq!(
            sponsored_partial_edits_diagnostic("turn stopped", 1),
            "turn stopped; the turn ended early, so its partial changes (1 file) were left in the workspace and not reported as delivered"
        );
        assert!(sponsored_partial_edits_diagnostic("turn completed", 2)
            .contains("verification failed"));
    }
}
