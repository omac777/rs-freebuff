//! Skills are delivered by the server, not compiled into a client.
//! Ported from `common/src/ads/sponsored-skill-delivery.ts`.

use serde::Serialize;
use serde_json::Value;

use crate::release::encode_uri_component;
use crate::sponsored_skill::{
    parse_sponsored_skill, sponsored_skill_matches_procedure, sponsored_skill_sha256,
};

/// The server's skill read; the id and version follow as path segments.
pub const SPONSORED_SKILL_DELIVERY_PATH: &str = "/api/v1/ads/sponsored-skills";

/// `GET /api/v1/ads/sponsored-skills/{id}/{version}` on 200.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SponsoredSkillDeliveryResponse {
    pub skill: Value,
}

/// The optional field on both Accept responses (preview and funded).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SponsoredAcceptDeliveredSkill {
    /// Present only when it renders to exactly the response's `procedure`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill: Option<Value>,
}

/// The path (and query) that re-fetches one skill version.
pub fn sponsored_skill_delivery_path(id: &str, version: &str, sha256: Option<&str>) -> String {
    let path = format!(
        "{SPONSORED_SKILL_DELIVERY_PATH}/{}/{}",
        encode_uri_component(id),
        encode_uri_component(version)
    );
    match sha256.filter(|sha| !sha.is_empty()) {
        Some(sha) => format!("{path}?sha256={}", encode_uri_component(sha)),
        None => path,
    }
}

/// A delivered skill, kept only when it is valid and renders to exactly the
/// procedure the user consented to. Null otherwise: run the procedure as text.
pub fn delivered_sponsored_skill_for_procedure(
    value: &Value,
    procedure: Option<&str>,
) -> Option<Value> {
    if value.is_null() {
        return None;
    }
    let procedure = procedure.filter(|procedure| !procedure.is_empty())?;
    let skill = parse_sponsored_skill(value).ok()?;
    if sponsored_skill_matches_procedure(&skill, procedure) {
        Some(skill)
    } else {
        None
    }
}

/// A re-fetched skill, kept only when it is valid and is the version and hash
/// a run recorded at Accept. Null otherwise.
pub fn delivered_sponsored_skill_for_ref(
    value: &Value,
    id: &str,
    version: &str,
    sha256: &str,
) -> Option<Value> {
    if value.is_null() {
        return None;
    }
    let skill = parse_sponsored_skill(value).ok()?;
    if skill.get("id").and_then(Value::as_str) == Some(id)
        && skill.get("version").and_then(Value::as_str) == Some(version)
        && sponsored_skill_sha256(&skill) == sha256
    {
        Some(skill)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_delivery_paths() {
        assert_eq!(sponsored_skill_delivery_path("a b", "1.0.0", None), "/api/v1/ads/sponsored-skills/a%20b/1.0.0");
        assert_eq!(
            sponsored_skill_delivery_path("id", "1.0.0", Some("sha256:abc")),
            "/api/v1/ads/sponsored-skills/id/1.0.0?sha256=sha256%3Aabc"
        );
        assert_eq!(
            sponsored_skill_delivery_path("id", "1.0.0", Some("")),
            "/api/v1/ads/sponsored-skills/id/1.0.0"
        );
    }

    #[test]
    fn drops_null_and_invalid_skills() {
        assert_eq!(delivered_sponsored_skill_for_procedure(&Value::Null, Some("x")), None);
        assert_eq!(delivered_sponsored_skill_for_ref(&Value::Null, "id", "1.0.0", "sha"), None);
        let bad = serde_json::json!({ "id": "x" });
        assert_eq!(delivered_sponsored_skill_for_procedure(&bad, Some("x")), None);
    }
}
