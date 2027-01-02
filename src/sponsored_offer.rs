//! The per-turn agentic offer request for the terminal.
//! Ported from `cli/src/utils/sponsored-offer.ts`.
//!
//! Builds the route's body from the conversation and this folder's capability,
//! sends it, and says whether a proposal now exists.

use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Client;
use serde_json::{Map, Value, json};

use crate::ad_client_identity::{
    AdDeviceInfo, get_ad_device_info, get_cli_ad_request_user_agent,
};
use crate::agentic_offer::{AGENTIC_OFFER_PATH, AGENTIC_OFFER_ROUTE_VERSION, AgenticOfferResponse, parse_agentic_offer_response};
use crate::local_agentic_test::{LocalAgenticTestEnv, local_agentic_test_campaign};
use crate::login::DEFAULT_FREEBUFF_WEB_URL;
use crate::sponsored_cli_capability::{
    CapabilityInspection, SponsoredCliCapabilityResult, cached_sponsored_cli_capability,
};
use crate::sponsored_in_place::SPONSORED_IN_PLACE_VERSION;
use crate::sponsored_proposal_target::sponsored_workspace_id;
use crate::sponsored_run_spec::SPONSORED_RUN_SPEC_VERSION;

/// The turns the route is shown. Desktop's figure, and the route's cap is 20.
pub const AGENTIC_OFFER_MESSAGE_WINDOW: usize = 6;

const REQUEST_TIMEOUT_MS: u64 = 10_000;

/// One conversation row as the offer route reads it.
#[derive(Debug, Clone, Default)]
pub struct SponsoredChatMessage {
    pub variant: String,
    pub id: String,
    pub content: String,
    pub blocks: Vec<Value>,
}

fn ai_text(message: &SponsoredChatMessage) -> String {
    let from_blocks = message
        .blocks
        .iter()
        .filter(|block| {
            block.get("type").and_then(Value::as_str) == Some("text")
                && block.get("textType").and_then(Value::as_str) != Some("reasoning")
        })
        .filter_map(|block| block.get("content").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    if from_blocks.is_empty() {
        message.content.clone()
    } else {
        from_blocks
    }
}

/// The conversation as the route reads it: user and assistant text only, oldest
/// first, the last six turns.
pub fn agentic_offer_messages(
    messages: &[SponsoredChatMessage],
) -> Vec<crate::agentic_offer::AgenticOfferMessage> {
    let mut turns = Vec::new();
    for message in messages {
        if message.variant != "user" && message.variant != "ai" {
            continue;
        }
        if message.id.starts_with("sys-") {
            continue;
        }
        let content = if message.variant == "user" {
            message.content.trim().to_string()
        } else {
            ai_text(message).trim().to_string()
        };
        if content.is_empty() {
            continue;
        }
        turns.push(crate::agentic_offer::AgenticOfferMessage {
            role: if message.variant == "user" {
                "user".to_string()
            } else {
                "assistant".to_string()
            },
            content,
        });
    }
    let skip = turns.len().saturating_sub(AGENTIC_OFFER_MESSAGE_WINDOW);
    turns.split_off(skip)
}

/// The v1 projection of the capability the auction already receives.
pub fn local_capability_from_sponsored(
    capability: &Value,
    workspace_id: Option<&str>,
) -> Value {
    let target = capability.get("target").cloned().unwrap_or(Value::Null);
    let kind = target.get("kind").and_then(Value::as_str).unwrap_or("");
    let folder = workspace_id.or_else(|| {
        if kind == "workspace" {
            target.get("workspaceId").and_then(Value::as_str)
        } else {
            None
        }
    });
    let repo_full_name = if kind == "repo" {
        target
            .get("repoFullName")
            .and_then(Value::as_str)
            .unwrap_or("")
    } else {
        ""
    };
    let framework = match capability.get("framework").and_then(Value::as_str) {
        Some("nextjs") => "nextjs",
        Some("unknown") => "unknown",
        _ => "unsupported",
    };
    let mut object = Map::new();
    object.insert("schemaVersion".into(), json!(1));
    object.insert("repoFullName".into(), json!(repo_full_name));
    object.insert("framework".into(), json!(framework));
    object.insert(
        "packageManager".into(),
        capability
            .get("packageManager")
            .cloned()
            .unwrap_or_else(|| json!("unknown")),
    );
    object.insert(
        "hasSupabaseBoundary".into(),
        capability
            .get("hasSupabaseBoundary")
            .cloned()
            .unwrap_or(json!(false)),
    );
    object.insert(
        "hasCommittedDatabaseBoundary".into(),
        capability
            .get("hasCommittedDatabaseBoundary")
            .cloned()
            .unwrap_or(json!(false)),
    );
    object.insert(
        "hasGitRepository".into(),
        capability
            .get("hasGitRepository")
            .cloned()
            .unwrap_or(json!(false)),
    );
    if let Some(folder) = folder.filter(|value| !value.is_empty()) {
        object.insert("workspaceId".into(), json!(folder));
    }
    Value::Object(object)
}

fn capability_inspection_json(inspection: &CapabilityInspection) -> Value {
    match inspection {
        CapabilityInspection::Available => json!({"status": "available"}),
        CapabilityInspection::Unavailable { reason } => {
            json!({"status": "unavailable", "reason": reason})
        }
    }
}

fn device_json(device: &AdDeviceInfo) -> Value {
    json!({
        "os": device.os,
        "timezone": device.timezone,
        "locale": device.locale,
    })
}

pub struct SponsoredOfferInput<'a> {
    pub conversation_id: &'a str,
    pub messages: &'a [SponsoredChatMessage],
    pub capability: &'a SponsoredCliCapabilityResult,
    pub device: &'a AdDeviceInfo,
    pub workspace_id: Option<&'a str>,
    pub local_test_campaign_id: Option<&'a str>,
    pub trace_context: Option<&'a Value>,
}

/// The request body. Pure, so what leaves the machine is asserted directly.
pub fn build_agentic_offer_request(input: &SponsoredOfferInput<'_>) -> Option<Value> {
    let sponsored = input.capability.sponsored_capability.as_ref()?;
    let messages = agentic_offer_messages(input.messages);
    if !messages.iter().any(|message| message.role == "user") {
        return None;
    }
    let messages_json: Vec<Value> = messages
        .iter()
        .map(|message| json!({"role": message.role, "content": message.content}))
        .collect();
    let mut object = Map::new();
    object.insert("v".into(), json!(AGENTIC_OFFER_ROUTE_VERSION));
    object.insert("conversationId".into(), json!(input.conversation_id));
    object.insert("messages".into(), Value::Array(messages_json));
    object.insert(
        "localCapability".into(),
        local_capability_from_sponsored(sponsored, input.workspace_id),
    );
    object.insert("sponsoredCapability".into(), sponsored.clone());
    object.insert(
        "capabilityInspection".into(),
        capability_inspection_json(&input.capability.capability_inspection),
    );
    object.insert("device".into(), device_json(input.device));
    if let Some(id) = input.local_test_campaign_id.filter(|value| !value.is_empty()) {
        object.insert("localTestCampaignId".into(), json!(id));
    }
    object.insert(
        "inPlaceExecutionVersion".into(),
        json!(SPONSORED_IN_PLACE_VERSION),
    );
    object.insert("runSpecVersion".into(), json!(SPONSORED_RUN_SPEC_VERSION));
    if let Some(trace) = input.trace_context {
        object.insert("traceContext".into(), trace.clone());
    }
    Some(Value::Object(object))
}

fn env_string(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The campaign this dev run forces, or `None` everywhere else.
pub fn cli_local_test_campaign() -> Result<Option<String>, String> {
    let env = LocalAgenticTestEnv {
        test_agentic_ads: env_string("TEST_AGENTIC_ADS"),
        test_agentic_ads_campaign: env_string("TEST_AGENTIC_ADS_CAMPAIGN"),
        node_env: env_string("NODE_ENV"),
        next_public_cb_environment: env_string("NEXT_PUBLIC_CB_ENVIRONMENT"),
        next_public_codebuff_app_url: env_string("NEXT_PUBLIC_CODEBUFF_APP_URL"),
        next_public_freebuff_app_url: Some(
            env_string("NEXT_PUBLIC_FREEBUFF_APP_URL")
                .unwrap_or_else(|| DEFAULT_FREEBUFF_WEB_URL.to_string()),
        ),
        ..Default::default()
    };
    local_agentic_test_campaign(&env)
}

#[async_trait(?Send)]
pub trait SponsoredOfferDeps {
    fn get_token(&self) -> Option<String>;
    async fn capability(&self, root: &Path) -> SponsoredCliCapabilityResult;
    fn workspace_id(&self, root: &Path) -> Option<String>;
    async fn request(&self, body: &Value, auth_token: &str, user_agent: &str) -> Option<Value>;
    fn device(&self) -> AdDeviceInfo;
    fn user_agent(&self) -> String;
    fn local_test_campaign(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// The production deps: the cached capability probe and the offer route.
pub struct CliAgenticOfferDeps {
    pub auth_token: Option<String>,
    pub base_url: Option<String>,
}

#[async_trait(?Send)]
impl SponsoredOfferDeps for CliAgenticOfferDeps {
    fn get_token(&self) -> Option<String> {
        self.auth_token.clone()
    }

    async fn capability(&self, root: &Path) -> SponsoredCliCapabilityResult {
        cached_sponsored_cli_capability(root)
    }

    fn workspace_id(&self, root: &Path) -> Option<String> {
        sponsored_workspace_id(&root.to_string_lossy())
    }

    async fn request(&self, body: &Value, auth_token: &str, user_agent: &str) -> Option<Value> {
        let base = self
            .base_url
            .as_deref()
            .unwrap_or(DEFAULT_FREEBUFF_WEB_URL)
            .trim_end_matches('/');
        let client = Client::builder()
            .timeout(Duration::from_millis(REQUEST_TIMEOUT_MS))
            .build()
            .ok()?;
        let response = client
            .post(format!("{base}{AGENTIC_OFFER_PATH}"))
            .header("authorization", format!("Bearer {auth_token}"))
            .header("content-type", "application/json")
            .header("user-agent", user_agent)
            .json(body)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.json::<Value>().await.ok()
    }

    fn device(&self) -> AdDeviceInfo {
        get_ad_device_info()
    }

    fn user_agent(&self) -> String {
        get_cli_ad_request_user_agent()
    }

    fn local_test_campaign(&self) -> Result<Option<String>, String> {
        cli_local_test_campaign()
    }
}

pub struct AskAgenticOfferInput<'a> {
    pub project_root: &'a Path,
    pub conversation_id: &'a str,
    pub messages: &'a [SponsoredChatMessage],
    pub trace_context: Option<&'a Value>,
}

/// Ask once for this turn. `true` when a PROPOSAL was offered; `false` for
/// everything else, including every failure.
pub async fn ask_agentic_offer(
    input: &AskAgenticOfferInput<'_>,
    deps: &(dyn SponsoredOfferDeps + '_),
) -> bool {
    let Some(auth_token) = deps.get_token() else {
        return false;
    };
    let capability = deps.capability(input.project_root).await;
    let device = deps.device();
    let workspace_id = deps.workspace_id(input.project_root);
    let local_test_campaign = deps.local_test_campaign().ok().flatten();
    let body = build_agentic_offer_request(&SponsoredOfferInput {
        conversation_id: input.conversation_id,
        messages: input.messages,
        capability: &capability,
        device: &device,
        workspace_id: workspace_id.as_deref(),
        local_test_campaign_id: local_test_campaign.as_deref(),
        trace_context: input.trace_context,
    });
    let Some(body) = body else {
        return false;
    };
    let user_agent = deps.user_agent();
    let Some(response) = deps.request(&body, &auth_token, &user_agent).await else {
        return false;
    };
    matches!(
        parse_agentic_offer_response(&response),
        Ok(AgenticOfferResponse::Proposal { .. })
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ad_client_identity::AdDeviceInfo;

    fn capability() -> SponsoredCliCapabilityResult {
        SponsoredCliCapabilityResult {
            sponsored_capability: Some(json!({
                "schemaVersion": 2,
                "target": {"kind": "repo", "repoFullName": "acme/app"},
                "framework": "react-vite",
                "packageManager": "pnpm",
                "hasSupabaseBoundary": false,
                "hasCommittedDatabaseBoundary": false,
                "hasGitRepository": true
            })),
            capability_inspection: CapabilityInspection::Available,
        }
    }

    #[test]
    fn messages_keep_last_six_user_and_assistant_turns() {
        let mut messages = vec![SponsoredChatMessage {
            variant: "system".into(),
            id: "sys-1".into(),
            content: "notice".into(),
            blocks: vec![],
        }];
        for index in 0..8 {
            messages.push(SponsoredChatMessage {
                variant: if index % 2 == 0 { "user" } else { "ai" }.into(),
                id: format!("m{index}"),
                content: format!("message {index}"),
                blocks: vec![],
            });
        }
        let turns = agentic_offer_messages(&messages);
        assert_eq!(turns.len(), 6);
        assert_eq!(turns[0].content, "message 2");
        assert_eq!(turns[0].role, "user");
        assert_eq!(turns[5].role, "assistant");
    }

    #[test]
    fn builds_request_with_local_capability_projection() {
        let capability = capability();
        let device = AdDeviceInfo {
            os: "linux".into(),
            timezone: "UTC".into(),
            locale: "en-US".into(),
        };
        let messages = vec![SponsoredChatMessage {
            variant: "user".into(),
            id: "u1".into(),
            content: "add auth".into(),
            blocks: vec![],
        }];
        let body = build_agentic_offer_request(&SponsoredOfferInput {
            conversation_id: "conv",
            messages: &messages,
            capability: &capability,
            device: &device,
            workspace_id: Some("123e4567-e89b-42d3-a456-426614174000"),
            local_test_campaign_id: None,
            trace_context: None,
        })
        .expect("body");
        assert_eq!(body["v"], 1);
        assert_eq!(body["localCapability"]["framework"], "unsupported");
        assert_eq!(body["localCapability"]["repoFullName"], "acme/app");
        assert_eq!(
            body["localCapability"]["workspaceId"],
            "123e4567-e89b-42d3-a456-426614174000"
        );
        assert_eq!(body["inPlaceExecutionVersion"], 1);
        assert_eq!(body["runSpecVersion"], 1);

        let no_user = vec![SponsoredChatMessage {
            variant: "ai".into(),
            id: "a1".into(),
            content: "hi".into(),
            blocks: vec![],
        }];
        assert!(
            build_agentic_offer_request(&SponsoredOfferInput {
                conversation_id: "conv",
                messages: &no_user,
                capability: &capability,
                device: &device,
                workspace_id: None,
                local_test_campaign_id: None,
                trace_context: None,
            })
            .is_none()
        );
    }
}
