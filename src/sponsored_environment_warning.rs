//! Soft environment warning for an agentic offer (COD-829).
//! Ported from `common/src/ads/sponsored-environment-warning.ts`.

use serde::Serialize;
use serde_json::Value;

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// Runtimes a sponsored run can execute, as seen inside the sandbox.
/// Shared with the sponsored capability wire schema.
pub const SPONSORED_RUNTIMES: [&str; 4] = ["node", "npx", "bun", "python"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredRuntime {
    Node,
    Npx,
    Bun,
    Python,
}

impl SponsoredRuntime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Npx => "npx",
            Self::Bun => "bun",
            Self::Python => "python",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "node" => Some(Self::Node),
            "npx" => Some(Self::Npx),
            "bun" => Some(Self::Bun),
            "python" => Some(Self::Python),
            _ => None,
        }
    }
}

pub const SPONSORED_ENVIRONMENT_WARNING_REASONS: [&str; 2] = ["os", "runtime"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredEnvironmentWarningReason {
    Os,
    Runtime,
}

impl SponsoredEnvironmentWarningReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Os => "os",
            Self::Runtime => "runtime",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "os" => Some(Self::Os),
            "runtime" => Some(Self::Runtime),
            _ => None,
        }
    }
}

/// Server-written warning carried on the agentic offer response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredEnvironmentWarning {
    pub reasons: Vec<SponsoredEnvironmentWarningReason>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_runtimes: Option<Vec<SponsoredRuntime>>,
}

pub fn parse_sponsored_environment_warning(
    value: &Value,
) -> Option<SponsoredEnvironmentWarning> {
    let map = value.as_object()?;
    let reasons_value = map.get("reasons")?.as_array()?;
    if reasons_value.is_empty() {
        return None;
    }
    let reasons: Vec<SponsoredEnvironmentWarningReason> = reasons_value
        .iter()
        .map(|item| SponsoredEnvironmentWarningReason::parse(item.as_str()?))
        .collect::<Option<_>>()?;
    let message = map.get("message")?.as_str()?;
    let len = js_len(message);
    if !(1..=200).contains(&len) {
        return None;
    }
    let missing_runtimes = match map.get("missingRuntimes") {
        None => None,
        Some(value) => {
            let items = value.as_array()?;
            let runtimes: Vec<SponsoredRuntime> = items
                .iter()
                .map(|item| SponsoredRuntime::parse(item.as_str()?))
                .collect::<Option<_>>()?;
            Some(runtimes)
        }
    };
    Some(SponsoredEnvironmentWarning {
        reasons,
        message: message.to_string(),
        missing_runtimes,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredEnvironmentOs {
    Macos,
    Windows,
    Linux,
}

impl SponsoredEnvironmentOs {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Windows => "windows",
            Self::Linux => "linux",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "macos" => Some(Self::Macos),
            "windows" => Some(Self::Windows),
            "linux" => Some(Self::Linux),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Macos => "macOS",
            Self::Windows => "Windows",
            Self::Linux => "Linux",
        }
    }
}

impl SponsoredRuntime {
    pub fn label(self) -> &'static str {
        match self {
            Self::Node => "Node.js",
            Self::Npx => "npx",
            Self::Bun => "Bun",
            Self::Python => "Python",
        }
    }
}

fn listed(items: &[String]) -> String {
    if items.len() <= 1 {
        return items.join("");
    }
    let (last, rest) = items.split_last().expect("non-empty list");
    format!("{} and {}", rest.join(", "), last)
}

pub struct SponsoredEnvironmentWarningInput<'a> {
    pub supported_os: Option<&'a [SponsoredEnvironmentOs]>,
    pub required_runtimes: Option<&'a [SponsoredRuntime]>,
    pub reported_os: Option<SponsoredEnvironmentOs>,
    pub available_runtimes: Option<&'a [SponsoredRuntime]>,
}

/// The warning for one machine against one campaign's declarations, or None.
/// Only a known mismatch warns: an unknown OS or a client that reported no
/// runtime list says nothing.
pub fn sponsored_environment_warning(
    input: &SponsoredEnvironmentWarningInput<'_>,
) -> Option<SponsoredEnvironmentWarning> {
    let mut reasons: Vec<SponsoredEnvironmentWarningReason> = Vec::new();
    let mut clauses: Vec<String> = Vec::new();
    if let Some(supported) = input.supported_os
        && !supported.is_empty()
        && let Some(os) = input.reported_os
        && !supported.contains(&os)
    {
        reasons.push(SponsoredEnvironmentWarningReason::Os);
        let labels: Vec<String> = supported
            .iter()
            .map(|item| item.label().to_string())
            .collect();
        clauses.push(format!(
            "built for {}, not {}",
            listed(&labels),
            os.label()
        ));
    }
    let missing_runtimes: Vec<SponsoredRuntime> = match (
        input.available_runtimes,
        input.required_runtimes,
    ) {
        (Some(available), Some(required)) => required
            .iter()
            .copied()
            .filter(|runtime| !available.contains(runtime))
            .collect(),
        _ => Vec::new(),
    };
    if !missing_runtimes.is_empty() {
        reasons.push(SponsoredEnvironmentWarningReason::Runtime);
        let labels: Vec<String> = missing_runtimes
            .iter()
            .map(|runtime| runtime.label().to_string())
            .collect();
        clauses.push(format!(
            "{} {} not found",
            listed(&labels),
            if missing_runtimes.len() == 1 {
                "was"
            } else {
                "were"
            }
        ));
    }
    if reasons.is_empty() {
        return None;
    }
    Some(SponsoredEnvironmentWarning {
        reasons,
        message: format!("May not work on your machine: {}.", clauses.join(", and ")),
        missing_runtimes: (!missing_runtimes.is_empty()).then_some(missing_runtimes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn no_known_mismatch_gives_no_warning() {
        assert!(sponsored_environment_warning(&SponsoredEnvironmentWarningInput {
            supported_os: None,
            required_runtimes: None,
            reported_os: Some(SponsoredEnvironmentOs::Linux),
            available_runtimes: None,
        })
        .is_none());
        assert!(sponsored_environment_warning(&SponsoredEnvironmentWarningInput {
            supported_os: Some(&[SponsoredEnvironmentOs::Linux]),
            required_runtimes: Some(&[SponsoredRuntime::Node]),
            reported_os: Some(SponsoredEnvironmentOs::Linux),
            available_runtimes: Some(&[SponsoredRuntime::Node]),
        })
        .is_none());
        assert!(sponsored_environment_warning(&SponsoredEnvironmentWarningInput {
            supported_os: Some(&[SponsoredEnvironmentOs::Linux]),
            required_runtimes: Some(&[SponsoredRuntime::Node]),
            reported_os: None,
            available_runtimes: None,
        })
        .is_none());
    }

    #[test]
    fn os_and_runtime_mismatch_messages() {
        let warning = sponsored_environment_warning(&SponsoredEnvironmentWarningInput {
            supported_os: Some(&[
                SponsoredEnvironmentOs::Macos,
                SponsoredEnvironmentOs::Linux,
            ]),
            required_runtimes: Some(&[
                SponsoredRuntime::Node,
                SponsoredRuntime::Python,
            ]),
            reported_os: Some(SponsoredEnvironmentOs::Windows),
            available_runtimes: Some(&[SponsoredRuntime::Node]),
        })
        .expect("mismatch warns");
        assert_eq!(
            warning.reasons,
            vec![
                SponsoredEnvironmentWarningReason::Os,
                SponsoredEnvironmentWarningReason::Runtime
            ]
        );
        assert_eq!(
            warning.message,
            "May not work on your machine: built for macOS and Linux, not Windows, and Python was not found."
        );
        assert_eq!(warning.missing_runtimes, Some(vec![SponsoredRuntime::Python]));

        let single = sponsored_environment_warning(&SponsoredEnvironmentWarningInput {
            supported_os: None,
            required_runtimes: Some(&[SponsoredRuntime::Node, SponsoredRuntime::Python]),
            reported_os: None,
            available_runtimes: Some(&[]),
        })
        .unwrap();
        assert_eq!(
            single.message,
            "May not work on your machine: Node.js and Python were not found."
        );
    }

    #[test]
    fn parses_server_warning() {
        let parsed = parse_sponsored_environment_warning(&json!({
            "reasons": ["os", "runtime"],
            "message": "May not work on your machine: built for macOS, not Linux.",
            "missingRuntimes": ["node", "python"]
        }))
        .unwrap();
        assert_eq!(parsed.reasons.len(), 2);
        assert_eq!(
            parsed.missing_runtimes,
            Some(vec![SponsoredRuntime::Node, SponsoredRuntime::Python])
        );
        assert!(parse_sponsored_environment_warning(&json!({
            "reasons": [],
            "message": "x"
        }))
        .is_none());
        assert!(parse_sponsored_environment_warning(&json!({
            "reasons": ["os"],
            "message": ""
        }))
        .is_none());
        assert!(parse_sponsored_environment_warning(&json!({
            "reasons": ["cpu"],
            "message": "x"
        }))
        .is_none());
    }
}
