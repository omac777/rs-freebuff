//! Cache-debug snapshots and provider request normalization, ported from
//! `common/src/util/cache-debug.ts` and
//! `packages/agent-runtime/src/util/cache-debug.ts`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

static CACHE_DEBUG_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheDebugCorrelation {
    pub project_root: String,
    pub filename: String,
    pub snapshot_id: String,
}

impl CacheDebugCorrelation {
    pub fn to_json(&self) -> Value {
        json!({
            "projectRoot": self.project_root,
            "filename": self.filename,
            "snapshotId": self.snapshot_id,
        })
    }

    pub fn serialize(&self) -> String {
        self.to_json().to_string()
    }
}

fn normalize_for_json(value: &Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.clone(),
        Value::Array(items) => Value::Array(items.iter().map(normalize_for_json).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, entry)| (key.clone(), normalize_for_json(entry)))
                .collect(),
        ),
    }
}

fn summarize_data_url(value: &str) -> Value {
    let (header, payload) = match value.find(',') {
        Some(index) => (&value[..index], &value[index + 1..]),
        None => (value, ""),
    };
    let media_type = header
        .get(5..)
        .and_then(|rest| rest.split(';').next())
        .filter(|media| !media.is_empty())
        .unwrap_or("unknown");
    let preview: String = payload.chars().take(32).collect();
    json!({
        "type": "data-url",
        "mediaType": media_type,
        "payloadLength": payload.chars().count(),
        "preview": preview,
    })
}

/// Replace data URLs and nested payloads with short summaries.
pub fn summarize_large_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(summarize_large_value).collect()),
        Value::String(text) if text.starts_with("data:") => summarize_data_url(text),
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, entry) in map {
                if key == "file_data"
                    && entry
                        .as_str()
                        .is_some_and(|text| text.starts_with("data:"))
                {
                    out.insert(key.clone(), summarize_data_url(entry.as_str().unwrap_or("")));
                } else if key == "arguments" && entry.is_string() {
                    out.insert(key.clone(), entry.clone());
                } else if key == "url"
                    && entry
                        .as_str()
                        .is_some_and(|text| text.starts_with("data:"))
                {
                    out.insert(
                        key.clone(),
                        summarize_data_url(entry.as_str().unwrap_or("")),
                    );
                } else {
                    out.insert(key.clone(), summarize_large_value(entry));
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn parse_request_body(body: &Value) -> Value {
    match body {
        Value::String(text) => serde_json::from_str::<Value>(text).unwrap_or_else(|_| body.clone()),
        other => other.clone(),
    }
}

/// The provider request body cut down to the fields that matter for caching.
pub fn normalize_provider_request_body_for_cache_debug(provider: &str, body: &Value) -> Value {
    let parsed = parse_request_body(body);
    let normalized = normalize_for_json(&parsed);
    let Some(map) = normalized.as_object() else {
        return normalized;
    };
    let mut out = Map::new();
    const COMMON_KEYS: [&str; 10] = [
        "model",
        "messages",
        "tools",
        "tool_choice",
        "response_format",
        "reasoning",
        "reasoning_effort",
        "verbosity",
        "provider",
        "system",
    ];
    for key in COMMON_KEYS {
        if let Some(value) = map.get(key) {
            out.insert(key.to_string(), summarize_large_value(value));
        }
    }
    if provider == "openrouter" {
        for key in ["models", "plugins", "web_search_options", "include_reasoning"] {
            if let Some(value) = map.get(key) {
                out.insert(key.to_string(), summarize_large_value(value));
            }
        }
    }
    Value::Object(out)
}

fn stable_hash(value: &Value) -> String {
    let normalized = normalize_for_json(value);
    let text = serde_json::to_string(&normalized).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .take(8)
        .collect::<String>()
        .chars()
        .take(8)
        .collect()
}

pub fn cache_debug_dir(project_root: &Path) -> PathBuf {
    project_root.join("debug").join("cache-debug")
}

fn snapshot_path(project_root: &Path, filename: &str) -> PathBuf {
    cache_debug_dir(project_root).join(filename)
}

fn message_snapshot(message: &Value) -> Value {
    let mut out = Map::new();
    out.insert(
        "role".to_string(),
        message.get("role").cloned().unwrap_or(Value::Null),
    );
    out.insert(
        "content".to_string(),
        message
            .get("content")
            .map(normalize_for_json)
            .unwrap_or(Value::Null),
    );
    for key in [
        "tags",
        "timeToLive",
        "sentAt",
        "providerOptions",
        "toolCallId",
        "toolName",
    ] {
        if let Some(value) = message.get(key) {
            out.insert(key.to_string(), normalize_for_json(value));
        }
    }
    Value::Object(out)
}

pub struct CacheDebugSnapshotRequest<'a> {
    pub agent_type: &'a str,
    pub system: &'a str,
    pub tool_definitions: &'a Value,
    pub messages: &'a [Value],
    pub project_root: &'a Path,
    pub run_id: Option<&'a str>,
    pub user_input_id: Option<&'a str>,
    pub agent_step_id: Option<&'a str>,
    pub model: Option<&'a str>,
}

/// Write one pre-conversion snapshot and return its correlation.
pub fn create_cache_debug_snapshot(
    request: CacheDebugSnapshotRequest<'_>,
) -> Result<CacheDebugCorrelation, String> {
    let dir = cache_debug_dir(request.project_root);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let snapshot_id = uuid::Uuid::new_v4().to_string();
    let index = CACHE_DEBUG_COUNTER.fetch_add(1, Ordering::SeqCst);
    let filename = format!("{index:03}-{}-{snapshot_id}.json", request.agent_type);
    let file_path = snapshot_path(request.project_root, &filename);
    let system_hash = stable_hash(&Value::String(request.system.to_string()));
    let tools_hash = stable_hash(request.tool_definitions);
    let snapshot = json!({
        "id": snapshot_id,
        "index": index,
        "filename": filename,
        "filePath": file_path.to_string_lossy(),
        "timestamp": iso_timestamp_now(),
        "agentType": request.agent_type,
        "runId": request.run_id,
        "userInputId": request.user_input_id,
        "agentStepId": request.agent_step_id,
        "model": request.model,
        "systemHash": system_hash,
        "toolsHash": tools_hash,
        "preConversion": {
            "systemPrompt": request.system,
            "toolDefinitions": request.tool_definitions,
            "messages": request.messages.iter().map(message_snapshot).collect::<Vec<_>>(),
        },
    });
    write_snapshot(&file_path, &snapshot)?;
    Ok(CacheDebugCorrelation {
        project_root: request.project_root.to_string_lossy().to_string(),
        filename,
        snapshot_id,
    })
}

fn write_snapshot(file_path: &Path, snapshot: &Value) -> Result<(), String> {
    if let Some(parent) = file_path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(snapshot).map_err(|error| error.to_string())?;
    fs::write(file_path, text).map_err(|error| error.to_string())
}

fn load_snapshot(project_root: &Path, filename: &str) -> Option<Value> {
    let path = snapshot_path(project_root, filename);
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn update_snapshot(
    correlation: &CacheDebugCorrelation,
    update: impl FnOnce(&mut Map<String, Value>),
) -> Result<(), String> {
    let project_root = Path::new(&correlation.project_root);
    let Some(mut existing) = load_snapshot(project_root, &correlation.filename) else {
        return Err(format!(
            "Could not find snapshot {} to enrich",
            correlation.filename
        ));
    };
    if existing.get("id").and_then(Value::as_str) != Some(correlation.snapshot_id.as_str()) {
        return Err(format!(
            "Snapshot ID mismatch while enriching {}",
            correlation.filename
        ));
    }
    let Some(map) = existing.as_object_mut() else {
        return Err("Snapshot is not an object".to_string());
    };
    update(map);
    let file_path = snapshot_path(project_root, &correlation.filename);
    write_snapshot(&file_path, &existing)
}

/// Add provider usage data to a snapshot.
pub fn enrich_cache_debug_snapshot_with_usage(
    correlation: &CacheDebugCorrelation,
    usage: &Value,
) -> Result<(), String> {
    update_snapshot(correlation, |map| {
        map.insert("usage".to_string(), usage.clone());
    })
}

/// Add the provider request to a snapshot.
pub fn enrich_cache_debug_snapshot_with_provider_request(
    correlation: &CacheDebugCorrelation,
    provider: &str,
    raw_body: &Value,
    normalized: &Value,
) -> Result<(), String> {
    update_snapshot(correlation, |map| {
        map.insert(
            "providerRequest".to_string(),
            json!({
                "provider": provider,
                "rawBody": summarize_large_value(&normalize_for_json(raw_body)),
                "normalized": summarize_large_value(&normalize_for_json(normalized)),
            }),
        );
    })
}

fn iso_timestamp_now() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    // Seconds since epoch in ISO-8601 UTC form.
    let days = now / 86_400;
    let seconds_of_day = now % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        seconds_of_day / 3_600,
        (seconds_of_day % 3_600) / 60,
        seconds_of_day % 60
    )
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_body_normalization_drops_unknown_fields() {
        let body = json!({
            "model": "m",
            "messages": [{"role": "user", "content": [
                {"type": "image", "url": "data:image/png;base64,AAAA"}
            ]}],
            "max_tokens": 100,
            "stream": true
        });
        let normalized = normalize_provider_request_body_for_cache_debug("anthropic", &body);
        assert_eq!(normalized["model"], "m");
        assert!(normalized.get("max_tokens").is_none());
        let url = &normalized["messages"][0]["content"][0]["url"];
        assert_eq!(url["type"], "data-url");
        assert_eq!(url["mediaType"], "image/png");
        assert_eq!(url["payloadLength"], 4);

        let raw = normalize_provider_request_body_for_cache_debug("openrouter", &body);
        assert_eq!(raw["model"], "m");
    }

    #[test]
    fn snapshot_round_trip_and_enrichment() {
        let root = std::env::temp_dir().join(format!(
            "freebuff-cache-debug-{}",
            uuid::Uuid::new_v4()
        ));
        let messages = vec![json!({"role": "user", "content": "hi", "tags": ["USER_PROMPT"]})];
        let tools = json!({"read_files": {"description": "read"}});
        let correlation = create_cache_debug_snapshot(CacheDebugSnapshotRequest {
            agent_type: "base",
            system: "sys",
            tool_definitions: &tools,
            messages: &messages,
            project_root: &root,
            run_id: Some("run"),
            user_input_id: None,
            agent_step_id: None,
            model: Some("m"),
        })
        .unwrap();
        let path = snapshot_path(&root, &correlation.filename);
        let snapshot: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(snapshot["agentType"], "base");
        assert_eq!(snapshot["preConversion"]["messages"][0]["tags"][0], "USER_PROMPT");
        assert_eq!(snapshot["systemHash"].as_str().unwrap().len(), 8);

        enrich_cache_debug_snapshot_with_usage(&correlation, &json!({"inputTokens": 5}))
            .unwrap();
        enrich_cache_debug_snapshot_with_provider_request(
            &correlation,
            "anthropic",
            &json!({"model": "m"}),
            &json!({"model": "m"}),
        )
        .unwrap();
        let updated: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(updated["usage"]["inputTokens"], 5);
        assert_eq!(updated["providerRequest"]["provider"], "anthropic");

        let wrong = CacheDebugCorrelation {
            snapshot_id: "other".to_string(),
            ..correlation
        };
        assert!(enrich_cache_debug_snapshot_with_usage(&wrong, &json!({})).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
