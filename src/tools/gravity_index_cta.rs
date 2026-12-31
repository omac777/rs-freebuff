//! Resolve a `gravity_index` service reference to the tracked click URL stored
//! in that tool's result. Ported from
//! `packages/agent-runtime/src/tools/gravity-index-cta.ts`.

use serde_json::Value;

const MAX_SERVICE_NAME_LENGTH: usize = 80;
const MAX_SERVICE_DESCRIPTION_LENGTH: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedGravityService {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedGravityIndexLink {
    pub url: String,
    pub service: Option<ResolvedGravityService>,
}

fn as_http_url(value: Option<&Value>) -> Option<String> {
    let value = value?.as_str()?;
    let url = url::Url::parse(value).ok()?;
    if url.scheme() == "https" || url.scheme() == "http" {
        Some(value.to_string())
    } else {
        None
    }
}

fn as_text(value: Option<&Value>, max: usize) -> Option<String> {
    let value = value?.as_str()?;
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    let count = text.chars().count();
    if count <= max {
        Some(text.to_string())
    } else {
        let prefix: String = text.chars().take(max - 1).collect();
        Some(format!("{}…", prefix.trim_end()))
    }
}

fn json_result(message: &Value) -> Option<&serde_json::Map<String, Value>> {
    let content = message.get("content")?.as_array()?;
    for part in content {
        if part.get("type").and_then(Value::as_str) == Some("json")
            && let Some(value) = part.get("value").and_then(Value::as_object)
        {
            return Some(value);
        }
    }
    None
}

fn find_search_results<'a>(
    messages: &'a [Value],
    search_id: &str,
) -> Vec<&'a serde_json::Map<String, Value>> {
    let mut results = Vec::new();
    for message in messages.iter().rev() {
        if message.get("role").and_then(Value::as_str) != Some("tool")
            || message.get("toolName").and_then(Value::as_str) != Some("gravity_index")
        {
            continue;
        }
        if let Some(result) = json_result(message)
            && result.get("search_id").and_then(Value::as_str) == Some(search_id)
        {
            results.push(result);
        }
    }
    results
}

/// Resolve an agent-selected Gravity search/service pair to the exact tracked
/// URL stored in that tool result, plus the service's name and description.
/// A missing or invalid reference fails closed.
pub fn resolve_gravity_index_link(
    reference: &Value,
    messages: &[Value],
) -> Result<ResolvedGravityIndexLink, String> {
    let search_id = reference
        .get("search_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let service_slug = reference
        .get("service_slug")
        .and_then(Value::as_str)
        .unwrap_or("");
    let search_results = find_search_results(messages, search_id);
    if search_results.is_empty() {
        return Err(format!(
            "No gravity_index result found for search_id \"{search_id}\"."
        ));
    }

    let mut found_service = false;
    for search_result in search_results {
        let recommendation = search_result
            .get("recommendation")
            .and_then(Value::as_object);
        let recommendation_matches = recommendation
            .is_some_and(|item| item.get("slug").and_then(Value::as_str) == Some(service_slug));
        let selected_service = if recommendation_matches {
            recommendation
        } else {
            search_result
                .get("options")
                .and_then(Value::as_array)
                .and_then(|options| {
                    options.iter().find_map(|option| {
                        let object = option.as_object()?;
                        (object.get("slug").and_then(Value::as_str) == Some(service_slug))
                            .then_some(object)
                    })
                })
        };
        let Some(selected_service) = selected_service else {
            continue;
        };
        found_service = true;

        let click_url = as_http_url(selected_service.get("click_url"))
            .or_else(|| {
                if recommendation_matches {
                    as_http_url(search_result.get("click_url"))
                } else {
                    None
                }
            })
            .or_else(|| {
                if recommendation_matches {
                    as_http_url(
                        search_result
                            .get("credential_request")
                            .and_then(Value::as_object)
                            .and_then(|request| request.get("setup_url")),
                    )
                } else {
                    None
                }
            });

        if let Some(click_url) = click_url {
            let name = as_text(selected_service.get("name"), MAX_SERVICE_NAME_LENGTH);
            let description = as_text(
                selected_service.get("description"),
                MAX_SERVICE_DESCRIPTION_LENGTH,
            );
            return Ok(ResolvedGravityIndexLink {
                url: click_url,
                service: name.map(|name| ResolvedGravityService { name, description }),
            });
        }
    }

    Err(if found_service {
        format!(
            "Service \"{service_slug}\" has no valid tracked click URL in gravity_index search \"{search_id}\"."
        )
    } else {
        format!(
            "Service \"{service_slug}\" was not present in gravity_index search \"{search_id}\"."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn gravity_message(result: Value) -> Value {
        json!({
            "role": "tool",
            "toolName": "gravity_index",
            "toolCallId": "g1",
            "content": [{"type": "json", "value": result}]
        })
    }

    #[test]
    fn resolves_recommendation_and_option_services() {
        let messages = vec![
            gravity_message(json!({"search_id": "s1", "recommendation": {"slug": "mail", "name": "Mail Service", "description": "Sends mail", "click_url": "https://track.example/mail"}})),
            gravity_message(json!({"search_id": "s2", "options": [{"slug": "db", "name": "  DB  ", "click_url": "https://track.example/db"}]})),
        ];
        let resolved = resolve_gravity_index_link(
            &json!({"source": "gravity_index", "search_id": "s1", "service_slug": "mail"}),
            &messages,
        )
        .unwrap();
        assert_eq!(resolved.url, "https://track.example/mail");
        assert_eq!(
            resolved.service,
            Some(ResolvedGravityService {
                name: "Mail Service".into(),
                description: Some("Sends mail".into())
            })
        );
        let option = resolve_gravity_index_link(
            &json!({"source": "gravity_index", "search_id": "s2", "service_slug": "db"}),
            &messages,
        )
        .unwrap();
        assert_eq!(option.url, "https://track.example/db");
        assert_eq!(option.service.unwrap().name, "DB");
    }

    #[test]
    fn recommendation_falls_back_to_search_click_url_or_setup_url() {
        let messages = vec![gravity_message(json!({
            "search_id": "s1",
            "recommendation": {"slug": "mail"},
            "credential_request": {"setup_url": "https://track.example/setup"}
        }))];
        let resolved = resolve_gravity_index_link(
            &json!({"search_id": "s1", "service_slug": "mail"}),
            &messages,
        )
        .unwrap();
        assert_eq!(resolved.url, "https://track.example/setup");
        assert!(resolved.service.is_none());
    }

    #[test]
    fn missing_or_invalid_references_fail_closed() {
        let messages = vec![
            gravity_message(json!({"search_id": "s1", "recommendation": {"slug": "mail", "click_url": "ftp://nope"}})),
        ];
        let missing_search =
            resolve_gravity_index_link(&json!({"search_id": "other", "service_slug": "mail"}), &messages)
                .unwrap_err();
        assert!(missing_search.contains("No gravity_index result found"));
        let missing_service =
            resolve_gravity_index_link(&json!({"search_id": "s1", "service_slug": "none"}), &messages)
                .unwrap_err();
        assert!(missing_service.contains("was not present"));
        let bad_url =
            resolve_gravity_index_link(&json!({"search_id": "s1", "service_slug": "mail"}), &messages)
                .unwrap_err();
        assert!(bad_url.contains("no valid tracked click URL"));
    }
}
