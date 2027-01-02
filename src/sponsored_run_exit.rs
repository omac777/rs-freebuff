//! What happens to a sponsored run when the terminal goes away.
//!
//! On exit the current run is interrupted with a signal reason. A remote Cloud
//! run is unaffected; a local run reports its terminal state and leaves its
//! edit receipts on disk for `/ads:undo`.

use async_trait::async_trait;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SponsoredInterruptOutcome {
    pub notice: Option<String>,
}

#[async_trait(?Send)]
pub trait InterruptibleSponsoredRun {
    async fn interrupt(&self, reason: &str) -> SponsoredInterruptOutcome;
}

/// The run that this session started, if any. Most exits have none.
pub trait CurrentSponsoredRun {
    fn current(&self) -> Option<&dyn InterruptibleSponsoredRun>;
}

/// Interrupt the session's current run on a signal exit and return its notice.
pub async fn settle_interrupted_sponsored_run(
    current: Option<&dyn InterruptibleSponsoredRun>,
) -> Option<String> {
    let run = current?;
    let outcome = run.interrupt("signal").await;
    outcome.notice
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct MockRun {
        reasons: Mutex<Vec<String>>,
        notice: Option<String>,
    }

    #[async_trait(?Send)]
    impl InterruptibleSponsoredRun for MockRun {
        async fn interrupt(&self, reason: &str) -> SponsoredInterruptOutcome {
            self.reasons.lock().unwrap().push(reason.to_string());
            SponsoredInterruptOutcome {
                notice: self.notice.clone(),
            }
        }
    }

    #[tokio::test]
    async fn no_current_run_is_a_no_op() {
        assert_eq!(settle_interrupted_sponsored_run(None).await, None);
    }

    #[tokio::test]
    async fn interrupts_with_signal_reason() {
        let run = MockRun {
            reasons: Mutex::new(Vec::new()),
            notice: Some("Stopped. Undo with /ads:undo".to_string()),
        };
        let notice = settle_interrupted_sponsored_run(Some(&run)).await;
        assert_eq!(notice.as_deref(), Some("Stopped. Undo with /ads:undo"));
        assert_eq!(run.reasons.lock().unwrap().as_slice(), ["signal"]);
    }
}
