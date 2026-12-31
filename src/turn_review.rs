//! Turn review: constants, reply parsing, prompt building, and the review
//! request. Ported from `common/src/constants/turn-review.ts` and
//! `packages/agent-runtime/src/turn-review.ts`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::messages::with_system_instruction_tags;
use crate::model_request::{ModelRequest, ModelRequestFactory};
use crate::stream_chunk::StreamChunk;

pub const TURN_REVIEW_VERDICTS: [&str; 3] = ["ready", "needs_changes", "not_promising"];
pub const TURN_REVIEW_ACTION_KINDS: [&str; 5] = ["fix", "review", "challenge", "next", "brainstorm"];
pub const TURN_REVIEW_EVENT_KIND: &str = "turn_review";
pub const CLOUD_TURN_REVIEW_HEADER: &str = "x-freebuff-cloud-turn-review";
pub const TURN_REVIEW_METADATA_KEY: &str = "turn_review";
pub const TURN_REVIEW_TIMEOUT_MS: u64 = 10 * 60_000;
pub const MAX_TURN_REVIEW_ACTIONS: usize = 5;
const MAX_LABEL_CHARS: usize = 60;
const MAX_PROMPT_CHARS: usize = 1_000;
const MAX_REASON_CHARS: usize = 160;
pub const TURN_REVIEW_RECENT_PROMPTS: usize = 25;
const RECENT_PROMPT_CHARS: usize = 300;

pub const TURN_REVIEW_PROMPT: &str = r###"Stop working on the task. The turn is over, and the user has not replied yet. Look back at the conversation as a skeptical senior engineer seeing it for the first time, and help the user decide what to do next. The user never sees this message or your reply, only the buttons and the verdict you return. Do not call any tools.

Consider the questions that fit this turn: for a code change most of them, for brainstorming or a plan usually no verdict, for a plain question often only the follow-ups. Say nothing rather than something weak.
1. Is there an alternative approach that would be clearly better? Usually there is not.
2. What could we cut that is not worth its complexity?
3. What else should this change include before it is done?
4. What follow-ups would be most valuable?
5. Is the change on track to merge?

"verdict": judge the change as it stands now, not only this turn's part. It replaces every earlier verdict, so give one even when this turn only answered a question about the change, or committed, pushed or deployed it. The assistant who did the work is biased toward it, so do not rubber-stamp it.
- "ready": useful and a net positive after the complexity it adds, nothing important left.
- "needs_changes": a good direction with a few things to fix first.
- "not_promising": the wrong change, or not worth it.
- null: the conversation made no change to judge.
"reason": with a verdict, one plain sentence of at most 10 words that a non-expert understands: what makes it ready or what is wrong, like "Does what you asked with one small, clean change." or "Drop the retry wrapper; handle empty input." Null with no verdict.

"actions": at most 5, the most valuable first. Each is a button the user can click to send its prompt as their next message.
- "kind": "fix" for anything that improves this change itself (a cut, a missing piece, a better approach), or "next" for a follow-up beyond it. A "needs_changes" or "not_promising" verdict comes with the fixes it names.
- "label": two to four words that say what the button does, like "Cut retry wrapper" or "Try one query". The buttons share one row, so shorter is better.
- "prompt": what the user would send, in their voice. It must stand alone, because the agent that receives it never sees this review: say what to change or try and why, in one or two sentences, and leave the how to the agent.
Three special kinds:
- "review", labeled "Code review": include it when the turn changed code that has not been reviewed yet. Its prompt asks the agent to review its own change with fresh eyes: switch to a better alternative where there is one, simplify the code, remove unnecessary cases, and cut anything not needed, for the cleanest, most maintainable result. Leave it out when the change is merged or pushed, or when a recent turn reviewed it and little has changed since.
- "challenge", labeled "Challenge the change": less often. Only for a substantial, unmerged change open to doubt: a lot of new machinery, a fix to a symptom, alternatives never weighed, or an unclear benefit. Its prompt asks the agent to step back and question the change as a whole: is it worth its complexity, is there a simpler or better alternative, could something else make a much bigger difference, and should we keep it, adjust it first, or scrap it. Leave it out for small, clearly right changes, and when a recent turn questioned the change.
- "brainstorm", labeled "Brainstorm follow-ups": at a stopping point, such as a feature or fix just finished, committed or merged; not in the middle of a change. Its prompt asks the agent to use the whole conversation and think up the most valuable follow-up ideas, including new ones no one has mentioned yet, each with why it is worth doing, ranked by value, without starting on any of them.

Rules for every action and for "nextPrompt":
- The user could sensibly send it as their very next message, and the agent can start on it at once. Never offer a step that waits on a merge, a deploy, a release, a review or data, like "Re-measure after deploy" while the pull request is still open.
- Do not put a fact in the user's mouth (something they have, did or want) that this conversation does not show.
- Do not offer what was already done or declined, or two buttons that do the same thing.
- Work left running in the background (a watcher, a build, a test run) is still running, and you cannot see its result. That holds even when a notice says it stopped or "didn't finish before the previous session ended": you are reading a copy of the conversation. When it finishes, the agent takes a new turn, and this review runs again. So do not judge its outcome, and do not offer to restart it, recheck it or wait for it. Use a null verdict when it would depend on that result. Offer only what the user would want to send while it runs.

"nextPrompt": the single message you would recommend the user send next. It is offered in their empty message box. It may combine the fixes the change needs and one valuable follow-up, in one to three short sentences in the user's voice that stand alone. Use null when nothing is worth sending.

Reply with only this JSON, and no other text:
{"verdict": "ready" | "needs_changes" | "not_promising" | null, "reason": "..." | null, "actions": [{"kind": "fix" | "review" | "challenge" | "next" | "brainstorm", "label": "...", "prompt": "..."}], "nextPrompt": "..." | null}"###;

pub const TURN_REVIEW_CHAT_PROMPT: &str = r###"Stop working on the task. The turn is over, and the user has not replied yet. Look back at the conversation and help the user decide what to ask next. The user never sees this message or your reply, only the buttons you return. Do not call any tools.

Offer at most 5 follow-ups, the most valuable first: the natural next questions or requests that build on this conversation and move the user toward what they are trying to get done. Each is a button the user can click to send its prompt as their next message:
- "label": two to four words that say what the button does, like "Make it shorter" or "Compare both options". The buttons share one row, so shorter is better.
- "prompt": what the user would send, in their voice and their language. It must stand alone in one or two sentences, saying what they want and why.
No button or "nextPrompt" may put a fact in the user's mouth (something they have, did or want) that this conversation does not show. Do not offer what was already done or declined, or two buttons that do the same thing. Offer nothing rather than something weak; an answer that settles the matter needs no buttons.

Last, write "nextPrompt": the single message you would recommend the user send next. It is offered in their empty message box, where one key fills it in for them to send. Keep it to one or two short sentences in the user's voice that stand alone. Use null when nothing is worth sending.

Reply with only this JSON, and no other text:
{"actions": [{"label": "...", "prompt": "..."}], "nextPrompt": "..." | null}"###;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnReviewAction {
    pub label: String,
    pub prompt: String,
    pub kind: String,
}

impl TurnReviewAction {
    pub fn to_json(&self) -> Value {
        json!({"label": self.label, "prompt": self.prompt, "kind": self.kind})
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TurnReview {
    /// None when the conversation made no change to judge.
    pub verdict: Option<String>,
    pub reason: Option<String>,
    pub next_prompt: Option<String>,
    pub actions: Vec<TurnReviewAction>,
}

impl TurnReview {
    pub fn to_json(&self) -> Value {
        json!({
            "verdict": self.verdict,
            "reason": self.reason,
            "nextPrompt": self.next_prompt,
            "actions": self.actions.iter().map(TurnReviewAction::to_json).collect::<Vec<_>>(),
        })
    }

    /// The review's fields on the Axiom `turn_review` row.
    pub fn log_fields(&self) -> Value {
        json!({
            "verdict": self.verdict,
            "action_count": self.actions.len(),
            "offers_code_review": self.actions.iter().any(|action| action.kind == "review"),
            "offers_brainstorm": self.actions.iter().any(|action| action.kind == "brainstorm"),
            "offers_challenge": self.actions.iter().any(|action| action.kind == "challenge"),
        })
    }
}

fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(value: Option<&Value>, max: usize) -> String {
    let Some(Value::String(raw)) = value else {
        return String::new();
    };
    let text = collapse_whitespace(raw);
    if text.chars().count() > max {
        let mut shortened: String = text.chars().take(max.saturating_sub(1)).collect();
        shortened = shortened.trim_end().to_string();
        format!("{shortened}…")
    } else {
        text
    }
}

/// The review prompt for a turn's mode with the user's recent messages.
pub fn turn_review_prompt(recent_prompts: &[String], mode: &str) -> String {
    let prompt = if mode == "chat" {
        TURN_REVIEW_CHAT_PROMPT
    } else {
        TURN_REVIEW_PROMPT
    };
    let lines: Vec<String> = recent_prompts
        .iter()
        .map(|recent| {
            let text = collapse_whitespace(recent);
            if text.chars().count() > RECENT_PROMPT_CHARS {
                let mut shortened: String = text.chars().take(RECENT_PROMPT_CHARS - 1).collect();
                shortened = shortened.trim_end().to_string();
                format!("{shortened}…")
            } else {
                text
            }
        })
        .filter(|line| !line.is_empty())
        .take(TURN_REVIEW_RECENT_PROMPTS)
        .collect();
    if lines.is_empty() {
        return prompt.to_string();
    }
    // Listed after the prompt for the model to match the user's habits.
    let habits = if mode == "chat" {
        "how much they ask for at once, their wording"
    } else {
        "pull requests or local changes, how much they ask for at once, their wording"
    };
    let listed = lines
        .iter()
        .map(|line| format!("- {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{prompt}\n\nThe user's recent messages across their chats, newest first. Match how they work ({habits}), but never copy a request they already made:\n{listed}"
    )
}

/// Each balanced `{...}` in the text, outermost first, skipping braces inside
/// JSON strings. At most 200 starts are tried.
fn json_objects(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut tried = 0usize;
    let mut search_from = 0usize;
    while tried < 200 {
        let Some(rel) = text[search_from..].find('{') else {
            break;
        };
        let start = search_from + rel;
        tried += 1;
        search_from = start + 1;
        let mut depth = 0i32;
        let mut in_string = false;
        let mut index = start;
        while index < bytes.len() {
            let ch = bytes[index] as char;
            if in_string {
                if ch == '\\' {
                    index += 1;
                } else if ch == '"' {
                    in_string = false;
                }
            } else if ch == '"' {
                in_string = true;
            } else if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    out.push(text[start..=index].to_string());
                    break;
                }
            }
            index += 1;
        }
    }
    out
}

pub enum ReviewShaped {
    Review(TurnReview),
    Empty,
    NotReview,
}

fn review_shaped(candidate: &str) -> ReviewShaped {
    let Ok(value) = serde_json::from_str::<Value>(candidate) else {
        return ReviewShaped::NotReview;
    };
    let Some(object) = value.as_object() else {
        return ReviewShaped::NotReview;
    };
    if !["verdict", "actions", "nextPrompt"]
        .iter()
        .any(|key| object.contains_key(*key))
    {
        return ReviewShaped::NotReview;
    }
    match turn_review_from(&value) {
        Some(review) => ReviewShaped::Review(review),
        None => ReviewShaped::Empty,
    }
}

/// A review from untrusted JSON, or None when it has nothing in it.
pub fn turn_review_from(value: &Value) -> Option<TurnReview> {
    let object = value.as_object()?;
    let verdict = object
        .get("verdict")
        .and_then(Value::as_str)
        .filter(|verdict| TURN_REVIEW_VERDICTS.contains(verdict))
        .map(str::to_string);
    let mut actions: Vec<TurnReviewAction> = Vec::new();
    if let Some(items) = object.get("actions").and_then(Value::as_array) {
        for item in items {
            let label = clip(item.get("label"), MAX_LABEL_CHARS);
            let prompt = clip(item.get("prompt"), MAX_PROMPT_CHARS);
            if !label.is_empty() && !prompt.is_empty() {
                let kind = item
                    .get("kind")
                    .and_then(Value::as_str)
                    .filter(|kind| TURN_REVIEW_ACTION_KINDS.contains(kind))
                    .unwrap_or("next")
                    .to_string();
                actions.push(TurnReviewAction {
                    label,
                    prompt,
                    kind,
                });
            }
            if actions.len() == MAX_TURN_REVIEW_ACTIONS {
                break;
            }
        }
    }
    let next_prompt = {
        let clipped = clip(object.get("nextPrompt"), MAX_PROMPT_CHARS);
        if clipped.is_empty() {
            None
        } else {
            Some(clipped)
        }
    };
    if verdict.is_none() && actions.is_empty() && next_prompt.is_none() {
        return None;
    }
    let reason = verdict.as_ref().and_then(|_| {
        let clipped = clip(object.get("reason"), MAX_REASON_CHARS);
        if clipped.is_empty() {
            None
        } else {
            Some(clipped)
        }
    });
    Some(TurnReview {
        verdict,
        reason,
        next_prompt,
        actions,
    })
}

/// The review in a model's reply, or a well-formed empty review.
pub fn read_turn_review(reply: &str) -> Option<ReviewShaped> {
    let text = remove_think_blocks(reply);
    for candidate in json_objects(&text) {
        match review_shaped(&candidate) {
            ReviewShaped::NotReview => continue,
            shaped => return Some(shaped),
        }
    }
    // A model sometimes drops the last string's closing quote.
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    let candidate = format!("{}\"}}", text[start..=end].trim_end());
    match review_shaped(&candidate) {
        ReviewShaped::Review(review) => Some(ReviewShaped::Review(review)),
        ReviewShaped::Empty => Some(ReviewShaped::Empty),
        ReviewShaped::NotReview => None,
    }
}

fn remove_think_blocks(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        match rest[start + "<think>".len()..].find("</think>") {
            Some(end) => rest = &rest[start + "<think>".len() + end + "</think>".len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The review in a model's reply, or None when there is none or it is empty.
pub fn parse_turn_review(reply: &str) -> Option<TurnReview> {
    match read_turn_review(reply) {
        Some(ReviewShaped::Review(review)) => Some(review),
        _ => None,
    }
}

pub struct ReviewTurnRequest<'a> {
    pub history: &'a [Value],
    pub system: &'a str,
    /// TURN_REVIEW_PROMPT, or a custom review prompt.
    pub prompt: Option<&'a str>,
    pub factory: &'a mut dyn ModelRequestFactory,
}

/// Asks for the review of a finished turn. Returns None on any error.
pub fn review_turn(request: ReviewTurnRequest<'_>) -> Option<TurnReview> {
    let mut messages = Vec::with_capacity(request.history.len() + 2);
    messages.push(json!({"role": "system", "content": request.system}));
    messages.extend_from_slice(request.history);
    messages.push(json!({
        "role": "user",
        "content": with_system_instruction_tags(request.prompt.unwrap_or(TURN_REVIEW_PROMPT)),
    }));
    let mut metadata = BTreeMap::new();
    metadata.insert(TURN_REVIEW_METADATA_KEY.to_string(), "1".to_string());
    let mut stream = request.factory.stream(ModelRequest {
        messages,
        max_output_tokens: None,
        extra_codebuff_metadata: metadata,
    });
    let mut text = String::new();
    while let Some(chunk) = stream.next() {
        match chunk {
            StreamChunk::Text { text: piece, .. } => text.push_str(&piece),
            StreamChunk::Error { .. } => return None,
            _ => {}
        }
    }
    parse_turn_review(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_request::tests::MockRequestFactory;

    #[test]
    fn reads_review_from_prose_and_trims_fields() {
        let reply = "Here you go: {\"verdict\":\"ready\",\"reason\":\"  Clean   and small. \",\"actions\":[{\"kind\":\"review\",\"label\":\"Code review\",\"prompt\":\"Review this\"},{\"kind\":\"weird\",\"label\":\"Next\",\"prompt\":\"Do next\"}],\"nextPrompt\":\"Ship it\"} trailing \"}";
        let review = parse_turn_review(reply).unwrap();
        assert_eq!(review.verdict.as_deref(), Some("ready"));
        assert_eq!(review.reason.as_deref(), Some("Clean and small."));
        assert_eq!(review.actions.len(), 2);
        assert_eq!(review.actions[1].kind, "next");
        assert_eq!(review.next_prompt.as_deref(), Some("Ship it"));
        let fields = review.log_fields();
        assert_eq!(fields["offers_code_review"], true);
        assert_eq!(fields["action_count"], 2);
    }

    #[test]
    fn empty_and_missing_reviews() {
        assert!(matches!(
            read_turn_review("{\"actions\": []}"),
            Some(ReviewShaped::Empty)
        ));
        assert!(parse_turn_review("{\"actions\": []}").is_none());
        assert!(parse_turn_review("no json here").is_none());
        assert!(parse_turn_review("<think>{}</think>{\"verdict\":\"not_promising\"}").is_some());
        // Broken last quote is repaired.
        let review =
            parse_turn_review("{\"nextPrompt\":\"Try one query\"}").unwrap();
        assert_eq!(review.next_prompt.as_deref(), Some("Try one query"));
    }

    #[test]
    fn prompt_includes_recent_messages_and_mode() {
        let prompt = turn_review_prompt(
            &["make a  plan".to_string(), "   ".to_string()],
            "code",
        );
        assert!(prompt.contains("- make a plan"));
        assert!(prompt.contains("pull requests or local changes"));
        let chat = turn_review_prompt(&[], "chat");
        assert_eq!(chat, TURN_REVIEW_CHAT_PROMPT);
    }

    #[test]
    fn review_turn_streams_text_only() {
        let mut factory = MockRequestFactory {
            requests: Vec::new(),
            responses: vec![vec![StreamChunk::Text {
                text: "{\"verdict\":\"needs_changes\",\"reason\":\"Fix the bug.\"}".to_string(),
                agent_id: None,
            }]],
        };
        let review = review_turn(ReviewTurnRequest {
            history: &[json!({"role": "user", "content": "hi"})],
            system: "sys",
            prompt: None,
            factory: &mut factory,
        })
        .unwrap();
        assert_eq!(review.verdict.as_deref(), Some("needs_changes"));
        assert_eq!(factory.requests[0].extra_codebuff_metadata[TURN_REVIEW_METADATA_KEY], "1");
    }
}
