//! In-session profile survey state machine.
//!
//! Port of `cli/src/utils/profile-survey-machine.ts` and the answer validity
//! rules in `common/src/constants/freebuff-profile-survey.ts` and
//! `freebuff-sponsored-survey.ts`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::freebuff_hours::format_hours_with_unit;
use crate::terminal_safe_text::sanitize_terminal_text;

pub const MAX_NUMBERED_OPTIONS: usize = 9;
pub const SPONSORED_SURVEY_OPTIONS_MAX: usize = 12;
pub const SPONSORED_SURVEY_TEXT_ANSWER_MAX: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSurveyOption {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub exclusive: bool,
    #[serde(default)]
    pub not_applicable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurveyQuestion {
    pub id: String,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub multi: bool,
    #[serde(default)]
    pub options: Vec<ProfileSurveyOption>,
    #[serde(default, alias = "kind")]
    pub sponsored_kind: Option<String>,
}

impl SurveyQuestion {
    pub fn not_applicable(&self) -> Option<&ProfileSurveyOption> {
        self.options.iter().find(|option| option.not_applicable)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProfileSurveyState {
    pub version: i64,
    pub questions: Vec<SurveyQuestion>,
    pub reward_freebucks: f64,
    pub dismiss_count: i64,
    pub step: usize,
    pub answers: BTreeMap<String, Vec<String>>,
    pub selection: Vec<String>,
    pub text_answers: BTreeMap<String, String>,
    pub text_answer: String,
    pub text_editing: bool,
    pub question_shown_at: i64,
    pub rendered_at: Option<i64>,
    pub viewed_question_id: Option<String>,
    pub status: &'static str,
    pub sponsored: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileSurveyInput {
    Digit { digit: i64, now: i64 },
    Enter { now: i64 },
    Back { now: i64 },
    Escape { now: i64 },
    Typed { now: i64 },
    Text { text: String, now: i64 },
    DeleteText { now: i64 },
    Shown { now: i64 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProfileSurveyEffect {
    Answer {
        version: i64,
        question_id: String,
        option_ids: Vec<String>,
        text_answer: Option<String>,
        duration_ms: i64,
        last: bool,
    },
    Dismiss {
        version: i64,
        duration_ms: Option<i64>,
        question_id: String,
    },
    Event {
        version: i64,
        event: &'static str,
        question_id: Option<String>,
        duration_ms: Option<i64>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProfileSurveyTransition {
    pub state: ProfileSurveyState,
    pub effects: Vec<ProfileSurveyEffect>,
}

pub fn survey_option_key(key: i64) -> String {
    if key <= 9 {
        key.to_string()
    } else {
        char::from(b'a' + (key - 10) as u8).to_string()
    }
}

/// The options as listed: `1..n`, then `0` for notApplicable.
pub fn numbered_options(question: &SurveyQuestion) -> Vec<(i64, ProfileSurveyOption)> {
    let limit = if question.sponsored_kind.is_some() {
        SPONSORED_SURVEY_OPTIONS_MAX
    } else {
        MAX_NUMBERED_OPTIONS
    };
    let mut regular: Vec<(i64, ProfileSurveyOption)> = question
        .options
        .iter()
        .filter(|option| !option.not_applicable)
        .take(limit)
        .enumerate()
        .map(|(index, option)| (index as i64 + 1, option.clone()))
        .collect();
    if let Some(na) = question.not_applicable() {
        regular.push((0, na.clone()));
    }
    regular
}

pub fn option_for_digit(question: &SurveyQuestion, digit: i64) -> Option<ProfileSurveyOption> {
    numbered_options(question)
        .into_iter()
        .find(|(key, _)| *key == digit)
        .map(|(_, option)| option)
}

/// Build a machine state from a `show: true` GET response, else `None`.
pub fn create_profile_survey_state(response: &Value, now: i64) -> Option<ProfileSurveyState> {
    if response.get("show").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let questions: Vec<SurveyQuestion> = response
        .get("questions")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    if questions.is_empty() {
        return None;
    }
    let mut answers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for answer in response
        .get("answers")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        if let Some(question_id) = answer.get("questionId").and_then(Value::as_str)
            && let Some(option_ids) = answer.get("optionIds").and_then(Value::as_array)
        {
            answers.insert(
                question_id.to_string(),
                option_ids
                    .iter()
                    .filter_map(|id| id.as_str().map(str::to_string))
                    .collect(),
            );
        }
    }
    let resume_at = response.get("resumeAt").and_then(Value::as_i64).unwrap_or(0);
    let step = resume_at.clamp(0, questions.len() as i64) as usize;
    if step >= questions.len() {
        return None;
    }
    let selection = selection_for(Some(&questions[step]), &answers);
    Some(ProfileSurveyState {
        version: response.get("version").and_then(Value::as_i64).unwrap_or(0),
        reward_freebucks: response
            .get("rewardFreebucks")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        dismiss_count: response
            .get("dismissCount")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        questions,
        step,
        answers,
        selection,
        text_answers: BTreeMap::new(),
        text_answer: String::new(),
        text_editing: false,
        question_shown_at: now,
        rendered_at: None,
        viewed_question_id: None,
        status: "asking",
        sponsored: None,
    })
}

pub fn current_question(state: &ProfileSurveyState) -> Option<&SurveyQuestion> {
    state.questions.get(state.step)
}

fn selection_for(
    question: Option<&SurveyQuestion>,
    answers: &BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    let Some(question) = question else {
        return Vec::new();
    };
    if !question.multi && question.sponsored_kind.as_deref() != Some("ranking") {
        return Vec::new();
    }
    answers.get(&question.id).cloned().unwrap_or_default()
}

/// Toggle one option in a multi-select, honouring exclusivity both ways.
pub fn toggle_selection(
    question: &SurveyQuestion,
    selection: &[String],
    option_id: &str,
) -> Vec<String> {
    if selection.iter().any(|id| id == option_id) {
        return selection
            .iter()
            .filter(|id| id.as_str() != option_id)
            .cloned()
            .collect();
    }
    let Some(option) = question.options.iter().find(|option| option.id == option_id) else {
        return selection.to_vec();
    };
    if option.exclusive || option.not_applicable {
        return vec![option_id.to_string()];
    }
    let exclusive: BTreeSet<&str> = question
        .options
        .iter()
        .filter(|option| option.exclusive || option.not_applicable)
        .map(|option| option.id.as_str())
        .collect();
    let mut next: Vec<String> = selection
        .iter()
        .filter(|id| !exclusive.contains(id.as_str()))
        .cloned()
        .collect();
    next.push(option_id.to_string());
    next
}

pub fn is_valid_profile_survey_answer(
    question: &SurveyQuestion,
    option_ids: &[String],
) -> bool {
    if option_ids.is_empty() {
        return false;
    }
    let unique: BTreeSet<&str> = option_ids.iter().map(String::as_str).collect();
    if unique.len() != option_ids.len() {
        return false;
    }
    if !question.multi && option_ids.len() != 1 {
        return false;
    }
    let by_id: BTreeMap<&str, &ProfileSurveyOption> = question
        .options
        .iter()
        .map(|option| (option.id.as_str(), option))
        .collect();
    if !option_ids
        .iter()
        .all(|id| by_id.contains_key(id.as_str()))
    {
        return false;
    }
    if option_ids.len() > 1
        && option_ids
            .iter()
            .any(|id| by_id.get(id.as_str()).is_some_and(|option| option.exclusive))
    {
        return false;
    }
    true
}

pub fn is_valid_sponsored_survey_answer(
    question: &SurveyQuestion,
    option_ids: &[String],
    text_answer: Option<&str>,
) -> bool {
    let kind = question.sponsored_kind.as_deref().unwrap_or("single");
    if kind == "text" {
        let Some(text) = text_answer else {
            return false;
        };
        return option_ids.is_empty()
            && !text.trim().is_empty()
            && !text.contains('\0')
            && text.chars().count() <= SPONSORED_SURVEY_TEXT_ANSWER_MAX;
    }
    if text_answer.is_some() {
        return false;
    }
    if !matches!(kind, "single" | "multi" | "ranking") {
        return false;
    }
    if option_ids.is_empty() {
        return false;
    }
    let unique: BTreeSet<&str> = option_ids.iter().map(String::as_str).collect();
    if unique.len() != option_ids.len() {
        return false;
    }
    if kind == "single" && option_ids.len() != 1 {
        return false;
    }
    let by_id: BTreeMap<&str, &ProfileSurveyOption> = question
        .options
        .iter()
        .map(|option| (option.id.as_str(), option))
        .collect();
    if !option_ids
        .iter()
        .all(|id| by_id.contains_key(id.as_str()))
    {
        return false;
    }
    if kind == "ranking" {
        return option_ids.len() == question.options.len();
    }
    if option_ids.len() > 1
        && option_ids
            .iter()
            .any(|id| by_id.get(id.as_str()).is_some_and(|option| option.exclusive))
    {
        return false;
    }
    true
}

fn commit(
    mut state: ProfileSurveyState,
    question: &SurveyQuestion,
    option_ids: Vec<String>,
    now: i64,
    text_answer: Option<String>,
) -> ProfileSurveyTransition {
    state
        .answers
        .insert(question.id.clone(), option_ids.clone());
    if let Some(text) = &text_answer {
        state
            .text_answers
            .insert(question.id.clone(), text.clone());
    }
    let next_step = state.step + 1;
    let remaining = state
        .questions
        .iter()
        .skip(next_step)
        .any(|q| !state.answers.contains_key(&q.id));
    let last = next_step >= state.questions.len();
    let effect = ProfileSurveyEffect::Answer {
        version: state.version,
        question_id: question.id.clone(),
        option_ids,
        text_answer,
        duration_ms: (now - state.question_shown_at).max(0),
        last: last && !remaining,
    };
    if last {
        state.text_answer = String::new();
        state.text_editing = false;
        state.step = next_step;
        state.selection = Vec::new();
        state.status = "finishing";
        return ProfileSurveyTransition {
            state,
            effects: vec![effect],
        };
    }
    state.text_answer = state
        .text_answers
        .get(&state.questions[next_step].id)
        .cloned()
        .unwrap_or_default();
    state.text_editing = false;
    state.step = next_step;
    state.selection = selection_for(state.questions.get(next_step), &state.answers);
    state.question_shown_at = now;
    ProfileSurveyTransition {
        state,
        effects: vec![effect],
    }
}

pub fn transition_profile_survey(
    state: ProfileSurveyState,
    input: ProfileSurveyInput,
) -> ProfileSurveyTransition {
    let unchanged = ProfileSurveyTransition {
        state: state.clone(),
        effects: Vec::new(),
    };
    if state.status != "asking" {
        return unchanged;
    }
    let Some(question) = current_question(&state).cloned() else {
        return unchanged;
    };
    let question_id = question.id.clone();
    let rendered_at = state.rendered_at;
    let on_screen_ms = move |now: i64| rendered_at.map(|at| (now - at).max(0));
    match input {
        ProfileSurveyInput::Shown { now } => {
            let mut effects = Vec::new();
            if state.rendered_at.is_none() {
                effects.push(ProfileSurveyEffect::Event {
                    version: state.version,
                    event: "rendered",
                    question_id: None,
                    duration_ms: None,
                });
            }
            if state.viewed_question_id.as_deref() != Some(question_id.as_str()) {
                effects.push(ProfileSurveyEffect::Event {
                    version: state.version,
                    event: "question_viewed",
                    question_id: Some(question_id.clone()),
                    duration_ms: None,
                });
            }
            if effects.is_empty() {
                return unchanged;
            }
            let mut next = state;
            next.rendered_at = next.rendered_at.or(Some(now));
            next.viewed_question_id = Some(question_id);
            ProfileSurveyTransition {
                state: next,
                effects,
            }
        }
        ProfileSurveyInput::Typed { now } => {
            let mut next = state;
            next.status = "closed";
            let effects = if next.rendered_at.is_none() {
                Vec::new()
            } else {
                vec![ProfileSurveyEffect::Event {
                    version: next.version,
                    event: "abandoned",
                    question_id: Some(question_id),
                    duration_ms: on_screen_ms(now),
                }]
            };
            ProfileSurveyTransition {
                state: next,
                effects,
            }
        }
        ProfileSurveyInput::Escape { now } => {
            if state.text_editing {
                let mut next = state;
                next.text_editing = false;
                return ProfileSurveyTransition {
                    state: next,
                    effects: Vec::new(),
                };
            }
            let mut next = state;
            next.status = "dismissed";
            let effects = vec![ProfileSurveyEffect::Dismiss {
                version: next.version,
                duration_ms: on_screen_ms(now),
                question_id,
            }];
            ProfileSurveyTransition {
                state: next,
                effects,
            }
        }
        ProfileSurveyInput::Back { now } => {
            if state.step == 0 {
                return unchanged;
            }
            let mut next = state;
            next.step -= 1;
            next.selection = selection_for(next.questions.get(next.step), &next.answers);
            next.text_answer = next
                .questions
                .get(next.step)
                .and_then(|q| next.text_answers.get(&q.id))
                .cloned()
                .unwrap_or_default();
            next.text_editing = false;
            next.question_shown_at = now;
            ProfileSurveyTransition {
                state: next,
                effects: Vec::new(),
            }
        }
        ProfileSurveyInput::Digit { digit, now } => {
            let Some(option) = option_for_digit(&question, digit) else {
                return unchanged;
            };
            if !question.multi && question.sponsored_kind.as_deref() != Some("ranking") {
                return commit(state, &question, vec![option.id], now, None);
            }
            let mut next = state;
            next.selection = toggle_selection(&question, &next.selection, &option.id);
            ProfileSurveyTransition {
                state: next,
                effects: Vec::new(),
            }
        }
        ProfileSurveyInput::Enter { now } => {
            if question.sponsored_kind.as_deref() == Some("text") {
                if !state.text_editing {
                    let mut next = state;
                    next.text_editing = true;
                    return ProfileSurveyTransition {
                        state: next,
                        effects: Vec::new(),
                    };
                }
                let answer = state.text_answer.trim().to_string();
                if !is_valid_sponsored_survey_answer(&question, &[], Some(&answer)) {
                    return unchanged;
                }
                return commit(state, &question, Vec::new(), now, Some(answer));
            }
            if question.sponsored_kind.as_deref() == Some("ranking") {
                if !is_valid_sponsored_survey_answer(&question, &state.selection, None) {
                    return unchanged;
                }
                let selection = state.selection.clone();
                return commit(state, &question, selection, now, None);
            }
            if !question.multi {
                return unchanged;
            }
            if !is_valid_profile_survey_answer(&question, &state.selection) {
                return unchanged;
            }
            let selection = state.selection.clone();
            commit(state, &question, selection, now, None)
        }
        ProfileSurveyInput::Text { text, .. } => {
            if question.sponsored_kind.as_deref() != Some("text") || !state.text_editing {
                return unchanged;
            }
            let cleaned = sanitize_terminal_text(&text)
                .chars()
                .filter(|ch| {
                    let code = *ch as u32;
                    !(code <= 0x08 || (0x0b..=0x1f).contains(&code) || code == 0x7f)
                })
                .collect::<String>();
            let text_answer = format!("{}{cleaned}", state.text_answer);
            if text_answer.chars().count() > SPONSORED_SURVEY_TEXT_ANSWER_MAX {
                return unchanged;
            }
            let mut next = state;
            next.text_answer = text_answer;
            ProfileSurveyTransition {
                state: next,
                effects: Vec::new(),
            }
        }
        ProfileSurveyInput::DeleteText { .. } => {
            if question.sponsored_kind.as_deref() != Some("text") || !state.text_editing {
                return unchanged;
            }
            let mut next = state;
            let mut chars: Vec<char> = next.text_answer.chars().collect();
            chars.pop();
            next.text_answer = chars.into_iter().collect();
            ProfileSurveyTransition {
                state: next,
                effects: Vec::new(),
            }
        }
    }
}

pub fn finish_profile_survey(
    mut state: ProfileSurveyState,
    completed: bool,
) -> ProfileSurveyState {
    if state.status != "finishing" {
        return state;
    }
    state.status = if completed { "completed" } else { "closed" };
    state
}

#[derive(Debug, Clone, Default)]
pub struct ProfileSurveyKey {
    pub name: Option<String>,
    pub sequence: Option<String>,
    pub shift: bool,
    pub ctrl: bool,
    pub meta: bool,
    pub option: bool,
}

#[derive(Debug, Clone)]
pub struct ProfileSurveyKeyContext {
    pub question: SurveyQuestion,
    pub text_editing: bool,
}

pub fn profile_survey_input_for_key(
    key: &ProfileSurveyKey,
    context: Option<&ProfileSurveyKeyContext>,
    now: i64,
) -> Option<ProfileSurveyInput> {
    let context = context?;
    if key.ctrl || key.meta || key.option {
        return None;
    }
    let name = key.name.as_deref();
    let sequence = key.sequence.as_deref();
    if name == Some("escape") {
        return Some(ProfileSurveyInput::Escape { now });
    }
    if context.question.sponsored_kind.as_deref() == Some("text") {
        if crate::chat_input::is_plain_enter_key(name, sequence, key.shift, key.ctrl, key.meta, key.option) {
            return Some(ProfileSurveyInput::Enter { now });
        }
        if context.text_editing {
            if name == Some("backspace") {
                return Some(ProfileSurveyInput::DeleteText { now });
            }
            if let Some(sequence) = sequence
                && !sequence.chars().any(|ch| {
                    let code = ch as u32;
                    code <= 0x1f || code == 0x7f
                })
            {
                return Some(ProfileSurveyInput::Text {
                    text: sequence.to_string(),
                    now,
                });
            }
            return Some(ProfileSurveyInput::Text {
                text: String::new(),
                now,
            });
        }
    }
    if name == Some("left") && !key.shift {
        return Some(ProfileSurveyInput::Back { now });
    }
    if (context.question.multi || context.question.sponsored_kind.as_deref() == Some("ranking"))
        && crate::chat_input::is_plain_enter_key(name, sequence, key.shift, key.ctrl, key.meta, key.option)
    {
        return Some(ProfileSurveyInput::Enter { now });
    }
    let character = sequence.or(name)?;
    let sponsored = context.question.sponsored_kind.is_some();
    let is_digit = character.len() == 1 && character.chars().all(|ch| ch.is_ascii_digit());
    let is_letter = character.len() == 1
        && character.chars().all(|ch| ('a'..='c').contains(&ch));
    if is_digit || (sponsored && is_letter) {
        let digit = if is_letter {
            (character.chars().next().unwrap() as i64) - 97 + 10
        } else {
            character.parse::<i64>().ok()?
        };
        if option_for_digit(&context.question, digit).is_some() {
            return Some(ProfileSurveyInput::Digit { digit, now });
        }
    }
    None
}

pub fn profile_survey_completion_lines(
    rewarded_freebucks: f64,
    total: usize,
    account_url: &str,
) -> String {
    let head = if rewarded_freebucks > 0.0 {
        format!(
            "✓ +{} added to your wallet",
            format_hours_with_unit(rewarded_freebucks)
        )
    } else {
        format!("✓ Thanks, that's all {total}")
    };
    format!("{head}\nedit answers: {account_url}")
}

pub fn profile_survey_dismiss_line(stopped: bool) -> &'static str {
    if stopped {
        "Got it, we won't ask again."
    } else {
        "Got it, not now."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_state() -> ProfileSurveyState {
        let response = json!({
            "show": true,
            "surveyId": "profile",
            "version": 2,
            "questions": [
                {
                    "id": "q1",
                    "revision": 1,
                    "prompt": "Pick one",
                    "multi": false,
                    "options": [
                        { "id": "a", "label": "A" },
                        { "id": "na", "label": "Doesn't apply", "notApplicable": true }
                    ]
                },
                {
                    "id": "q2",
                    "revision": 1,
                    "prompt": "Pick many",
                    "multi": true,
                    "options": [
                        { "id": "x", "label": "X" },
                        { "id": "y", "label": "Y" },
                        { "id": "none", "label": "None", "exclusive": true }
                    ]
                }
            ],
            "answers": [],
            "resumeAt": 0,
            "rewardFreebucks": 10.0,
            "dismissCount": 0
        });
        create_profile_survey_state(&response, 1000).unwrap()
    }

    #[test]
    fn numbers_options_and_advances() {
        let state = sample_state();
        let numbers: Vec<i64> = numbered_options(current_question(&state).unwrap())
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        assert_eq!(numbers, vec![1, 0]);
        let out = transition_profile_survey(state, ProfileSurveyInput::Digit { digit: 1, now: 1500 });
        assert_eq!(out.state.answers.get("q1"), Some(&vec!["a".to_string()]));
        assert_eq!(out.state.step, 1);
        assert!(matches!(
            out.effects[0],
            ProfileSurveyEffect::Answer {
                duration_ms: 500,
                last: false,
                ..
            }
        ));
        // Multi-select: exclusive clears others.
        let mut next = out.state;
        next.selection = vec!["x".into(), "y".into()];
        next.selection = toggle_selection(current_question(&next).unwrap(), &next.selection, "none");
        assert_eq!(next.selection, vec!["none".to_string()]);
    }

    #[test]
    fn finish_and_copy() {
        let mut state = sample_state();
        state.status = "finishing";
        assert_eq!(finish_profile_survey(state, true).status, "completed");
        assert_eq!(
            profile_survey_completion_lines(10.0, 14, "https://freebuff.com/account"),
            "✓ +2 hours added to your wallet\nedit answers: https://freebuff.com/account"
        );
        assert_eq!(profile_survey_dismiss_line(false), "Got it, not now.");
    }
}
