//! Client capability evidence for sponsored offers.
//! Ported from `common/src/ads/sponsored-capability.ts`.
//!
//! Client evidence only: the execution host rechecks these facts before
//! Accept.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::sponsored_cli_capability::CapabilityInspection;
use crate::sponsored_execution_surface::{
    SPONSORED_EXECUTION_SURFACES, supabase_foundation_mode,
};
use crate::sponsored_proposal_target::SponsoredLocalTarget;

/// Client evidence only: the execution host rechecks these facts before Accept.
pub const SPONSORED_CAPABILITY_REASONS: [&str; 14] = [
    "no_git_repository",
    "enclosing_repository",
    "git_unavailable",
    "missing_workspace_identity",
    "no_committed_head",
    "windows_no_containment",
    "bubblewrap_missing",
    "unsupported_platform",
    "inspection_failed",
    "unsupported_framework",
    "unreadable_package_manifest",
    "no_consent_bridge",
    "containment_probe_failed",
    // COD-642: the sponsored file tools cannot hold this project's volume.
    "file_layer_unavailable",
];

pub const SPONSORED_CAPABILITY_FRAMEWORKS: [&str; 5] =
    ["nextjs", "react-vite", "nodejs", "unsupported", "unknown"];
pub const SPONSORED_CAPABILITY_PACKAGE_MANAGERS: [&str; 5] =
    ["bun", "npm", "pnpm", "yarn", "unknown"];
pub const SPONSORED_CAPABILITY_EXECUTION_STATUSES: [&str; 2] = ["available", "unavailable"];

/// The runtimes a sponsored run can execute, as the run itself sees them.
pub const SPONSORED_RUNTIMES: [&str; 4] = ["node", "npx", "bun", "python"];

/// The stacks the reviewed Supabase foundation procedure runs on. THE ONE LIST.
pub const SUPABASE_FOUNDATION_RUNNABLE_FRAMEWORKS: [&str; 3] =
    ["nextjs", "react-vite", "nodejs"];

static REPO_FULL_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[a-z0-9][a-z0-9._-]{0,98}/[a-z0-9][a-z0-9._-]{0,98}$")
        .expect("repo full name pattern valid")
});
static WORKSPACE_UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
        .expect("workspace uuid pattern valid")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredCapabilityIssue {
    pub path: String,
    pub message: String,
}

fn fail<T>(
    path: impl Into<String>,
    message: impl Into<String>,
) -> Result<T, Vec<SponsoredCapabilityIssue>> {
    Err(vec![SponsoredCapabilityIssue {
        path: path.into(),
        message: message.into(),
    }])
}

fn strict_keys(
    obj: &Map<String, Value>,
    allowed: &[&str],
    path: &str,
) -> Result<(), Vec<SponsoredCapabilityIssue>> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return fail(format!("{path}.{key}"), "Unrecognized key");
        }
    }
    Ok(())
}

fn require_bool(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<bool, Vec<SponsoredCapabilityIssue>> {
    match obj.get(key) {
        Some(Value::Bool(flag)) => Ok(*flag),
        _ => fail(format!("{path}.{key}"), "Expected boolean"),
    }
}

fn optional_bool(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<bool>, Vec<SponsoredCapabilityIssue>> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        _ => fail(format!("{path}.{key}"), "Expected boolean"),
    }
}

fn require_string(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<String, Vec<SponsoredCapabilityIssue>> {
    match obj.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        _ => fail(format!("{path}.{key}"), "Expected string"),
    }
}

fn enum_field(
    obj: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    path: &str,
) -> Result<String, Vec<SponsoredCapabilityIssue>> {
    match obj.get(key).and_then(Value::as_str) {
        Some(value) if allowed.contains(&value) => Ok(value.to_string()),
        _ => fail(format!("{path}.{key}"), "Invalid enum value"),
    }
}

fn optional_enum_field(
    obj: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    path: &str,
) -> Result<Option<String>, Vec<SponsoredCapabilityIssue>> {
    match obj.get(key) {
        None => Ok(None),
        Some(value) => match value.as_str() {
            Some(text) if allowed.contains(&text) => Ok(Some(text.to_string())),
            _ => fail(format!("{path}.{key}"), "Invalid enum value"),
        },
    }
}

/// Parse `sponsoredLocalTargetSchema`.
pub fn parse_sponsored_local_target(
    value: &Value,
    path: &str,
) -> Result<SponsoredLocalTarget, Vec<SponsoredCapabilityIssue>> {
    let Some(obj) = value.as_object() else {
        return fail(path, "Expected object");
    };
    match obj.get("kind").and_then(Value::as_str) {
        Some("repo") => {
            strict_keys(obj, &["kind", "repoFullName"], path)?;
            let name = require_string(obj, "repoFullName", path)?;
            if !REPO_FULL_NAME.is_match(&name) {
                return fail(format!("{path}.repoFullName"), "Invalid");
            }
            Ok(SponsoredLocalTarget::Repo {
                repo_full_name: name,
            })
        }
        Some("workspace") => {
            strict_keys(obj, &["kind", "workspaceId"], path)?;
            let workspace_id = require_string(obj, "workspaceId", path)?;
            if !WORKSPACE_UUID.is_match(&workspace_id) {
                return fail(format!("{path}.workspaceId"), "Invalid uuid");
            }
            Ok(SponsoredLocalTarget::Workspace { workspace_id })
        }
        _ => fail(format!("{path}.kind"), "Invalid discriminator value"),
    }
}

/// Parse `capabilityInspectionSchema`.
pub fn parse_capability_inspection(value: &Value) -> Option<CapabilityInspection> {
    let obj = value.as_object()?;
    match obj.get("status").and_then(Value::as_str) {
        Some("available") => {
            (obj.len() == 1 && obj.contains_key("status")).then_some(CapabilityInspection::Available)
        }
        Some("unavailable") => {
            if obj.len() != 2 || !obj.contains_key("status") || !obj.contains_key("reason") {
                return None;
            }
            let reason = obj.get("reason").and_then(Value::as_str)?;
            SPONSORED_CAPABILITY_REASONS
                .iter()
                .copied()
                .find(|known| *known == reason)
                .map(|reason| CapabilityInspection::Unavailable { reason })
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredCapabilityExecution {
    pub surface: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outbound_network: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_desktop_tools: Option<bool>,
}

fn parse_execution(
    value: &Value,
    path: &str,
) -> Result<SponsoredCapabilityExecution, Vec<SponsoredCapabilityIssue>> {
    let Some(obj) = value.as_object() else {
        return fail(path, "Expected object");
    };
    strict_keys(
        obj,
        &[
            "surface",
            "status",
            "reason",
            "outboundNetwork",
            "nativeDesktopTools",
        ],
        path,
    )?;
    Ok(SponsoredCapabilityExecution {
        surface: enum_field(obj, "surface", &SPONSORED_EXECUTION_SURFACES, path)?,
        status: enum_field(obj, "status", &SPONSORED_CAPABILITY_EXECUTION_STATUSES, path)?,
        reason: optional_enum_field(obj, "reason", &SPONSORED_CAPABILITY_REASONS, path)?,
        outbound_network: optional_bool(obj, "outboundNetwork", path)?,
        native_desktop_tools: optional_bool(obj, "nativeDesktopTools", path)?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredCapability {
    pub schema_version: u8,
    pub target: SponsoredLocalTarget,
    pub framework: String,
    pub package_manager: String,
    pub has_supabase_boundary: bool,
    pub has_committed_database_boundary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_committed_auth_boundary: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_committed_storage_boundary: Option<bool>,
    pub has_git_repository: bool,
    pub has_committed_head: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_runtimes: Option<Vec<String>>,
    pub execution: SponsoredCapabilityExecution,
}

const WORKTREE_KEYS: [&str; 11] = [
    "schemaVersion",
    "target",
    "framework",
    "packageManager",
    "hasSupabaseBoundary",
    "hasCommittedDatabaseBoundary",
    "hasCommittedAuthBoundary",
    "hasCommittedStorageBoundary",
    "hasGitRepository",
    "hasCommittedHead",
    "availableRuntimes",
];

const CAPABILITY_KEYS: [&str; 12] = [
    "schemaVersion",
    "target",
    "framework",
    "packageManager",
    "hasSupabaseBoundary",
    "hasCommittedDatabaseBoundary",
    "hasCommittedAuthBoundary",
    "hasCommittedStorageBoundary",
    "hasGitRepository",
    "hasCommittedHead",
    "availableRuntimes",
    "execution",
];

fn parse_schema_version(
    obj: &Map<String, Value>,
    path: &str,
) -> Result<u8, Vec<SponsoredCapabilityIssue>> {
    match obj.get("schemaVersion") {
        Some(value) if value.as_f64() == Some(2.0) => Ok(2),
        _ => fail(format!("{path}.schemaVersion"), "Invalid literal"),
    }
}

fn parse_available_runtimes(
    obj: &Map<String, Value>,
    path: &str,
) -> Result<Option<Vec<String>>, Vec<SponsoredCapabilityIssue>> {
    match obj.get("availableRuntimes") {
        None => Ok(None),
        Some(Value::Array(items)) => {
            if items.len() > 8 {
                return fail(
                    format!("{path}.availableRuntimes"),
                    "Array must contain at most 8 element(s)",
                );
            }
            let mut runtimes = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(name) if SPONSORED_RUNTIMES.contains(&name) => {
                        runtimes.push(name.to_string())
                    }
                    _ => {
                        return fail(
                            format!("{path}.availableRuntimes"),
                            "Invalid enum value",
                        );
                    }
                }
            }
            Ok(Some(runtimes))
        }
        Some(_) => fail(format!("{path}.availableRuntimes"), "Expected array"),
    }
}

struct WorktreeFields {
    schema_version: u8,
    target: SponsoredLocalTarget,
    framework: String,
    package_manager: String,
    has_supabase_boundary: bool,
    has_committed_database_boundary: bool,
    has_committed_auth_boundary: Option<bool>,
    has_committed_storage_boundary: Option<bool>,
    has_git_repository: bool,
    has_committed_head: bool,
    available_runtimes: Option<Vec<String>>,
}

fn parse_worktree_fields(
    obj: &Map<String, Value>,
    path: &str,
) -> Result<WorktreeFields, Vec<SponsoredCapabilityIssue>> {
    let schema_version = parse_schema_version(obj, path)?;
    let target_value = match obj.get("target") {
        Some(value) => value,
        None => return fail(format!("{path}.target"), "Required"),
    };
    let target = parse_sponsored_local_target(target_value, &format!("{path}.target"))?;
    Ok(WorktreeFields {
        schema_version,
        target,
        framework: enum_field(obj, "framework", &SPONSORED_CAPABILITY_FRAMEWORKS, path)?,
        package_manager: enum_field(
            obj,
            "packageManager",
            &SPONSORED_CAPABILITY_PACKAGE_MANAGERS,
            path,
        )?,
        has_supabase_boundary: require_bool(obj, "hasSupabaseBoundary", path)?,
        has_committed_database_boundary: require_bool(obj, "hasCommittedDatabaseBoundary", path)?,
        has_committed_auth_boundary: optional_bool(obj, "hasCommittedAuthBoundary", path)?,
        has_committed_storage_boundary: optional_bool(obj, "hasCommittedStorageBoundary", path)?,
        has_git_repository: require_bool(obj, "hasGitRepository", path)?,
        has_committed_head: require_bool(obj, "hasCommittedHead", path)?,
        available_runtimes: parse_available_runtimes(obj, path)?,
    })
}

/// Parse `sponsoredCapabilitySchema`.
pub fn parse_sponsored_capability(
    value: &Value,
) -> Result<SponsoredCapability, Vec<SponsoredCapabilityIssue>> {
    let path = "sponsoredCapability";
    let Some(obj) = value.as_object() else {
        return fail(path, "Expected object");
    };
    strict_keys(obj, &CAPABILITY_KEYS, path)?;
    let fields = parse_worktree_fields(obj, path)?;
    let execution_value = match obj.get("execution") {
        Some(value) => value,
        None => return fail(format!("{path}.execution"), "Required"),
    };
    let execution = parse_execution(execution_value, &format!("{path}.execution"))?;
    Ok(SponsoredCapability {
        schema_version: fields.schema_version,
        target: fields.target,
        framework: fields.framework,
        package_manager: fields.package_manager,
        has_supabase_boundary: fields.has_supabase_boundary,
        has_committed_database_boundary: fields.has_committed_database_boundary,
        has_committed_auth_boundary: fields.has_committed_auth_boundary,
        has_committed_storage_boundary: fields.has_committed_storage_boundary,
        has_git_repository: fields.has_git_repository,
        has_committed_head: fields.has_committed_head,
        available_runtimes: fields.available_runtimes,
        execution,
    })
}

/// The browser workspace's worktree facts on the offer route: a v2 capability
/// with NO `execution`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudWorktreeCapability {
    pub schema_version: u8,
    pub target: SponsoredLocalTarget,
    pub framework: String,
    pub package_manager: String,
    pub has_supabase_boundary: bool,
    pub has_committed_database_boundary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_committed_auth_boundary: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_committed_storage_boundary: Option<bool>,
    pub has_git_repository: bool,
    pub has_committed_head: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_runtimes: Option<Vec<String>>,
}

/// Parse `cloudWorktreeCapabilitySchema` (a capability with no `execution`).
pub fn parse_cloud_worktree_capability(
    value: &Value,
) -> Result<CloudWorktreeCapability, Vec<SponsoredCapabilityIssue>> {
    let path = "cloudWorktreeCapability";
    let Some(obj) = value.as_object() else {
        return fail(path, "Expected object");
    };
    strict_keys(obj, &WORKTREE_KEYS, path)?;
    let fields = parse_worktree_fields(obj, path)?;
    Ok(CloudWorktreeCapability {
        schema_version: fields.schema_version,
        target: fields.target,
        framework: fields.framework,
        package_manager: fields.package_manager,
        has_supabase_boundary: fields.has_supabase_boundary,
        has_committed_database_boundary: fields.has_committed_database_boundary,
        has_committed_auth_boundary: fields.has_committed_auth_boundary,
        has_committed_storage_boundary: fields.has_committed_storage_boundary,
        has_git_repository: fields.has_git_repository,
        has_committed_head: fields.has_committed_head,
        available_runtimes: fields.available_runtimes,
    })
}

/// Whether a framework can run the Supabase foundation procedure.
pub fn supabase_foundation_framework_runnable(framework: &str) -> bool {
    SUPABASE_FOUNDATION_RUNNABLE_FRAMEWORKS.contains(&framework)
}

/// The framework-and-surface half of foundation admission, per wave.
pub fn supabase_foundation_stack_eligible(
    framework: &str,
    surface: &str,
    raw_mode: Option<&str>,
) -> bool {
    let Some(mode) = supabase_foundation_mode(raw_mode) else {
        return false;
    };
    if !supabase_foundation_framework_runnable(framework) {
        return false;
    }
    // The LEGACY Supabase format stays macOS/Linux: Windows is refused by name.
    if surface == "desktop_windows" {
        return false;
    }
    if mode == "foundation-mac" {
        return surface == "desktop_macos" && framework == "nextjs";
    }
    if mode == "foundation-desktop" || mode == "foundation-backend-desktop" {
        return surface.starts_with("desktop_");
    }
    true
}

/// Each later wave includes the earlier wave; absent/legacy settings never opt in.
pub fn supabase_foundation_capability_eligible(
    capability: Option<&SponsoredCapability>,
    raw_mode: Option<&str>,
) -> bool {
    let Some(capability) = capability else {
        return false;
    };
    if !capability.has_git_repository
        || !capability.has_committed_head
        || capability.execution.status != "available"
        || capability.execution.reason.is_some()
    {
        return false;
    }
    supabase_foundation_stack_eligible(
        &capability.framework,
        &capability.execution.surface,
        raw_mode,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capability_value() -> Value {
        json!({
            "schemaVersion": 2,
            "target": {
                "kind": "workspace",
                "workspaceId": "00000000-0000-4000-8000-000000000001"
            },
            "framework": "nextjs",
            "packageManager": "npm",
            "hasSupabaseBoundary": false,
            "hasCommittedDatabaseBoundary": false,
            "hasGitRepository": true,
            "hasCommittedHead": true,
            "execution": { "surface": "desktop_macos", "status": "available" }
        })
    }

    #[test]
    fn parses_capability_and_preserves_optional_fields() {
        let parsed = parse_sponsored_capability(&capability_value()).expect("valid capability");
        assert_eq!(parsed.schema_version, 2);
        assert_eq!(parsed.execution.surface, "desktop_macos");
        assert!(parsed.available_runtimes.is_none());
        assert!(parsed.has_committed_auth_boundary.is_none());
        let mut with_optional = capability_value();
        with_optional["availableRuntimes"] = json!(["node", "npx"]);
        with_optional["hasCommittedAuthBoundary"] = json!(false);
        with_optional["execution"]["outboundNetwork"] = json!(true);
        let parsed = parse_sponsored_capability(&with_optional).expect("valid capability");
        assert_eq!(
            parsed.available_runtimes,
            Some(vec!["node".to_string(), "npx".to_string()])
        );
        assert_eq!(parsed.has_committed_auth_boundary, Some(false));
        assert_eq!(parsed.execution.outbound_network, Some(true));
        let serialized = serde_json::to_value(&parsed).expect("serializes");
        assert_eq!(serialized, with_optional);
    }

    #[test]
    fn rejects_bad_shapes_and_unknown_keys() {
        assert!(parse_sponsored_capability(&capability_value()).is_ok());
        let mut bad = capability_value();
        bad["availableRuntimes"] = json!(["deno"]);
        assert!(parse_sponsored_capability(&bad).is_err());
        let mut bad = capability_value();
        bad["execution"]["outboundNetwork"] = json!("true");
        assert!(parse_sponsored_capability(&bad).is_err());
        let mut bad = capability_value();
        bad["localPath"] = json!("/secret");
        assert!(parse_sponsored_capability(&bad).is_err());
        let mut bad = capability_value();
        bad["target"] = json!({ "kind": "workspace", "workspaceId": "/private/project" });
        assert!(parse_sponsored_capability(&bad).is_err());
        let mut bad = capability_value();
        bad["execution"] = json!({ "surface": "windows", "status": "available" });
        assert!(parse_sponsored_capability(&bad).is_err());
        let mut bad = capability_value();
        bad["hasCommittedAuthBoundary"] = json!("unknown");
        assert!(parse_sponsored_capability(&bad).is_err());
    }

    #[test]
    fn foundation_waves_admit_only_qualified_stacks() {
        assert!(!supabase_foundation_framework_runnable("unknown"));
        assert!(!supabase_foundation_framework_runnable("unsupported"));
        assert!(!supabase_foundation_framework_runnable("vue"));
        assert!(!supabase_foundation_framework_runnable(""));
        let capability = parse_sponsored_capability(&capability_value()).expect("valid");
        for mode in [None, Some("off"), Some("on"), Some("agentic-pilot"), Some("foundation-typo")] {
            assert!(!supabase_foundation_capability_eligible(Some(&capability), mode));
        }
        assert!(supabase_foundation_capability_eligible(Some(&capability), Some("foundation-mac")));
        let mut linux_value = capability_value();
        linux_value["framework"] = json!("react-vite");
        linux_value["execution"]["surface"] = json!("desktop_linux");
        let linux = parse_sponsored_capability(&linux_value).expect("valid");
        assert!(!supabase_foundation_capability_eligible(Some(&linux), Some("foundation-mac")));
        assert!(supabase_foundation_capability_eligible(Some(&linux), Some("foundation-desktop")));
        let mut cli_value = linux_value;
        cli_value["execution"]["surface"] = json!("cli_wsl");
        let cli = parse_sponsored_capability(&cli_value).expect("valid");
        assert!(!supabase_foundation_capability_eligible(Some(&cli), Some("foundation-desktop")));
        assert!(supabase_foundation_capability_eligible(Some(&cli), Some("foundation-local")));
        let mut windows_value = capability_value();
        windows_value["execution"]["surface"] = json!("desktop_windows");
        let windows = parse_sponsored_capability(&windows_value).expect("valid");
        for mode in [
            None,
            Some("on"),
            Some("foundation-mac"),
            Some("foundation-desktop"),
            Some("foundation-backend-desktop"),
            Some("foundation-local"),
            Some("foundation-all"),
        ] {
            assert!(!supabase_foundation_capability_eligible(Some(&windows), mode));
            for framework in SUPABASE_FOUNDATION_RUNNABLE_FRAMEWORKS {
                assert!(!supabase_foundation_stack_eligible(
                    framework,
                    "desktop_windows",
                    mode
                ));
            }
        }
    }
}
