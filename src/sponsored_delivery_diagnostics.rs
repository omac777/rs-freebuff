//! Delivery diagnostics for a sponsored offer request.
//! Ported from `common/src/ads/sponsored-delivery-diagnostics.ts`.
//!
//! Report client claims only. These fields never authorize delivery or
//! execution.

use serde::Serialize;
use serde_json::Value;

use crate::client_user_agent::client_user_agent_fields;
use crate::sponsored_capability::SponsoredCapability;
use crate::sponsored_cli_capability::CapabilityInspection;

pub const SPONSORED_DELIVERY_REPORTED_OS: [&str; 3] = ["macos", "windows", "linux"];

pub struct SponsoredDeliveryDiagnosticsInput<'a> {
    pub user_agent: Option<&'a str>,
    pub reported_os: Option<&'a str>,
    pub sponsored_capability: Option<&'a SponsoredCapability>,
    pub capability_inspection: Option<&'a CapabilityInspection>,
    pub has_legacy_capability: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredDeliveryClientDiagnostics {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_ua_product: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_ua_version: Option<String>,
    pub client_os: &'static str,
    pub execution_surface: String,
    pub capability_contract: &'static str,
    pub capability_inspection: &'static str,
}

fn reported_os(reported_os: Option<&str>) -> &'static str {
    let reported_os = reported_os.unwrap_or("");
    SPONSORED_DELIVERY_REPORTED_OS
        .iter()
        .copied()
        .find(|known| *known == reported_os)
        .unwrap_or("not_reported")
}

pub fn sponsored_delivery_client_diagnostics(
    input: &SponsoredDeliveryDiagnosticsInput<'_>,
) -> SponsoredDeliveryClientDiagnostics {
    let client = client_user_agent_fields(input.user_agent);
    let os = reported_os(input.reported_os);
    let product = client
        .get("client_ua_product")
        .and_then(Value::as_str)
        .map(str::to_string);
    let inferred_surface = if os != "not_reported" {
        match product.as_deref() {
            Some("freebuff-desktop") => format!("desktop_{os}"),
            Some("freebuff-cli") => format!("cli_{os}"),
            _ => "not_reported".to_string(),
        }
    } else {
        "not_reported".to_string()
    };
    let execution_surface = input
        .sponsored_capability
        .map(|capability| capability.execution.surface.clone())
        .unwrap_or(inferred_surface);
    let capability_contract = if input.sponsored_capability.is_some() {
        "v2"
    } else if input.capability_inspection.is_some() {
        "v2_inspection_only"
    } else if input.has_legacy_capability {
        "v1"
    } else {
        "not_reported"
    };
    let capability_inspection = match input.capability_inspection {
        Some(CapabilityInspection::Available) => "available",
        Some(CapabilityInspection::Unavailable { .. }) => "unavailable",
        None => "not_reported",
    };
    SponsoredDeliveryClientDiagnostics {
        client_ua_product: product,
        client_ua_version: client
            .get("client_ua_version")
            .and_then(Value::as_str)
            .map(str::to_string),
        client_os: os,
        execution_surface,
        capability_contract,
        capability_inspection,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_capability_keeps_windows_surface_from_user_agent() {
        let inspection = CapabilityInspection::Unavailable {
            reason: "windows_no_containment",
        };
        let result = sponsored_delivery_client_diagnostics(&SponsoredDeliveryDiagnosticsInput {
            user_agent: Some("Freebuff-Desktop/0.0.113"),
            reported_os: Some("windows"),
            sponsored_capability: None,
            capability_inspection: Some(&inspection),
            has_legacy_capability: true,
        });
        assert_eq!(result.execution_surface, "desktop_windows");
        assert_eq!(result.client_os, "windows");
        assert_eq!(result.client_ua_version.as_deref(), Some("0.0.113"));
        assert_eq!(result.capability_contract, "v2_inspection_only");
        assert_eq!(result.capability_inspection, "unavailable");
    }

    #[test]
    fn separates_old_evidence_from_missing_report() {
        for version in ["0.0.112", "0.0.113"] {
            let user_agent = format!("Freebuff-Desktop/{version}");
            let result = sponsored_delivery_client_diagnostics(&SponsoredDeliveryDiagnosticsInput {
                user_agent: Some(&user_agent),
                reported_os: Some("macos"),
                sponsored_capability: None,
                capability_inspection: None,
                has_legacy_capability: true,
            });
            assert_eq!(result.execution_surface, "desktop_macos");
            assert_eq!(result.client_ua_version.as_deref(), Some(version));
            assert_eq!(result.capability_contract, "v1");
            assert_eq!(result.capability_inspection, "not_reported");
        }
    }

    #[test]
    fn missing_os_is_not_reported_and_private_text_is_dropped() {
        let no_os = sponsored_delivery_client_diagnostics(&SponsoredDeliveryDiagnosticsInput {
            user_agent: Some("Freebuff-Desktop/0.0.113"),
            reported_os: None,
            sponsored_capability: None,
            capability_inspection: None,
            has_legacy_capability: true,
        });
        assert_eq!(no_os.execution_surface, "not_reported");

        let result = sponsored_delivery_client_diagnostics(&SponsoredDeliveryDiagnosticsInput {
            user_agent: Some("Freebuff-Desktop/0.0.113 (private@example.com /private/project)"),
            reported_os: Some("/private/project"),
            sponsored_capability: None,
            capability_inspection: None,
            has_legacy_capability: false,
        });
        assert_eq!(result.client_ua_version.as_deref(), Some("0.0.113"));
        assert_eq!(result.client_os, "not_reported");
        let serialized = serde_json::to_string(&result).expect("serializes");
        assert!(!serialized.contains("private"));
    }
}
