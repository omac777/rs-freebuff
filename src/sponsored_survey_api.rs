//! Sponsored survey HTTP client and conversion into survey machine state.
//! Ported from `cli/src/utils/sponsored-survey-api.ts`.

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::Client;
use serde_json::{Value, json};

use crate::ad_client_identity::get_cli_ad_request_user_agent;
use crate::freebuff_hours::format_hours_with_unit;
use crate::login::DEFAULT_FREEBUFF_WEB_URL;
use crate::profile_survey::{ProfileSurveyOption, ProfileSurveyState, SurveyQuestion};
use crate::terminal_safe_text::sanitize_terminal_strings;

pub const SPONSORED_SURVEY_PATH: &str = "/api/sponsored-survey";
const REQUEST_TIMEOUT_SECS: u64 = 10;
pub const SPONSORED_SURVEY_QUESTION_KINDS: &[&str] = &["single", "multi", "ranking", "text"];

pub struct CliSponsoredSurveyClient {
    base_url: String,
    token: Option<String>,
    client: Client,
}

impl CliSponsoredSurveyClient {
    pub fn new(base_url: Option<&str>, token: Option<String>) -> Self {
        let base = base_url
            .unwrap_or(DEFAULT_FREEBUFF_WEB_URL)
            .trim_end_matches('/')
            .to_string();
        let client = Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            base_url: base,
            token,
            client,
        }
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        let Some(token) = self.token.as_deref().filter(|token| !token.is_empty()) else {
            return Err("signed_out".to_string());
        };
        let url = format!("{}{}", self.base_url, path);
        let mut request = self
            .client
            .request(method, url)
            .header("authorization", format!("Bearer {token}"))
            .header("user-agent", get_cli_ad_request_user_agent());
        if let Some(body) = body {
            request = request.header("content-type", "application/json").json(body);
        }
        let response = request.send().await.map_err(|error| error.to_string())?;
        let status = response.status();
        let raw = response.json::<Value>().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let error = raw
                .get("error")
                .map(|value| value.as_str().map_or_else(|| value.to_string(), str::to_string))
                .unwrap_or_else(|| format!("http_{}", status.as_u16()));
            return Err(error);
        }
        Ok(sanitize_terminal_strings(raw))
    }

    pub async fn get_state(&self, surface: &str) -> Value {
        let path = format!("{SPONSORED_SURVEY_PATH}?surface={surface}");
        match self.send(reqwest::Method::GET, &path, None).await {
            Ok(value) => value,
            Err(_) => json!({ "show": false }),
        }
    }

    pub async fn post(&self, payload: &Value) -> Value {
        match self
            .send(reqwest::Method::POST, SPONSORED_SURVEY_PATH, Some(payload))
            .await
        {
            Ok(value) => value,
            Err(error) => json!({ "ok": false, "error": error }),
        }
    }

    pub async fn answer(&self, request: &Value) -> Value {
        let mut payload = request.clone();
        if let Some(map) = payload.as_object_mut() {
            map.insert("action".to_string(), Value::String("answer".to_string()));
        }
        self.post(&payload).await
    }

    pub async fn dismiss(&self, campaign_id: &str, surface: &str) -> Value {
        self.post(&json!({
            "action": "dismiss",
            "campaignId": campaign_id,
            "surface": surface,
        }))
        .await
    }
}

fn valid_option_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub fn sponsored_offer_to_survey_state(offer: &Value, now: i64) -> Option<ProfileSurveyState> {
    let questions_value = offer.get("questions")?.as_array()?;
    let mut questions = Vec::with_capacity(questions_value.len());
    for question in questions_value {
        let kind = question.get("kind")?.as_str()?;
        if !SPONSORED_SURVEY_QUESTION_KINDS.contains(&kind) {
            return None;
        }
        let options_value = question.get("options").and_then(Value::as_array);
        let mut options = Vec::new();
        for option in options_value.into_iter().flatten() {
            let id = option.get("id")?.as_str()?;
            let label = option.get("label")?.as_str()?;
            if !valid_option_id(id)
                || label.trim().is_empty()
                || label.trim().chars().count() > 120
            {
                return None;
            }
            options.push(ProfileSurveyOption {
                id: id.to_string(),
                label: label.trim().to_string(),
                exclusive: option.get("exclusive").and_then(Value::as_bool).unwrap_or(false),
                not_applicable: false,
            });
        }
        if options.len() > 12 {
            return None;
        }
        if kind == "text" {
            if !options.is_empty() {
                return None;
            }
        } else if options.len() < 2 {
            return None;
        }
        let prompt = question.get("prompt")?.as_str()?.trim().to_string();
        if prompt.is_empty() || prompt.chars().count() > 300 {
            return None;
        }
        let id = question.get("id")?.as_str()?.to_string();
        questions.push(SurveyQuestion {
            id,
            revision: 1,
            prompt,
            multi: kind == "multi",
            options,
            sponsored_kind: Some(kind.to_string()),
        });
    }
    let resume_at = offer.get("resumeAt").and_then(Value::as_i64).unwrap_or(0);
    let step = resume_at.clamp(0, questions.len() as i64) as usize;
    if questions.is_empty() || step >= questions.len() {
        return None;
    }
    let campaign_id = offer.get("campaignId")?.as_str()?.to_string();
    let sponsor_name = offer.get("sponsorName")?.as_str()?.to_string();
    Some(ProfileSurveyState {
        version: 0,
        questions,
        reward_freebucks: offer
            .get("rewardFreebucks")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        dismiss_count: 0,
        step,
        answers: BTreeMap::new(),
        selection: Vec::new(),
        text_answers: BTreeMap::new(),
        text_answer: String::new(),
        text_editing: false,
        question_shown_at: now,
        rendered_at: None,
        viewed_question_id: None,
        status: "asking",
        sponsored: Some((campaign_id, sponsor_name)),
    })
}

pub fn sponsored_completion_line(rewarded_freebucks: f64) -> String {
    if rewarded_freebucks > 0.0 {
        format!(
            "✓ +{} added to your wallet",
            format_hours_with_unit(rewarded_freebucks)
        )
    } else {
        "✓ Thanks for answering".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_converts_and_clamps_resume() {
        let offer = json!({
            "campaignId": "c1",
            "sponsorName": "Sponsor",
            "resumeAt": 5,
            "rewardFreebucks": 10,
            "questions": [{
                "id": "q1",
                "prompt": "Pick one",
                "kind": "single",
                "options": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}]
            }]
        });
        let state = sponsored_offer_to_survey_state(&offer, 42).expect("state");
        assert_eq!(state.step, 1);
        assert_eq!(state.status, "asking");
        assert!(sponsored_offer_to_survey_state(&offer, 42).is_none());
    }

    #[test]
    fn completion_copy_uses_hours() {
        assert!(sponsored_completion_line(5.0).contains("1 hour"));
        assert_eq!(sponsored_completion_line(0.0), "✓ Thanks for answering");
    }
}
