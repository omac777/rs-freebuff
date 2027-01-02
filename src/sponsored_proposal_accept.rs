//! One-click Accept for a sponsored proposal card.
//! Ported from `cli/src/utils/sponsored-proposal-accept.ts`.
//!
//! Fetches the exact reviewed procedure through the preview route, then calls
//! funded Accept bound to that `procedureSha256` and queues the local run.
//! Re-checks chat epoch, auth token, project root and live card state after
//! the preview await. Never auto-retries on `procedure_changed`. Always clears
//! both the busy ref and the block's `busy` flag on every exit.

use async_trait::async_trait;
use serde_json::Value;

use crate::sponsored_consent::{SPONSORED_CONSENT_NO_NAME, sponsored_consent_name};
use crate::terminal_safe_text::sanitize_terminal_text;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredProposal {
    pub id: String,
    pub advertiser_name: String,
    pub headline: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredProposalBlock {
    pub proposal: SponsoredProposal,
    pub busy: bool,
    pub menu_open: bool,
    pub answered: bool,
    pub dock_released: bool,
    pub refresh_unavailable: bool,
    pub run_started: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SponsoredProposalBlockPatch {
    pub busy: Option<bool>,
    pub menu_open: Option<bool>,
    pub run_started: Option<bool>,
}

/// The preview result: a minted run id and the reviewed consent, or the
/// sentence to show the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredProposalPreview {
    Ready { run_id: String },
    Refused { message: String },
}

/// What funded Accept said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredProposalAcceptOutcome {
    Started,
    Declined,
    Failed { message: String },
}

impl SponsoredProposalAcceptOutcome {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Started)
    }
}

#[async_trait(?Send)]
pub trait SponsoredProposalAcceptRun {
    async fn consent_for(
        &self,
        proposal: &SponsoredProposal,
        task: Option<&Value>,
    ) -> Result<SponsoredProposalPreview, String>;

    async fn accept(
        &self,
        proposal: &SponsoredProposal,
        run_id: &str,
        task: Option<&Value>,
        account_notice_shown: bool,
    ) -> Result<SponsoredProposalAcceptOutcome, String>;

    async fn interrupt(&self, reason: &str) -> Result<(), String>;
}

pub trait SponsoredProposalAcceptDeps {
    fn find_proposal_block(&self, target: &str) -> Option<SponsoredProposalBlock>;
    fn patch_proposal_block(
        &self,
        target: &str,
        patch: &SponsoredProposalBlockPatch,
        proposal_id: Option<&str>,
    );
    fn get_task_evidence(&self) -> Option<Value>;
    fn get_project_root(&self) -> String;
    fn get_chat_epoch(&self) -> i64;
    fn get_auth_token(&self) -> Option<String>;
    fn get_run(
        &self,
        project_root: &str,
    ) -> Result<Box<dyn SponsoredProposalAcceptRun>, String>;
    fn post_system_message(&self, text: &str);
    fn log_debug(&self, error: &str, message: &str);
    fn busy(&self) -> bool;
    fn set_busy(&self, busy: bool);
}

#[allow(clippy::too_many_arguments)]
async fn run_accept_flow(
    target: &str,
    proposal: &SponsoredProposal,
    task: Option<&Value>,
    account_notice_shown: bool,
    start_epoch: i64,
    start_auth: Option<&str>,
    start_root: &str,
    deps: &dyn SponsoredProposalAcceptDeps,
) -> Option<bool> {
    let same_session = || {
        deps.get_chat_epoch() == start_epoch
            && deps.get_auth_token().as_deref() == start_auth
            && deps.get_project_root() == start_root
    };
    let still_live_card = || {
        if !same_session() {
            return false;
        }
        let Some(current) = deps.find_proposal_block(target) else {
            return false;
        };
        current.proposal.id == proposal.id
            && !current.answered
            && !current.dock_released
            && !current.refresh_unavailable
    };

    let run = match deps.get_run(start_root) {
        Ok(run) => run,
        Err(error) => {
            deps.log_debug(&error, "[sponsored-run] preview failed");
            if same_session() {
                deps.post_system_message("Could not review this sponsored task. Try again.");
            }
            return None;
        }
    };

    let preview = match run.consent_for(proposal, task).await {
        Ok(preview) => preview,
        Err(error) => {
            deps.log_debug(&error, "[sponsored-run] preview failed");
            if same_session() {
                deps.post_system_message("Could not review this sponsored task. Try again.");
            }
            return None;
        }
    };
    let run_id = match preview {
        SponsoredProposalPreview::Ready { run_id } => run_id,
        SponsoredProposalPreview::Refused { message } => {
            if same_session() {
                deps.post_system_message(&message);
            }
            return None;
        }
    };

    // `/new`, logout, or a replaced/answered card arrived while preview was
    // in flight: discard the stale preview without funding or starting it.
    if !still_live_card() {
        return None;
    }

    let outcome = match run.accept(proposal, &run_id, task, account_notice_shown).await {
        Ok(outcome) => outcome,
        Err(error) => {
            deps.log_debug(&error, "[sponsored-run] accept failed");
            SponsoredProposalAcceptOutcome::Failed {
                message: "Could not start this sponsored task. Try again.".to_string(),
            }
        }
    };

    let ok = outcome.is_ok();
    if ok && !same_session() {
        if let Err(error) = run.interrupt("chat-changed").await {
            deps.log_debug(&error, "[sponsored-run] chat-changed interrupt failed");
        }
        return None;
    }

    if ok {
        return Some(true);
    }
    if !same_session() {
        return None;
    }
    let message = match outcome {
        SponsoredProposalAcceptOutcome::Failed { message } => message,
        _ => "The sponsored task was not started.".to_string(),
    };
    deps.post_system_message(&message);
    None
}

/// Start the one-click Accept flow. Returns `false` when the card is not in a
/// state that can accept (the caller does nothing); `true` when the flow ran.
pub async fn start_sponsored_proposal_accept(
    target: &str,
    account_notice_shown: bool,
    deps: &dyn SponsoredProposalAcceptDeps,
) -> bool {
    let Some(block) = deps.find_proposal_block(target) else {
        return false;
    };
    if block.busy
        || block.answered
        || block.dock_released
        || block.refresh_unavailable
        || deps.busy()
    {
        return false;
    }
    let safe_name = sanitize_terminal_text(&block.proposal.advertiser_name);
    if sponsored_consent_name(Some(&safe_name)).is_empty() {
        deps.post_system_message(SPONSORED_CONSENT_NO_NAME);
        return false;
    }

    let proposal = block.proposal.clone();
    let proposal_id = proposal.id.clone();
    let task = deps.get_task_evidence();
    let start_epoch = deps.get_chat_epoch();
    let start_auth = deps.get_auth_token();
    let start_root = deps.get_project_root();

    deps.set_busy(true);
    deps.patch_proposal_block(
        target,
        &SponsoredProposalBlockPatch {
            busy: Some(true),
            menu_open: Some(false),
            run_started: None,
        },
        Some(&proposal_id),
    );

    let started = run_accept_flow(
        target,
        &proposal,
        task.as_ref(),
        account_notice_shown,
        start_epoch,
        start_auth.as_deref(),
        &start_root,
        deps,
    )
    .await;

    let run_started = if started == Some(true) { Some(true) } else { None };
    deps.patch_proposal_block(
        target,
        &SponsoredProposalBlockPatch {
            busy: Some(false),
            menu_open: None,
            run_started,
        },
        Some(&proposal_id),
    );
    deps.set_busy(false);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    const TARGET: &str = "acme/deploys";

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Behavior {
        Normal,
        ProcedureChanged,
        GetRunError,
        ChangeEpochOnPreview,
        ChangeEpochOnAccept,
    }

    struct MockState {
        block: Option<SponsoredProposalBlock>,
        epoch: i64,
        auth_token: Option<String>,
        project_root: String,
        patches: Vec<(String, SponsoredProposalBlockPatch, Option<String>)>,
        messages: Vec<String>,
        accept_calls: Vec<(String, bool)>,
        accepts: u32,
        interrupts: Vec<String>,
        busy: bool,
    }

    fn new_state() -> MockState {
        MockState {
            block: Some(SponsoredProposalBlock {
                proposal: SponsoredProposal {
                    id: "proposal-1".to_string(),
                    advertiser_name: "Acme Deploys".to_string(),
                    headline: "Add deploy previews".to_string(),
                    body: "Preview every pull request.".to_string(),
                },
                busy: false,
                menu_open: false,
                answered: false,
                dock_released: false,
                refresh_unavailable: false,
                run_started: false,
            }),
            epoch: 1,
            auth_token: Some("tok_1".to_string()),
            project_root: "/repo".to_string(),
            patches: Vec::new(),
            messages: Vec::new(),
            accept_calls: Vec::new(),
            accepts: 0,
            interrupts: Vec::new(),
            busy: false,
        }
    }

    struct MockDeps {
        state: Rc<RefCell<MockState>>,
        behavior: Behavior,
    }

    impl SponsoredProposalAcceptDeps for MockDeps {
        fn find_proposal_block(&self, target: &str) -> Option<SponsoredProposalBlock> {
            if target != TARGET {
                return None;
            }
            self.state.borrow().block.clone()
        }

        fn patch_proposal_block(
            &self,
            target: &str,
            patch: &SponsoredProposalBlockPatch,
            proposal_id: Option<&str>,
        ) {
            let mut state = self.state.borrow_mut();
            state
                .patches
                .push((target.to_string(), patch.clone(), proposal_id.map(str::to_string)));
            if let Some(block) = state.block.as_mut() {
                if proposal_id.is_some_and(|id| block.proposal.id != id) {
                    return;
                }
                if let Some(busy) = patch.busy {
                    block.busy = busy;
                }
                if let Some(menu_open) = patch.menu_open {
                    block.menu_open = menu_open;
                }
                if let Some(run_started) = patch.run_started {
                    block.run_started = run_started;
                }
            }
        }

        fn get_task_evidence(&self) -> Option<Value> {
            Some(serde_json::json!({
                "messages": ["Set up deploys"],
                "identity": "task-1"
            }))
        }

        fn get_project_root(&self) -> String {
            self.state.borrow().project_root.clone()
        }

        fn get_chat_epoch(&self) -> i64 {
            self.state.borrow().epoch
        }

        fn get_auth_token(&self) -> Option<String> {
            self.state.borrow().auth_token.clone()
        }

        fn get_run(
            &self,
            _project_root: &str,
        ) -> Result<Box<dyn SponsoredProposalAcceptRun>, String> {
            if self.behavior == Behavior::GetRunError {
                return Err("unresolvable project path".to_string());
            }
            Ok(Box::new(MockRun {
                state: Rc::clone(&self.state),
                behavior: self.behavior,
            }))
        }

        fn post_system_message(&self, text: &str) {
            self.state.borrow_mut().messages.push(text.to_string());
        }

        fn log_debug(&self, _error: &str, _message: &str) {}

        fn busy(&self) -> bool {
            self.state.borrow().busy
        }

        fn set_busy(&self, busy: bool) {
            self.state.borrow_mut().busy = busy;
        }
    }

    struct MockRun {
        state: Rc<RefCell<MockState>>,
        behavior: Behavior,
    }

    #[async_trait(?Send)]
    impl SponsoredProposalAcceptRun for MockRun {
        async fn consent_for(
            &self,
            _proposal: &SponsoredProposal,
            _task: Option<&Value>,
        ) -> Result<SponsoredProposalPreview, String> {
            if self.behavior == Behavior::ChangeEpochOnPreview {
                let mut state = self.state.borrow_mut();
                state.epoch += 1;
                state.block = None;
            }
            Ok(SponsoredProposalPreview::Ready {
                run_id: "run-1".to_string(),
            })
        }

        async fn accept(
            &self,
            _proposal: &SponsoredProposal,
            run_id: &str,
            _task: Option<&Value>,
            account_notice_shown: bool,
        ) -> Result<SponsoredProposalAcceptOutcome, String> {
            {
                let mut state = self.state.borrow_mut();
                state.accepts += 1;
                state
                    .accept_calls
                    .push((run_id.to_string(), account_notice_shown));
                if self.behavior == Behavior::ChangeEpochOnAccept {
                    state.epoch += 1;
                    state.block = None;
                }
            }
            if self.behavior == Behavior::ProcedureChanged {
                return Ok(SponsoredProposalAcceptOutcome::Failed {
                    message: "This sponsored task changed before it could start.".to_string(),
                });
            }
            Ok(SponsoredProposalAcceptOutcome::Started)
        }

        async fn interrupt(&self, reason: &str) -> Result<(), String> {
            self.state
                .borrow_mut()
                .interrupts
                .push(reason.to_string());
            Ok(())
        }
    }

    fn harness(behavior: Behavior) -> (MockDeps, Rc<RefCell<MockState>>) {
        let state = Rc::new(RefCell::new(new_state()));
        let deps = MockDeps {
            state: Rc::clone(&state),
            behavior,
        };
        (deps, state)
    }

    #[tokio::test]
    async fn passes_account_notice_shown_and_marks_run_started() {
        let (deps, state) = harness(Behavior::Normal);
        let started = start_sponsored_proposal_accept(TARGET, true, &deps).await;
        assert!(started);
        let state = state.borrow();
        assert_eq!(state.accept_calls, vec![("run-1".to_string(), true)]);
        let block = state.block.as_ref().expect("block");
        assert!(!block.busy);
        assert!(block.run_started);
        assert!(!state.busy);
    }

    #[tokio::test]
    async fn new_chat_during_preview_skips_funded_accept() {
        let (deps, state) = harness(Behavior::ChangeEpochOnPreview);
        start_sponsored_proposal_accept(TARGET, true, &deps).await;
        let state = state.borrow();
        assert!(state.accept_calls.is_empty());
        assert!(state.messages.is_empty());
        assert!(!state.busy);
    }

    #[tokio::test]
    async fn new_chat_during_accept_interrupts_with_chat_changed() {
        let (deps, state) = harness(Behavior::ChangeEpochOnAccept);
        start_sponsored_proposal_accept(TARGET, false, &deps).await;
        let state = state.borrow();
        assert_eq!(state.interrupts, vec!["chat-changed".to_string()]);
        assert!(!state.busy);
    }

    #[tokio::test]
    async fn procedure_changed_refuses_without_retry() {
        let (deps, state) = harness(Behavior::ProcedureChanged);
        start_sponsored_proposal_accept(TARGET, false, &deps).await;
        let state = state.borrow();
        assert_eq!(state.accepts, 1);
        assert_eq!(
            state.messages,
            vec!["This sponsored task changed before it could start.".to_string()]
        );
        let block = state.block.as_ref().expect("block");
        assert!(!block.busy);
        assert!(!block.run_started);
    }

    #[tokio::test]
    async fn get_run_error_clears_block_busy_and_busy_ref() {
        let (deps, state) = harness(Behavior::GetRunError);
        start_sponsored_proposal_accept(TARGET, false, &deps).await;
        let state = state.borrow();
        let block = state.block.as_ref().expect("block");
        assert!(!block.busy);
        assert!(!state.busy);
        assert_eq!(
            state.messages,
            vec!["Could not review this sponsored task. Try again.".to_string()]
        );
    }
}
