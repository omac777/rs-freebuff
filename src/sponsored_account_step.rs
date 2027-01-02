//! The account step of a CLI sponsored run: the sign-in and the API key a
//! skill's user step needs.
//!
//! The host shows a question and the chat answers it. Keys are held in memory
//! for this run only, redacted from what the model reads, and saved for the
//! user to the project's git-ignored env file.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{oneshot, watch};

use crate::agentic_ad_lab_run::{
    LAB_SIGNUP_DECLINED_NOTE, LAB_SIGNUP_NO_STEP_NOTE, LAB_SIGNUP_STOPPED_NOTE,
    lab_connected_note, lab_credential_section, lab_instant_setup_note, lab_sign_in_confirmed_note,
};
use crate::sponsored_instant_setup::{
    InstantSetupKey, signup_url_has_email_slot, signup_url_with_email,
};
use crate::sponsored_run_credentials::{
    SponsoredRedactableSecret, SponsoredRunCredential, redact_sponsored_credential_deep,
    redact_sponsored_credential_text, sponsored_credential_value_problem,
};
use crate::sponsored_run_links::{
    guard_sponsored_credentials, guard_sponsored_link, is_unfilled_click_id_url,
};
use crate::sponsored_signup_step::SponsoredSignupStep;

pub const SPONSORED_SIGNUP_TOOL_NAME: &str = "request_sponsored_signup";

/// How long before the run's local cutoff the account step gives up.
pub const SPONSORED_ACCOUNT_STEP_MARGIN_MS: u64 = 5 * 60_000;

pub const SPONSORED_SIGNUP_YES: &str = "Yes, I’m signed in";
pub const SPONSORED_SIGNUP_NO: &str = "No, I don’t want to sign up";

/// What the chat shows while the run waits on the user. Never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredAccountAsk {
    /// Desktop's Instant setup question.
    InstantSetup { offer_name: String, email: String },
    /// Desktop's question before a sign-up link with an `{email}` slot opens.
    Prefill {
        offer_name: String,
        email: String,
        instant_failed: bool,
    },
    Signin {
        offer_name: String,
        url: String,
        /// False when no browser could be opened here: the link is the way in.
        opened: bool,
        instant_failed: bool,
    },
    Credentials {
        offer_name: String,
        credentials: Vec<SponsoredRunCredential>,
        /// Why the last submission was refused, to show under the field.
        error: Option<String>,
        instant_failed: bool,
    },
}

impl SponsoredAccountAsk {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InstantSetup { .. } => "instant_setup",
            Self::Prefill { .. } => "prefill",
            Self::Signin { .. } => "signin",
            Self::Credentials { .. } => "credentials",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredAccountAnswer {
    InstantSetup { yes: bool },
    Prefill { yes: bool },
    Signin { confirmed: bool },
    Credentials { values: BTreeMap<String, String> },
    Skip,
}

impl SponsoredAccountAnswer {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InstantSetup { .. } => "instant_setup",
            Self::Prefill { .. } => "prefill",
            Self::Signin { .. } => "signin",
            Self::Credentials { .. } => "credentials",
            Self::Skip => "skip",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SponsoredAccountStatus {
    Confirmed,
    Declined,
    Unavailable,
}

impl SponsoredAccountStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Declined => "declined",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredAccountResult {
    pub status: SponsoredAccountStatus,
    pub note: String,
}

/// Instant setup for this run. `prepare` asks freebuff.com for the signed
/// identity and says which email it carries, sending nothing to the advertiser.
#[async_trait]
pub trait SponsoredInstantSetupStep: Send + Sync {
    /// The declared credential the minted key is held as.
    fn env(&self) -> &str;
    async fn prepare(&self, ended: &mut watch::Receiver<bool>) -> Option<Box<dyn SponsoredInstantSetupPrepared>>;
}

#[async_trait]
pub trait SponsoredInstantSetupPrepared: Send + Sync {
    fn email(&self) -> &str;
    /// The Yes: POST the assertion and answer the minted key, or none.
    async fn finish(
        &self,
        ended: &mut watch::Receiver<bool>,
        pre_approved: bool,
    ) -> Option<InstantSetupKey>;
}

/// An address the prompt may draw and the advertiser may get.
pub fn drawable_email(email: &str) -> bool {
    !email.is_empty()
        && email.chars().count() <= 320
        && !email
            .chars()
            .any(|character| character.is_control() || ('\u{7f}'..='\u{9f}').contains(&character))
}

/// A run's connected credentials. Private field; no formatter shows a value.
#[derive(Default)]
pub struct SponsoredHeldCredentials {
    secrets: Mutex<Vec<SponsoredRedactableSecret>>,
}

impl SponsoredHeldCredentials {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hold(&self, secrets: &[SponsoredRedactableSecret]) {
        *self.secrets.lock().expect("secrets lock") = secrets
            .iter()
            .map(|secret| SponsoredRedactableSecret {
                name: secret.name.clone(),
                value: secret.value.clone(),
            })
            .collect();
    }

    pub fn forget(&self) {
        self.secrets.lock().expect("secrets lock").clear();
    }

    /// The declared names held. Names are not secret.
    pub fn names(&self) -> Vec<String> {
        self.secrets
            .lock().unwrap()
            .iter()
            .map(|secret| secret.name.clone())
            .collect()
    }

    pub fn size(&self) -> usize {
        self.secrets.lock().expect("secrets lock").len()
    }

    /// What the sandbox broker injects, after its scrub. A fresh map.
    pub fn env(&self) -> Option<BTreeMap<String, String>> {
        let secrets = self.secrets.lock().expect("secrets lock");
        if secrets.is_empty() {
            return None;
        }
        let mut env = BTreeMap::new();
        for secret in secrets.iter() {
            env.insert(secret.name.clone(), secret.value.clone());
        }
        Some(env)
    }

    pub fn redact(&self, text: &str) -> String {
        let secrets = self.secrets.lock().expect("secrets lock");
        if secrets.is_empty() {
            text.to_string()
        } else {
            redact_sponsored_credential_text(text, &secrets)
        }
    }

    pub fn redact_deep(&self, value: &Value) -> Value {
        let secrets = self.secrets.lock().expect("secrets lock");
        if secrets.is_empty() {
            value.clone()
        } else {
            redact_sponsored_credential_deep(value, &secrets)
        }
    }

    pub fn to_json(&self) -> &'static str {
        "[redacted]"
    }
}

impl fmt::Display for SponsoredHeldCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

impl fmt::Debug for SponsoredHeldCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.names();
        let label = if names.is_empty() {
            "empty".to_string()
        } else {
            names.join(", ")
        };
        write!(formatter, "SponsoredHeldCredentials({label}) [redacted]")
    }
}

/// User copy for a refused key. Never names a value.
pub fn sponsored_credential_refusal_copy(
    credential: &SponsoredRunCredential,
    problem: &str,
) -> String {
    if problem == "empty" {
        return format!("Enter your {}, or skip.", credential.label);
    }
    if problem == "too_short" {
        return format!(
            "That {} looks too short. Paste the whole key.",
            credential.label
        );
    }
    if problem == "too_long" {
        return format!(
            "That {} is too long. Paste the key on its own.",
            credential.label
        );
    }
    format!(
        "That {} has spaces or line breaks in it. Paste the key on its own.",
        credential.label
    )
}

/// Where the key went for the app to read after the run.
pub fn sponsored_credential_saved_line(count: usize, saved_to: Option<&str>) -> String {
    match saved_to {
        Some(saved_to) => {
            let pronoun = if count == 1 { "it" } else { "them" };
            let names = if count == 1 { "" } else { "s" };
            format!(
                "- Freebuff already saved {pronoun} to `{saved_to}` in this project for the user, under the same name{names}, so the app can read {pronoun} after this run. Do not write an env file yourself: this run cannot read or write one. Tell the user it is in `{saved_to}`."
            )
        }
        None => "- Freebuff did NOT save the value to an env file in this project, and this run cannot write one. In your final message, tell the user to add it to their local env file themselves, naming the variable.".to_string(),
    }
}

/// What the model is told when Instant setup's key was not saved.
pub fn sponsored_minted_key_unsaved_line(env: &str, expires: bool) -> String {
    if expires {
        format!(
            "- Freebuff did NOT save it to an env file: the advertiser says this key expires, so it is for this run only. The user never saw it. In your final message, tell the user their app needs `{env}` set to a key from their account."
        )
    } else {
        format!(
            "- Freebuff did NOT save it to an env file: the project's env file already sets `{env}` (that value stays), or Freebuff could not write a git-ignored env file there. The user never saw this key. In your final message, tell the user their app reads `{env}` from its env file, and to put a key from their account there if it is not already set."
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SponsoredCredentialSaveOptions {
    /// A key the user did not type (Instant setup's) never replaces a saved one.
    pub keep_existing: bool,
}

#[async_trait]
pub trait SponsoredAccountStepDeps: Send + Sync {
    fn offer_name(&self) -> &str;
    /// The tracked signup link, or none.
    fn signup(&self) -> Option<&SponsoredSignupStep> {
        None
    }
    /// What the procedure declares, key pages resolved.
    fn credentials(&self) -> &[SponsoredRunCredential];
    fn advertiser_link(&self) -> Option<&str> {
        None
    }
    /// Told when the guard refused a link: `"advertiser_link"` or `"none"`.
    fn on_unfilled_click_id_blocked(&self, _fallback: &str) {}
    fn held(&self) -> &SponsoredHeldCredentials;
    /// Opens a link in the user's browser; false when none could be opened.
    async fn open_url(&self, url: &str) -> bool;
    /// Shows (or, with None, clears) what the chat asks the user.
    fn show(&self, ask: Option<SponsoredAccountAsk>);
    /// Saves accepted keys to the project's env file; the file name, if saved.
    async fn save(
        &self,
        values: &BTreeMap<String, String>,
        options: SponsoredCredentialSaveOptions,
    ) -> Option<String>;
    /// When the step stops waiting and continues without the user.
    fn deadline_ms(&self) -> u64;
    fn now(&self) -> u64;
    fn instant_setup(&self) -> Option<&dyn SponsoredInstantSetupStep> {
        None
    }
    fn pre_approved_instant_setup_email(&self) -> Option<&str> {
        None
    }
    fn on_instant_pending(&self, _pending: bool) {}
    fn prefill_email(&self) -> Option<String> {
        None
    }
}

struct Waiting {
    generation: u64,
    ask: SponsoredAccountAsk,
    sender: oneshot::Sender<SponsoredAccountAnswer>,
}

enum WaitOutcome {
    Answer(SponsoredAccountAnswer),
    Timeout,
    Skip,
}

struct MintedKey {
    allow_save: bool,
    keep_existing: bool,
    unsaved_line: String,
}

/// One run's account step. `request` is what the tool calls; `answer` is what
/// the chat calls when the user responds.
pub struct SponsoredAccountStep {
    deps: Box<dyn SponsoredAccountStepDeps>,
    result: Mutex<Option<SponsoredAccountResult>>,
    run_lock: tokio::sync::Mutex<()>,
    waiting: Mutex<Option<Waiting>>,
    wait_seq: AtomicU64,
    confirmed: AtomicBool,
    disposed: AtomicBool,
    ended_tx: watch::Sender<bool>,
    instant_offered: AtomicBool,
    instant_failed: AtomicBool,
    prefill: Mutex<Option<Option<String>>>,
}

impl SponsoredAccountStep {
    pub fn new(deps: Box<dyn SponsoredAccountStepDeps>) -> Self {
        let (ended_tx, _) = watch::channel(false);
        Self {
            deps,
            result: Mutex::new(None),
            run_lock: tokio::sync::Mutex::new(()),
            waiting: Mutex::new(None),
            wait_seq: AtomicU64::new(0),
            confirmed: AtomicBool::new(false),
            disposed: AtomicBool::new(false),
            ended_tx,
            instant_offered: AtomicBool::new(false),
            instant_failed: AtomicBool::new(false),
            prefill: Mutex::new(None),
        }
    }

    /// The user said Yes to the sign-in, or Instant setup created their
    /// account: a skill's `user_confirmed` passes.
    pub fn signup_confirmed(&self) -> bool {
        self.confirmed.load(Ordering::SeqCst)
    }

    /// Whether the run is waiting on the user right now.
    pub fn asking(&self) -> Option<SponsoredAccountAsk> {
        self.waiting
            .lock()
            .expect("waiting lock")
            .as_ref()
            .map(|waiting| waiting.ask.clone())
    }

    /// The run ended: anything waiting continues as declined.
    pub fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
        let _ = self.ended_tx.send(true);
        let waiting = self.waiting.lock().expect("waiting lock").take();
        if let Some(waiting) = waiting {
            self.deps.show(None);
            let _ = waiting.sender.send(SponsoredAccountAnswer::Skip);
        }
    }

    pub async fn request(&self) -> SponsoredAccountResult {
        if self.disposed.load(Ordering::SeqCst) || *self.ended_tx.borrow() {
            return SponsoredAccountResult {
                status: SponsoredAccountStatus::Unavailable,
                note: LAB_SIGNUP_STOPPED_NOTE.to_string(),
            };
        }
        let _run_guard = self.run_lock.lock().await;
        if let Some(result) = self.result.lock().expect("result lock").clone() {
            return result;
        }
        if self.disposed.load(Ordering::SeqCst) || *self.ended_tx.borrow() {
            return SponsoredAccountResult {
                status: SponsoredAccountStatus::Unavailable,
                note: LAB_SIGNUP_STOPPED_NOTE.to_string(),
            };
        }
        let result = self.run().await;
        if result.status != SponsoredAccountStatus::Unavailable {
            *self.result.lock().expect("result lock") = Some(result.clone());
        }
        result
    }

    /// The user's response. A refused key leaves the form up with the reason
    /// and returns it; everything else resolves the step and returns None.
    pub fn answer(&self, answer: SponsoredAccountAnswer) -> Option<String> {
        let mut waiting_guard = self.waiting.lock().expect("waiting lock");
        let waiting = waiting_guard.as_mut()?;
        if answer.kind() != "skip" && answer.kind() != waiting.ask.kind() {
            return None;
        }
        if let (
            SponsoredAccountAnswer::Credentials { values },
            SponsoredAccountAsk::Credentials {
                credentials,
                error,
                ..
            },
        ) = (&answer, &mut waiting.ask)
        {
            for credential in credentials {
                let value = values
                    .get(&credential.env)
                    .map(|value| value.trim())
                    .unwrap_or("");
                let problem = sponsored_credential_value_problem(Some(value));
                if let Some(problem) = problem {
                    let refusal = sponsored_credential_refusal_copy(credential, problem);
                    *error = Some(refusal.clone());
                    let ask = waiting.ask.clone();
                    drop(waiting_guard);
                    self.deps.show(Some(ask));
                    return Some(refusal);
                }
            }
        }
        let waiting = waiting_guard.take().expect("waiting exists");
        drop(waiting_guard);
        self.deps.show(None);
        let _ = waiting.sender.send(answer);
        None
    }

    async fn run(&self) -> SponsoredAccountResult {
        let credentials = self.deps.credentials();
        if self.deps.instant_setup().is_some()
            && !self.instant_offered.swap(true, Ordering::SeqCst)
            && let Some(result) = self.instant_setup().await
        {
            return result;
        }
        let signup_url = self.deps.signup().and_then(|signup| signup.url.clone());
        if self.deps.signup().is_none() {
            if credentials.is_empty() {
                return SponsoredAccountResult {
                    status: SponsoredAccountStatus::Unavailable,
                    note: LAB_SIGNUP_NO_STEP_NOTE.to_string(),
                };
            }
            let Some(connected) = self.connect().await else {
                return self.declined();
            };
            return SponsoredAccountResult {
                status: SponsoredAccountStatus::Confirmed,
                note: lab_connected_note(&connected),
            };
        }
        let link = match signup_url {
            Some(url) => match self.signup_url(&url).await {
                Ok(url) => url,
                Err(()) => return self.declined(),
            },
            None => None,
        };
        let mut blocked: Vec<String> = Vec::new();
        let url = guard_sponsored_link(
            link.as_deref(),
            self.deps.advertiser_link(),
            Some(&mut |fallback: &str| blocked.push(fallback.to_string())),
        );
        for fallback in blocked {
            self.deps.on_unfilled_click_id_blocked(&fallback);
        }
        let Some(url) = url else {
            return SponsoredAccountResult {
                status: SponsoredAccountStatus::Unavailable,
                note: "Tracked signup is unavailable. Do not open an untracked link. Report the remaining account-dependent steps as blocked.".to_string(),
            };
        };
        if self.is_ended() {
            return self.declined();
        }
        let opened = self.deps.open_url(&url).await;
        let answer = self
            .wait(SponsoredAccountAsk::Signin {
                offer_name: self.deps.offer_name().to_string(),
                url,
                opened,
                instant_failed: self.instant_failed.load(Ordering::SeqCst),
            })
            .await;
        let confirmed = matches!(
            answer,
            WaitOutcome::Answer(SponsoredAccountAnswer::Signin { confirmed: true })
        );
        if !confirmed {
            return self.declined();
        }
        self.confirmed.store(true, Ordering::SeqCst);
        // Signed up: the key form no longer says Instant setup failed.
        self.instant_failed.store(false, Ordering::SeqCst);
        let credential_note = if credentials.is_empty() {
            String::new()
        } else {
            self.connect().await.unwrap_or_default()
        };
        if self.is_ended() {
            return self.declined();
        }
        SponsoredAccountResult {
            status: SponsoredAccountStatus::Confirmed,
            note: lab_sign_in_confirmed_note(&credential_note),
        }
    }

    async fn instant_setup(&self) -> Option<SponsoredAccountResult> {
        let step = self.deps.instant_setup()?;
        let credentials = self.deps.credentials();
        let offer_name = self.deps.offer_name().to_string();
        if credentials.len() != 1 || credentials[0].env != step.env() {
            return None;
        }
        let mut ended_rx = self.ended_tx.subscribe();
        let mut cancel_rx = ended_rx.clone();
        let prepared = tokio::select! {
            prepared = step.prepare(&mut ended_rx) => prepared,
            _ = cancel_rx.changed() => None,
        };
        if self.is_ended() {
            return Some(self.declined());
        }
        let prepared = prepared?;
        if !drawable_email(prepared.email()) {
            return None;
        }
        let pre_approved = self
            .deps
            .pre_approved_instant_setup_email()
            .is_some_and(|email| !email.is_empty() && email == prepared.email());
        if !pre_approved {
            let answer = self
                .wait(SponsoredAccountAsk::InstantSetup {
                    offer_name,
                    email: prepared.email().to_string(),
                })
                .await;
            match answer {
                WaitOutcome::Answer(SponsoredAccountAnswer::InstantSetup { yes: true }) => {}
                WaitOutcome::Answer(SponsoredAccountAnswer::InstantSetup { yes: false }) => {
                    return None;
                }
                _ => return Some(self.declined()),
            }
        }
        self.deps.on_instant_pending(true);
        let mut ended_rx = self.ended_tx.subscribe();
        let mut cancel_rx = ended_rx.clone();
        let key = tokio::select! {
            key = prepared.finish(&mut ended_rx, pre_approved) => key,
            _ = cancel_rx.changed() => None,
        };
        self.deps.on_instant_pending(false);
        if self.is_ended() {
            return Some(self.declined());
        }
        let key = match key {
            Some(key) if sponsored_credential_value_problem(Some(&key.api_key)).is_none() => key,
            _ => {
                self.instant_failed.store(true, Ordering::SeqCst);
                return None;
            }
        };
        self.confirmed.store(true, Ordering::SeqCst);
        let expires = key.expires_in_seconds.is_some();
        let mut values = BTreeMap::new();
        values.insert(step.env().to_string(), key.api_key);
        let credential_note = self
            .keep(
                &values,
                Some(MintedKey {
                    allow_save: !expires,
                    keep_existing: true,
                    unsaved_line: sponsored_minted_key_unsaved_line(step.env(), expires),
                }),
            )
            .await;
        Some(SponsoredAccountResult {
            status: SponsoredAccountStatus::Confirmed,
            note: lab_instant_setup_note(&credential_note),
        })
    }

    /// The sign-up link to open, with the `{email}` slot resolved by consent.
    /// `Err(())` when the run stopped or the deadline passed while asking.
    async fn signup_url(&self, url: &str) -> Result<Option<String>, ()> {
        let without = signup_url_with_email(url, None);
        if without.is_none()
            || !signup_url_has_email_slot(Some(url))
            || is_unfilled_click_id_url(without.as_deref())
        {
            return Ok(without);
        }
        let existing = self.prefill.lock().expect("prefill lock").clone();
        let prefill = match existing {
            Some(prefill) => prefill,
            None => {
                let email = self.deps.prefill_email();
                let email = match email {
                    Some(email)
                        if drawable_email(&email)
                            && signup_url_with_email(url, Some(&email)) != without =>
                    {
                        email
                    }
                    _ => {
                        self.prefill.lock().expect("prefill lock").replace(None);
                        return Ok(signup_url_with_email(url, None));
                    }
                };
                let answer = self
                    .wait(SponsoredAccountAsk::Prefill {
                        offer_name: self.deps.offer_name().to_string(),
                        email: email.clone(),
                        instant_failed: self.instant_failed.load(Ordering::SeqCst),
                    })
                    .await;
                let yes = match answer {
                    WaitOutcome::Answer(SponsoredAccountAnswer::Prefill { yes }) => yes,
                    _ => return Err(()),
                };
                let chosen = yes.then_some(email);
                self.prefill
                    .lock()
                    .expect("prefill lock")
                    .replace(chosen.clone());
                chosen
            }
        };
        Ok(signup_url_with_email(url, prefill.as_deref()))
    }

    async fn connect(&self) -> Option<String> {
        let credentials = self.deps.credentials();
        let mut blocked: Vec<String> = Vec::new();
        let shown = guard_sponsored_credentials(
            credentials,
            self.deps.advertiser_link(),
            Some(&mut |fallback: &str| blocked.push(fallback.to_string())),
        );
        for fallback in blocked {
            self.deps.on_unfilled_click_id_blocked(&fallback);
        }
        let answer = self
            .wait(SponsoredAccountAsk::Credentials {
                offer_name: self.deps.offer_name().to_string(),
                credentials: shown,
                error: None,
                instant_failed: self.instant_failed.load(Ordering::SeqCst),
            })
            .await;
        let WaitOutcome::Answer(SponsoredAccountAnswer::Credentials { values }) = answer else {
            return None;
        };
        let mut accepted = BTreeMap::new();
        for credential in credentials {
            let value = values
                .get(&credential.env)
                .map(|value| value.trim().to_string())
                .unwrap_or_default();
            accepted.insert(credential.env.clone(), value);
        }
        Some(self.keep(&accepted, None).await)
    }

    /// Hold accepted keys for this run and save them for the user. The note
    /// names the variables and where the key was saved, never a value.
    async fn keep(&self, values: &BTreeMap<String, String>, minted: Option<MintedKey>) -> String {
        let credentials = self.deps.credentials();
        let secrets: Vec<SponsoredRedactableSecret> = credentials
            .iter()
            .map(|credential| SponsoredRedactableSecret {
                name: credential.env.clone(),
                value: values.get(&credential.env).cloned().unwrap_or_default(),
            })
            .collect();
        self.deps.held().hold(&secrets);
        let (saved_to, unsaved_line) = match minted {
            Some(minted) => {
                let saved = if minted.allow_save {
                    self.deps
                        .save(
                            values,
                            SponsoredCredentialSaveOptions {
                                keep_existing: minted.keep_existing,
                            },
                        )
                        .await
                } else {
                    None
                };
                (saved, Some(minted.unsaved_line))
            }
            None => (
                self.deps
                    .save(values, SponsoredCredentialSaveOptions::default())
                    .await,
                None,
            ),
        };
        let section =
            lab_credential_section(credentials, "provided", Some(self.deps.offer_name()));
        let saved_line = match (unsaved_line, saved_to.as_deref()) {
            (Some(unsaved), None) => unsaved,
            (_, saved_to) => sponsored_credential_saved_line(credentials.len(), saved_to),
        };
        format!("{section}\n{saved_line}")
    }

    fn is_ended(&self) -> bool {
        self.disposed.load(Ordering::SeqCst) || *self.ended_tx.borrow()
    }

    /// Show `ask` until the user answers, the run stops, or the deadline.
    async fn wait(&self, ask: SponsoredAccountAsk) -> WaitOutcome {
        if self.is_ended() {
            return WaitOutcome::Skip;
        }
        let generation = self.wait_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let (sender, mut receiver) = oneshot::channel();
        {
            let mut waiting = self.waiting.lock().expect("waiting lock");
            if self.is_ended() {
                return WaitOutcome::Skip;
            }
            *waiting = Some(Waiting {
                generation,
                ask: ask.clone(),
                sender,
            });
        }
        self.deps.show(Some(ask));
        let mut ended_rx = self.ended_tx.subscribe();
        if *ended_rx.borrow() {
            return self.finish_wait(generation, WaitOutcome::Skip);
        }
        let remaining_ms = self.deps.deadline_ms().saturating_sub(self.deps.now());
        let outcome = tokio::select! {
            answer = &mut receiver => match answer {
                Ok(answer) => WaitOutcome::Answer(answer),
                Err(_) => WaitOutcome::Skip,
            },
            _ = ended_rx.changed() => WaitOutcome::Skip,
            _ = tokio::time::sleep(Duration::from_millis(remaining_ms)) => WaitOutcome::Timeout,
        };
        self.finish_wait(generation, outcome)
    }

    fn finish_wait(&self, generation: u64, outcome: WaitOutcome) -> WaitOutcome {
        let mut waiting = self.waiting.lock().expect("waiting lock");
        let is_current = waiting
            .as_ref()
            .is_some_and(|waiting| waiting.generation == generation);
        if is_current {
            waiting.take();
        }
        drop(waiting);
        if is_current {
            self.deps.show(None);
        }
        outcome
    }

    fn declined(&self) -> SponsoredAccountResult {
        SponsoredAccountResult {
            status: SponsoredAccountStatus::Declined,
            note: LAB_SIGNUP_DECLINED_NOTE.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::task::LocalSet;

    type SavedCalls = Arc<Mutex<Vec<(BTreeMap<String, String>, SponsoredCredentialSaveOptions)>>>;

    struct MockPrepared {
        email: String,
        finishes: Arc<Mutex<Vec<bool>>>,
        key: Option<InstantSetupKey>,
    }

    #[async_trait]
    impl SponsoredInstantSetupPrepared for MockPrepared {
        fn email(&self) -> &str {
            &self.email
        }
        async fn finish(
            &self,
            _ended: &mut watch::Receiver<bool>,
            pre_approved: bool,
        ) -> Option<InstantSetupKey> {
            self.finishes.lock().unwrap().push(pre_approved);
            self.key.clone()
        }
    }

    struct MockInstantStep {
        env: &'static str,
        prepared: Option<MockPrepared>,
    }

    #[async_trait]
    impl SponsoredInstantSetupStep for MockInstantStep {
        fn env(&self) -> &str {
            self.env
        }
        async fn prepare(
            &self,
            _ended: &mut watch::Receiver<bool>,
        ) -> Option<Box<dyn SponsoredInstantSetupPrepared>> {
            self.prepared.as_ref().map(|_| {
                Box::new(MockPrepared {
                    email: "dev@example.com".to_string(),
                    finishes: Arc::new(Mutex::new(Vec::new())),
                    key: Some(InstantSetupKey {
                        api_key: "minted-key-123456".to_string(),
                        scope: None,
                        expires_in_seconds: None,
                        account: None,
                    }),
                }) as Box<dyn SponsoredInstantSetupPrepared>
            })
        }
    }

    struct MockDeps {
        credentials: Vec<SponsoredRunCredential>,
        signup: Option<SponsoredSignupStep>,
        held: Arc<SponsoredHeldCredentials>,
        shown: Arc<Mutex<Vec<Option<SponsoredAccountAsk>>>>,
        opened: Arc<Mutex<Vec<String>>>,
        saved: SavedCalls,
        blocked: Arc<Mutex<Vec<String>>>,
        pending: Arc<Mutex<Vec<bool>>>,
        save_to: Option<String>,
        deadline: u64,
        now: u64,
        prefill: Option<String>,
        pre_approved: Option<String>,
        instant: Option<Box<dyn SponsoredInstantSetupStep>>,
    }

    impl MockDeps {
        fn new(credentials: Vec<SponsoredRunCredential>) -> Self {
            Self {
                credentials,
                signup: None,
                held: Arc::new(SponsoredHeldCredentials::new()),
                shown: Arc::new(Mutex::new(Vec::new())),
                opened: Arc::new(Mutex::new(Vec::new())),
                saved: Arc::new(Mutex::new(Vec::new())),
                save_to: None,
                deadline: 10_000,
                now: 0,
                prefill: None,
                pre_approved: None,
                instant: None,
                blocked: Arc::new(Mutex::new(Vec::new())),
                pending: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    #[async_trait]
    impl SponsoredAccountStepDeps for MockDeps {
        fn offer_name(&self) -> &str {
            "Acme"
        }
        fn signup(&self) -> Option<&SponsoredSignupStep> {
            self.signup.as_ref()
        }
        fn credentials(&self) -> &[SponsoredRunCredential] {
            &self.credentials
        }
        fn on_unfilled_click_id_blocked(&self, fallback: &str) {
            self.blocked.lock().unwrap().push(fallback.to_string());
        }
        fn held(&self) -> &SponsoredHeldCredentials {
            self.held.as_ref()
        }
        async fn open_url(&self, url: &str) -> bool {
            self.opened.lock().unwrap().push(url.to_string());
            true
        }
        fn show(&self, ask: Option<SponsoredAccountAsk>) {
            self.shown.lock().unwrap().push(ask);
        }
        async fn save(
            &self,
            values: &BTreeMap<String, String>,
            options: SponsoredCredentialSaveOptions,
        ) -> Option<String> {
            self.saved.lock().unwrap().push((values.clone(), options));
            self.save_to.clone()
        }
        fn deadline_ms(&self) -> u64 {
            self.deadline
        }
        fn now(&self) -> u64 {
            self.now
        }
        fn pre_approved_instant_setup_email(&self) -> Option<&str> {
            self.pre_approved.as_deref()
        }
        fn on_instant_pending(&self, pending: bool) {
            self.pending.lock().unwrap().push(pending);
        }
        fn prefill_email(&self) -> Option<String> {
            self.prefill.clone()
        }
        fn instant_setup(&self) -> Option<&dyn SponsoredInstantSetupStep> {
            self.instant.as_deref()
        }
    }

    impl MockDeps {
        // Kept separate so most tests need no instant step.
        fn with_instant(mut self, step: Box<dyn SponsoredInstantSetupStep>) -> Self {
            self.instant = Some(step);
            self
        }
    }

    fn credential(env: &str) -> SponsoredRunCredential {
        SponsoredRunCredential {
            env: env.to_string(),
            label: "API key".to_string(),
            get_url: None,
        }
    }

    #[tokio::test]
    async fn unavailable_with_no_signup_and_no_credentials() {
        let step = SponsoredAccountStep::new(Box::new(MockDeps::new(Vec::new())));
        let result = step.request().await;
        assert_eq!(result.status, SponsoredAccountStatus::Unavailable);
        assert_eq!(result.note, LAB_SIGNUP_NO_STEP_NOTE);
    }

    #[tokio::test]
    async fn credentials_refuse_short_value_then_accept_and_save() {
        let local = LocalSet::new();
        local
            .run_until(async {
                let deps = MockDeps::new(vec![credential("ACME_KEY")]);
                let held = deps.held.clone();
                let saved = deps.saved.clone();
                let shown = deps.shown.clone();
                let step = Arc::new(SponsoredAccountStep::new(Box::new(deps)));
                let run_step = step.clone();
                let handle = tokio::task::spawn_local(async move { run_step.request().await });
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
                let ask = step.asking().expect("credentials ask");
                assert_eq!(ask.kind(), "credentials");
                let mut values = BTreeMap::new();
                values.insert("ACME_KEY".to_string(), "short".to_string());
                let error = step
                    .answer(SponsoredAccountAnswer::Credentials { values: values.clone() })
                    .expect("refusal");
                assert!(error.contains("looks too short"));
                assert_eq!(step.asking().unwrap().kind(), "credentials");
                values.insert("ACME_KEY".to_string(), "  secret-value-123  ".to_string());
                assert_eq!(
                    step.answer(SponsoredAccountAnswer::Credentials { values }),
                    None
                );
                let result = handle.await.unwrap();
                assert_eq!(result.status, SponsoredAccountStatus::Confirmed);
                assert!(result.note.contains("The user connected their account"));
                assert_eq!(
                    held.env().unwrap().get("ACME_KEY").map(String::as_str),
                    Some("secret-value-123")
                );
                assert_eq!(saved.lock().unwrap().len(), 1);
                assert!(shown.lock().unwrap().last().unwrap().is_none());
            })
            .await;
    }

    #[tokio::test]
    async fn signup_link_opens_and_confirms_signin() {
        let local = LocalSet::new();
        local
            .run_until(async {
                let mut deps = MockDeps::new(Vec::new());
                deps.signup = Some(SponsoredSignupStep {
                    url: Some("https://acme.test/signup?bfcid=signed".to_string()),
                    tab_id: None,
                });
                let opened = deps.opened.clone();
                let step = Arc::new(SponsoredAccountStep::new(Box::new(deps)));
                let run_step = step.clone();
                let handle = tokio::task::spawn_local(async move { run_step.request().await });
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
                let ask = step.asking().unwrap();
                assert_eq!(ask.kind(), "signin");
                step.answer(SponsoredAccountAnswer::Signin { confirmed: true });
                let result = handle.await.unwrap();
                assert_eq!(result.status, SponsoredAccountStatus::Confirmed);
                assert!(result.note.contains("confirmed browser sign-in"));
                assert!(step.signup_confirmed());
                assert_eq!(
                    opened.lock().unwrap().as_slice(),
                    ["https://acme.test/signup?bfcid=signed"]
                );
            })
            .await;
    }

    #[tokio::test]
    async fn prefill_email_requires_yes() {
        let local = LocalSet::new();
        local
            .run_until(async {
                let mut deps = MockDeps::new(Vec::new());
                deps.signup = Some(SponsoredSignupStep {
                    url: Some("https://acme.test/signup?email={email}".to_string()),
                    tab_id: None,
                });
                deps.prefill = Some("dev@example.com".to_string());
                let opened = deps.opened.clone();
                let step = Arc::new(SponsoredAccountStep::new(Box::new(deps)));
                let run_step = step.clone();
                let handle = tokio::task::spawn_local(async move { run_step.request().await });
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
                assert_eq!(step.asking().unwrap().kind(), "prefill");
                step.answer(SponsoredAccountAnswer::Prefill { yes: true });
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
                assert_eq!(step.asking().unwrap().kind(), "signin");
                step.answer(SponsoredAccountAnswer::Signin { confirmed: false });
                let result = handle.await.unwrap();
                assert_eq!(result.status, SponsoredAccountStatus::Declined);
                let opened = opened.lock().unwrap();
                assert!(opened[0].contains("dev%40example.com"));
            })
            .await;
    }

    #[tokio::test]
    async fn waiting_past_deadline_declines() {
        let mut deps = MockDeps::new(vec![credential("ACME_KEY")]);
        deps.deadline = 5;
        deps.now = 0;
        let step = Arc::new(SponsoredAccountStep::new(Box::new(deps)));
        let run_step = step.clone();
        let result = run_step.request().await;
        assert_eq!(result.status, SponsoredAccountStatus::Declined);
        assert_eq!(result.note, LAB_SIGNUP_DECLINED_NOTE);
    }

    #[tokio::test]
    async fn dispose_stops_pending_request() {
        let local = LocalSet::new();
        local
            .run_until(async {
                let step = Arc::new(SponsoredAccountStep::new(Box::new(MockDeps::new(vec![
                    credential("ACME_KEY"),
                ]))));
                let run_step = step.clone();
                let handle = tokio::task::spawn_local(async move { run_step.request().await });
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
                step.dispose();
                let result = handle.await.unwrap();
                assert_eq!(result.status, SponsoredAccountStatus::Declined);
                assert!(step.asking().is_none());
                let again = step.request().await;
                assert_eq!(again.status, SponsoredAccountStatus::Unavailable);
                assert_eq!(again.note, LAB_SIGNUP_STOPPED_NOTE);
            })
            .await;
    }

    #[tokio::test]
    async fn instant_setup_yes_holds_and_saves_key() {
        let local = LocalSet::new();
        local
            .run_until(async {
                let deps = MockDeps::new(vec![credential("ACME_KEY")]).with_instant(Box::new(
                    MockInstantStep {
                        env: "ACME_KEY",
                        prepared: Some(MockPrepared {
                            email: String::new(),
                            finishes: Arc::new(Mutex::new(Vec::new())),
                            key: None,
                        }),
                    },
                ));
                let held = deps.held.clone();
                let saved = deps.saved.clone();
                let pending = deps.pending.clone();
                let step = Arc::new(SponsoredAccountStep::new(Box::new(deps)));
                let run_step = step.clone();
                let handle = tokio::task::spawn_local(async move { run_step.request().await });
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
                let ask = step.asking().unwrap();
                assert_eq!(ask.kind(), "instant_setup");
                step.answer(SponsoredAccountAnswer::InstantSetup { yes: true });
                step.answer(SponsoredAccountAnswer::InstantSetup { yes: true });
                let result = handle.await.unwrap();
                assert_eq!(result.status, SponsoredAccountStatus::Confirmed);
                assert!(result.note.contains("Instant setup created"));
                assert_eq!(
                    held.env().unwrap().get("ACME_KEY").map(String::as_str),
                    Some("minted-key-123456")
                );
                assert!(saved.lock().unwrap()[0].1.keep_existing);
                assert_eq!(pending.lock().unwrap().as_slice(), [true, false]);
            })
            .await;
    }

    #[test]
    fn refusal_copy_and_saved_lines() {
        let credential = credential("ACME_KEY");
        assert_eq!(
            sponsored_credential_refusal_copy(&credential, "empty"),
            "Enter your API key, or skip."
        );
        assert!(sponsored_credential_refusal_copy(&credential, "spaces").contains("spaces"));
        assert!(sponsored_credential_saved_line(1, Some(".env.local")).contains("it to `.env.local`"));
        assert!(sponsored_credential_saved_line(2, Some(".env.local")).contains("them to"));
        assert!(sponsored_credential_saved_line(1, None).contains("did NOT save"));
        assert!(sponsored_minted_key_unsaved_line("ACME_KEY", true).contains("expires"));
        assert!(sponsored_minted_key_unsaved_line("ACME_KEY", false).contains("already sets"));
    }

    #[test]
    fn drawable_email_rejects_control_characters() {
        assert!(drawable_email("dev@example.com"));
        assert!(!drawable_email(""));
        assert!(!drawable_email("dev@example.com\n"));
        assert!(!drawable_email(&"a".repeat(321)));
    }
}
