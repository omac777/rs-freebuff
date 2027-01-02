//! Optional ad reward offer schema.
//! Ported from `common/src/ads/reward-offer.ts`.

use serde::Serialize;
use serde_json::Value;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdRewardOffer {
    pub id: String,
    pub title: String,
    pub reward: i64,
    pub task_url: String,
}

pub const AD_REWARD_CONDITION: &str =
    "After proof approval and advertiser confirmation.";

fn parse_task_url(value: &str) -> Result<(), String> {
    let Ok(url) = Url::parse(value) else {
        return Err("Invalid URL".to_string());
    };
    let host = url.host_str().unwrap_or("");
    let allowed = url.scheme() == "https"
        || (url.scheme() == "http"
            && (host == "localhost" || host == "127.0.0.1" || host == "[::1]"));
    if allowed {
        Ok(())
    } else {
        Err("Invalid URL".to_string())
    }
}

fn validate_non_empty(value: Option<&Value>, field: &str) -> Result<String, String> {
    let Some(text) = value.and_then(Value::as_str) else {
        return Err(format!("{field}: expected string"));
    };
    if text.is_empty() {
        return Err(format!("{field}: must not be empty"));
    }
    Ok(text.to_string())
}

pub fn parse_ad_reward_offer(value: &Value) -> Result<AdRewardOffer, Vec<String>> {
    let Some(object) = value.as_object() else {
        return Err(vec!["expected object".to_string()]);
    };
    let mut issues = Vec::new();
    let id = match validate_non_empty(object.get("id"), "id") {
        Ok(text) => Some(text),
        Err(issue) => {
            issues.push(issue);
            None
        }
    };
    let title = match validate_non_empty(object.get("title"), "title") {
        Ok(text) => Some(text),
        Err(issue) => {
            issues.push(issue);
            None
        }
    };
    let reward = object.get("reward").and_then(Value::as_i64).filter(|n| *n > 0);
    if reward.is_none() {
        issues.push("reward: expected positive integer".to_string());
    }
    let task_url = match object.get("taskUrl").and_then(Value::as_str) {
        Some(text) => match parse_task_url(text) {
            Ok(()) => Some(text.to_string()),
            Err(issue) => {
                issues.push(format!("taskUrl: {issue}"));
                None
            }
        },
        None => {
            issues.push("taskUrl: expected string".to_string());
            None
        }
    };
    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(AdRewardOffer {
        id: id.unwrap_or_default(),
        title: title.unwrap_or_default(),
        reward: reward.unwrap_or(0),
        task_url: task_url.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reward_offer_accepts_https_and_local_http_only() {
        let good = json!({
            "id": "r1",
            "title": "Reward",
            "reward": 10,
            "taskUrl": "https://example.com/task",
            "extra": true
        });
        let offer = parse_ad_reward_offer(&good).expect("offer");
        assert_eq!(offer.reward, 10);
        assert_eq!(offer.task_url, "https://example.com/task");
        let local = json!({
            "id": "r1",
            "title": "Reward",
            "reward": 1,
            "taskUrl": "http://localhost:3000/t"
        });
        assert!(parse_ad_reward_offer(&local).is_ok());
        for bad in [
            json!({ "id": "", "title": "t", "reward": 1, "taskUrl": "https://x.com" }),
            json!({ "id": "r", "title": "t", "reward": 0, "taskUrl": "https://x.com" }),
            json!({ "id": "r", "title": "t", "reward": 1.5, "taskUrl": "https://x.com" }),
            json!({ "id": "r", "title": "t", "reward": 1, "taskUrl": "http://example.com" }),
        ] {
            assert!(parse_ad_reward_offer(&bad).is_err());
        }
    }
}
