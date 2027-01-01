//! Feedback submission resolution.
//!
//! Port of `cli/src/utils/feedback-submission.ts`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedbackSubmissionResolution {
    pub is_current_submission: bool,
    pub should_settle_submission: bool,
}

pub fn resolve_feedback_submission(
    active_client_feedback_id: Option<&str>,
    submitted_client_feedback_id: &str,
) -> FeedbackSubmissionResolution {
    let is_current_submission =
        active_client_feedback_id == Some(submitted_client_feedback_id);
    FeedbackSubmissionResolution {
        is_current_submission,
        should_settle_submission: is_current_submission
            || active_client_feedback_id.is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_submissions() {
        assert_eq!(
            resolve_feedback_submission(Some("a"), "a"),
            FeedbackSubmissionResolution {
                is_current_submission: true,
                should_settle_submission: true,
            }
        );
        assert_eq!(
            resolve_feedback_submission(None, "a"),
            FeedbackSubmissionResolution {
                is_current_submission: false,
                should_settle_submission: true,
            }
        );
        assert_eq!(
            resolve_feedback_submission(Some("b"), "a"),
            FeedbackSubmissionResolution {
                is_current_submission: false,
                should_settle_submission: false,
            }
        );
    }
}
