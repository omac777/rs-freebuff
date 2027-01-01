//! The `install_package` tool's server half: resolve path, rules and wire shape.
//! Ported from `common/src/ads/sponsored-package-resolve.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::release::encode_uri_component;

/// Accept field value when the client has the `install_package` tool.
pub const SPONSORED_INSTALL_TOOL_VERSION: u32 = 1;

/// Whether an untrusted `installToolVersion` says the client has the tool.
pub fn client_has_sponsored_install_tool(value: Option<&Value>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if let Some(integer) = value.as_i64() {
        return integer >= 1;
    }
    if let Some(integer) = value.as_u64() {
        return integer >= 1;
    }
    value
        .as_f64()
        .is_some_and(|number| number.is_finite() && number.fract() == 0.0 && number >= 1.0)
}

pub fn sponsored_package_resolve_path(proposal_id: &str) -> String {
    format!(
        "/api/v1/ads/proposal/{}/packages/resolve",
        encode_uri_component(proposal_id)
    )
}

pub static SPONSORED_NPM_PACKAGE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:@[a-z0-9-~][a-z0-9-._~]*/)?[a-z0-9-~][a-z0-9-._~]*$")
        .expect("npm package name pattern")
});

pub static SPONSORED_NPM_EXACT_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-[0-9A-Za-z.-]+)?$")
        .expect("npm exact version pattern")
});

pub static PYPI_PACKAGE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[A-Za-z0-9]|[A-Za-z0-9][A-Za-z0-9._-]{0,98}[A-Za-z0-9])$")
        .expect("pypi package name pattern")
});

pub static PYPI_EXACT_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*))*(?:(?:a|b|rc)(?:0|[1-9][0-9]*))?(?:\.post(?:0|[1-9][0-9]*))?(?:\.dev(?:0|[1-9][0-9]*))?$",
    )
    .expect("pypi exact version pattern")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredPackageEcosystem {
    Npm,
    Pypi,
}

impl SponsoredPackageEcosystem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pypi => "pypi",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "npm" => Some(Self::Npm),
            "pypi" => Some(Self::Pypi),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredPackageResolveBody {
    pub run_token: String,
    pub ecosystem: SponsoredPackageEcosystem,
    pub name: String,
    pub version: Option<String>,
}

fn string_length(value: &str) -> usize {
    value.chars().count()
}

/// Validate the request body as the discriminated schema does.
pub fn parse_sponsored_package_resolve_body(value: &Value) -> Option<SponsoredPackageResolveBody> {
    let object = value.as_object()?;
    let run_token = object.get("runToken")?.as_str()?;
    let length = string_length(run_token);
    if !(1..=4096).contains(&length) {
        return None;
    }
    let ecosystem = SponsoredPackageEcosystem::parse(object.get("ecosystem")?.as_str()?)?;
    let name = object.get("name")?.as_str()?;
    let version = match object.get("version") {
        None => None,
        Some(value) => {
            let version = value.as_str()?;
            if string_length(version) > 64 {
                return None;
            }
            Some(version.to_string())
        }
    };
    match ecosystem {
        SponsoredPackageEcosystem::Npm => {
            if string_length(name) > 214 || !SPONSORED_NPM_PACKAGE_NAME.is_match(name) {
                return None;
            }
            if let Some(version) = &version
                && !SPONSORED_NPM_EXACT_VERSION.is_match(version)
            {
                return None;
            }
        }
        SponsoredPackageEcosystem::Pypi => {
            if string_length(name) > 100 || !PYPI_PACKAGE_NAME.is_match(name) {
                return None;
            }
            if let Some(version) = &version
                && !PYPI_EXACT_VERSION.is_match(version)
            {
                return None;
            }
        }
    }
    Some(SponsoredPackageResolveBody {
        run_token: run_token.to_string(),
        ecosystem,
        name: name.to_string(),
        version,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredPackageResolveResponse {
    Allowed {
        ecosystem: SponsoredPackageEcosystem,
        name: String,
        version: String,
        declared: bool,
        note: Option<String>,
    },
    Denied {
        reason: String,
    },
}

impl SponsoredPackageResolveResponse {
    pub fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        match object.get("allowed")?.as_bool()? {
            true => {
                let ecosystem =
                    SponsoredPackageEcosystem::parse(object.get("ecosystem")?.as_str()?)?;
                let name = object.get("name")?.as_str()?.to_string();
                let version = object.get("version")?.as_str()?.to_string();
                let declared = object.get("declared")?.as_bool()?;
                let note = match object.get("note") {
                    None => None,
                    Some(value) => Some(value.as_str()?.to_string()),
                };
                Some(Self::Allowed {
                    ecosystem,
                    name,
                    version,
                    declared,
                    note,
                })
            }
            false => Some(Self::Denied {
                reason: object.get("reason")?.as_str()?.to_string(),
            }),
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::Allowed {
                ecosystem,
                name,
                version,
                declared,
                note,
            } => {
                let mut object = serde_json::Map::new();
                object.insert("allowed".into(), json!(true));
                object.insert("ecosystem".into(), json!(ecosystem.as_str()));
                object.insert("name".into(), json!(name));
                object.insert("version".into(), json!(version));
                object.insert("declared".into(), json!(declared));
                if let Some(note) = note {
                    object.insert("note".into(), json!(note));
                }
                Value::Object(object)
            }
            Self::Denied { reason } => json!({"allowed": false, "reason": reason}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_schema_checks_ecosystem_fields() {
        let npm = json!({
            "runToken": "t",
            "ecosystem": "npm",
            "name": "@acme/sdk",
            "version": "1.2.3-beta.1"
        });
        assert!(parse_sponsored_package_resolve_body(&npm).is_some());
        let bad = json!({"runToken": "t", "ecosystem": "npm", "name": "Upper"});
        assert!(parse_sponsored_package_resolve_body(&bad).is_none());
        let pypi = json!({
            "runToken": "t",
            "ecosystem": "pypi",
            "name": "requests",
            "version": "2.32.3"
        });
        assert!(parse_sponsored_package_resolve_body(&pypi).is_some());
    }

    #[test]
    fn install_tool_version_accepts_positive_integers() {
        assert!(client_has_sponsored_install_tool(Some(&json!(1))));
        assert!(!client_has_sponsored_install_tool(Some(&json!(0))));
        assert!(!client_has_sponsored_install_tool(Some(&json!(1.5))));
        assert!(!client_has_sponsored_install_tool(Some(&json!("1"))));
        assert!(!client_has_sponsored_install_tool(None));
    }
}
