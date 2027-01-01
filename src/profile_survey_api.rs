//! Profile survey HTTP transport and in-memory fake client.
//! Ported from `cli/src/utils/profile-survey-api.ts`.

use std::sync::Mutex;

use reqwest::Client;
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::login::DEFAULT_FREEBUFF_WEB_URL;
use crate::terminal_safe_text::sanitize_terminal_strings;

pub const PROFILE_SURVEY_PATH: &str = "/api/profile-survey";
const REQUEST_TIMEOUT_SECS: u64 = 10;

pub fn cli_ad_request_user_agent() -> String {
    let version = std::env::var("CODEBUFF_CLI_VERSION").unwrap_or_else(|_| "dev".to_string());
    format!("Freebuff-CLI/{}", version.trim())
}

fn is_state_response(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    if object.get("show") == Some(&Value::Bool(false)) {
        return true;
    }
    object.get("show") == Some(&Value::Bool(true))
        && object.get("version").is_some_and(Value::is_number)
        && object.get("questions").is_some_and(Value::is_array)
        && object.get("answers").is_some_and(Value::is_array)
        && object.get("resumeAt").is_some_and(Value::is_number)
        && object
            .get("rewardFreebucks")
            .is_some_and(Value::is_number)
}

pub struct HttpProfileSurveyClient {
    base_url: String,
    token: Option<String>,
    client: Client,
}

impl HttpProfileSurveyClient {
    pub fn new(base_url: Option<&str>, token: Option<String>) -> Self {
        let base = base_url
            .unwrap_or(DEFAULT_FREEBUFF_WEB_URL)
            .trim_end_matches('/')
            .to_string();
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            base_url: base,
            token,
            client,
        }
    }

    async fn request(
        &self,
        method: reqwest::Method,
        token: &str,
        payload: Option<&Value>,
    ) -> Value {
        let url = format!("{}{}", self.base_url, PROFILE_SURVEY_PATH);
        let mut request = self
            .client
            .request(method, url)
            .header("authorization", format!("Bearer {token}"))
            .header("user-agent", cli_ad_request_user_agent());
        if let Some(payload) = payload {
            request = request
                .header("content-type", "application/json")
                .json(payload);
        }
        let Ok(response) = request.send().await else {
            return json!({ "ok": false, "error": "network" });
        };
        let status = response.status();
        let body = response.json::<Value>().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let error = body
                .get("error")
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| value.to_string())
                })
                .unwrap_or_else(|| format!("http_{}", status.as_u16()));
            return json!({ "ok": false, "error": error });
        }
        body
    }

    pub async fn get_state(&self) -> Value {
        let Some(token) = &self.token else {
            return json!({ "show": false, "reason": "signed_out" });
        };
        let body = self.request(reqwest::Method::GET, token, None).await;
        if body.get("ok") == Some(&Value::Bool(false)) {
            return json!({ "show": false, "reason": "no_active_version" });
        }
        let state = sanitize_terminal_strings(body);
        if !is_state_response(&state) {
            return json!({ "show": false, "reason": "no_active_version" });
        }
        state
    }

    pub async fn post(&self, payload: &Value) -> Value {
        let Some(token) = &self.token else {
            return json!({ "ok": false, "error": "signed_out" });
        };
        let body = self
            .request(reqwest::Method::POST, token, Some(payload))
            .await;
        let Some(object) = body.as_object() else {
            return json!({ "ok": false, "error": "bad_response" });
        };
        if !object.contains_key("ok") {
            return json!({ "ok": false, "error": "bad_response" });
        }
        body
    }
}

pub struct FakeProfileSurveyClient {
    state: Value,
    stopped: bool,
    fail_posts: bool,
    answered: Mutex<Vec<String>>,
    paid: Mutex<bool>,
    pub requests: Mutex<Vec<Value>>,
    pub get_calls: Mutex<usize>,
}

impl FakeProfileSurveyClient {
    pub fn new(state: Value, stopped: bool, fail_posts: bool) -> Self {
        let answered = state
            .get("answers")
            .and_then(Value::as_array)
            .map(|answers| {
                answers
                    .iter()
                    .filter_map(|item| {
                        item.get("questionId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            state,
            stopped,
            fail_posts,
            answered: Mutex::new(answered),
            paid: Mutex::new(false),
            requests: Mutex::new(Vec::new()),
            get_calls: Mutex::new(0),
        }
    }

    pub async fn get_state(&self) -> Value {
        if let Ok(mut calls) = self.get_calls.lock() {
            *calls += 1;
        }
        self.state.clone()
    }

    pub async fn post(&self, request: &Value) -> Value {
        if let Ok(mut requests) = self.requests.lock() {
            requests.push(request.clone());
        }
        if self.fail_posts {
            return json!({ "ok": false, "error": "fake_failure" });
        }
        let action = request.get("action").and_then(Value::as_str).unwrap_or("");
        if action == "dismiss" {
            let snoozed = if self.stopped {
                Value::Null
            } else {
                json!(iso_from_unix_seconds(
                    OffsetDateTime::now_utc().unix_timestamp() + 7 * 24 * 60 * 60
                ))
            };
            return json!({
                "ok": true,
                "dismissed": true,
                "stopped": self.stopped,
                "snoozedUntil": snoozed
            });
        }
        if action == "clear" {
            return json!({ "ok": true, "cleared": true });
        }
        if action == "event" {
            return json!({ "ok": true, "recorded": true });
        }
        let question_id = request
            .get("questionId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        {
            if let Ok(mut answered) = self.answered.lock()
                && !answered.iter().any(|id| id == &question_id)
            {
                answered.push(question_id);
            }
        }
        let show = self.state.get("show") == Some(&Value::Bool(true));
        let total = if show {
            self.state
                .get("questions")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0)
        } else {
            0
        };
        let answered_count = self.answered.lock().map(|a| a.len()).unwrap_or(0);
        if answered_count < total {
            return json!({ "ok": true, "completed": false });
        }
        let mut paid = self.paid.lock().unwrap_or_else(|e| e.into_inner());
        let reward = if !*paid && show {
            self.state
                .get("rewardFreebucks")
                .cloned()
                .unwrap_or(json!(0))
        } else {
            json!(0)
        };
        *paid = true;
        json!({ "ok": true, "completed": true, "rewardedFreebucks": reward })
    }
}

fn iso_from_unix_seconds(seconds: i64) -> String {
    let Ok(datetime) = OffsetDateTime::from_unix_timestamp(seconds) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        datetime.year(),
        u8::from(datetime.month()),
        datetime.day(),
        datetime.hour(),
        datetime.minute(),
        datetime.second()
    )
}
