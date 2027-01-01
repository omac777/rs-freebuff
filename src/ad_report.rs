//! Ad reporting transport and report shaping.
//! Ported from `cli/src/utils/ad-report.ts` and `common/src/ads/ad-report.ts`.

use reqwest::Client;
use serde_json::{Map, Value, json};
use url::Url;

use crate::ad_client_identity::get_cli_ad_request_user_agent;
use crate::login::DEFAULT_FREEBUFF_WEB_URL;

pub const AD_REPORT_REASON_MIN_LENGTH: usize = 20;
pub const AD_REPORT_REASON_MAX_LENGTH: usize = 2000;

pub fn validate_ad_report_reason(reason: &str) -> Result<String, String> {
    let trimmed = reason.trim();
    let length = trimmed.chars().count();
    if length < AD_REPORT_REASON_MIN_LENGTH {
        return Err(format!(
            "Reason must be at least {AD_REPORT_REASON_MIN_LENGTH} characters"
        ));
    }
    if length > AD_REPORT_REASON_MAX_LENGTH {
        return Err(format!(
            "Reason must be at most {AD_REPORT_REASON_MAX_LENGTH} characters"
        ));
    }
    Ok(trimmed.to_string())
}

fn valid_destination(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none()
}

fn trim_to_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn copy_optional_string(
    source: &Map<String, Value>,
    target: &mut Map<String, Value>,
    key: &str,
    max_len: Option<usize>,
    min_len: usize,
) {
    let Some(text) = source.get(key).and_then(Value::as_str) else {
        return;
    };
    let trimmed = text.trim();
    if trimmed.len() < min_len {
        return;
    }
    let value = match max_len {
        Some(max) => trim_to_chars(trimmed, max),
        None => trimmed.to_string(),
    };
    target.insert(key.to_string(), json!(value));
}

/// Select explicit report fields from an ad object.
pub fn to_ad_report(ad: &Value) -> Value {
    let empty = Map::new();
    let source = ad.as_object().unwrap_or(&empty);
    let mut report = Map::new();

    let title = source
        .get("title")
        .and_then(Value::as_str)
        .map(|title| trim_to_chars(title.trim(), 300))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Untitled ad".to_string());
    report.insert("title".to_string(), json!(title));

    let url = source
        .get("url")
        .and_then(Value::as_str)
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
        .or_else(|| {
            source
                .get("clickUrl")
                .and_then(Value::as_str)
                .map(|url| url.trim().to_string())
                .filter(|url| !url.is_empty())
        });
    match url {
        Some(url) if valid_destination(&url) => {
            report.insert("url".to_string(), json!(trim_to_chars(&url, 4096)));
        }
        Some(_) => {}
        None => {}
    }

    if let Some(ad_text) = source.get("adText").and_then(Value::as_str) {
        report.insert(
            "adText".to_string(),
            json!(trim_to_chars(ad_text, 6000)),
        );
    }
    copy_optional_string(source, &mut report, "provider", Some(64), 0);
    copy_optional_string(source, &mut report, "surface", Some(80), 0);
    copy_optional_string(source, &mut report, "placementId", Some(160), 0);
    copy_optional_string(source, &mut report, "impUrl", Some(4096), 0);
    copy_optional_string(source, &mut report, "campaignId", Some(200), 1);
    copy_optional_string(source, &mut report, "proposalId", Some(200), 1);
    copy_optional_string(source, &mut report, "questionId", Some(200), 1);
    if let Some(reason) = source.get("reason").and_then(Value::as_str)
        && let Ok(reason) = validate_ad_report_reason(reason)
    {
        report.insert("reason".to_string(), json!(reason));
    }
    Value::Object(report)
}

pub fn to_sponsored_proposal_ad_report(proposal: &Value, surface: &str) -> Value {
    let source = proposal;
    let headline = source
        .get("headline")
        .and_then(Value::as_str)
        .unwrap_or("");
    let advertiser = source
        .get("advertiser_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let title = if headline.is_empty() {
        format!("Sponsored by {advertiser}")
    } else {
        headline.to_string()
    };
    let mut ad = Map::new();
    ad.insert("title".to_string(), json!(trim_to_chars(&title, 300)));
    ad.insert(
        "adText".to_string(),
        json!(trim_to_chars(
            source.get("body").and_then(Value::as_str).unwrap_or(""),
            6000
        )),
    );
    if let Some(url) = source.get("advertiser_cta_url").and_then(Value::as_str)
        && !url.trim().is_empty()
    {
        ad.insert("url".to_string(), json!(url.trim()));
    }
    ad.insert("provider".to_string(), json!("first_party"));
    ad.insert("surface".to_string(), json!(surface));
    ad.insert("placementId".to_string(), json!("sponsored-proposal"));
    if let Some(id) = source.get("_id").and_then(Value::as_str) {
        ad.insert("proposalId".to_string(), json!(id));
    }
    to_ad_report(&Value::Object(ad))
}

pub fn to_sponsored_survey_ad_report(
    survey: &Value,
    surface: &str,
    question: Option<&Value>,
) -> Value {
    let sponsor = survey
        .get("sponsorName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut ad = Map::new();
    ad.insert(
        "title".to_string(),
        json!(trim_to_chars(
            &format!("Sponsored survey by {sponsor}"),
            300
        )),
    );
    if let Some(question) = question {
        let prompt = question
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut lines = vec![prompt.to_string()];
        if let Some(options) = question.get("options").and_then(Value::as_array) {
            for option in options {
                if let Some(label) = option.get("label").and_then(Value::as_str) {
                    lines.push(label.to_string());
                }
            }
        }
        ad.insert(
            "adText".to_string(),
            json!(trim_to_chars(&lines.join("\n"), 6000)),
        );
    }
    ad.insert("provider".to_string(), json!("first_party"));
    ad.insert("surface".to_string(), json!(surface));
    ad.insert("placementId".to_string(), json!("sponsored-survey"));
    if let Some(campaign) = survey.get("campaignId").and_then(Value::as_str) {
        ad.insert("campaignId".to_string(), json!(campaign));
    }
    if let Some(id) = question
        .and_then(|question| question.get("id"))
        .and_then(Value::as_str)
    {
        ad.insert("questionId".to_string(), json!(id));
    }
    to_ad_report(&Value::Object(ad))
}

pub async fn report_ad(
    base_url: Option<&str>,
    token: Option<&str>,
    expected_token: Option<&str>,
    ad: &Value,
) -> Result<(), String> {
    let Some(token) = token else {
        return Err("Sign in to report this ad.".to_string());
    };
    if let Some(expected) = expected_token
        && token != expected
    {
        return Err("The report account changed. Open a new report.".to_string());
    }
    let source = ad.as_object().cloned().unwrap_or_default();
    let reason = source
        .get("reason")
        .and_then(Value::as_str)
        .ok_or_else(|| "Reason must be at least 20 characters".to_string())?;
    let reason = validate_ad_report_reason(reason)?;
    let mut report = to_ad_report(ad);
    if let Some(object) = report.as_object_mut() {
        object.insert("reason".to_string(), json!(reason));
    }
    let base = base_url.unwrap_or(DEFAULT_FREEBUFF_WEB_URL).trim_end_matches('/');
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "Could not send the ad report. Try again.".to_string())?;
    let response = client
        .post(format!("{base}/api/ads/report"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("user-agent", get_cli_ad_request_user_agent())
        .json(&report)
        .send()
        .await
        .map_err(|_| "Could not send the ad report. Try again.".to_string())?;
    let status = response.status();
    let result: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() || result.get("ok") != Some(&Value::Bool(true)) {
        return Err("Could not send the ad report. Try again.".to_string());
    }
    Ok(())
}
