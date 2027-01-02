//! Shipped sponsored skills registry.
//! Ported from `common/src/ads/sponsored-skills/registry.ts`.
//!
//! The public export has no private skill list, so the built-in registry is
//! empty and every lookup returns `None`. The same functions work on an
//! explicit skill slice for tests and for callers that bring their own list.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::Value;

use crate::sponsored_skill::{
    compare_sponsored_skill_versions, render_sponsored_skill_procedure, sha256_hex,
    sponsored_skill_key,
};

/// The public export's stand-in for the private shipped skill list.
pub const ALL_SPONSORED_SKILLS: &[Value] = &[];

fn skill_id(skill: &Value) -> &str {
    skill.get("id").and_then(Value::as_str).unwrap_or("")
}

fn skill_version(skill: &Value) -> &str {
    skill.get("version").and_then(Value::as_str).unwrap_or("")
}

/// Every shipped skill by `<id>@<version>`.
pub fn sponsored_skills() -> HashMap<String, Value> {
    sponsored_skills_in(ALL_SPONSORED_SKILLS)
}

pub fn sponsored_skills_in(skills: &[Value]) -> HashMap<String, Value> {
    skills
        .iter()
        .map(|skill| (sponsored_skill_key(skill), skill.clone()))
        .collect()
}

/// Every shipped version of one skill, oldest first.
pub fn sponsored_skill_versions(id: &str) -> Vec<Value> {
    sponsored_skill_versions_in(ALL_SPONSORED_SKILLS, id)
}

pub fn sponsored_skill_versions_in(skills: &[Value], id: &str) -> Vec<Value> {
    let mut versions: Vec<Value> = skills
        .iter()
        .filter(|skill| skill_id(skill) == id)
        .cloned()
        .collect();
    versions.sort_by(|a, b| {
        compare_sponsored_skill_versions(skill_version(a), skill_version(b)).cmp(&0)
    });
    versions
}

/// The newest shipped version of a skill, or `None` for an unknown id.
pub fn latest_sponsored_skill(id: &str) -> Option<Value> {
    sponsored_skill_versions(id).pop()
}

pub fn latest_sponsored_skill_in(skills: &[Value], id: &str) -> Option<Value> {
    sponsored_skill_versions_in(skills, id).pop()
}

/// A skill by `<id>` (latest) or `<id>@<version>` (exact).
pub fn resolve_sponsored_skill(reference: &str) -> Option<Value> {
    resolve_sponsored_skill_in(ALL_SPONSORED_SKILLS, reference)
}

pub fn resolve_sponsored_skill_in(skills: &[Value], reference: &str) -> Option<Value> {
    if reference.contains('@') {
        sponsored_skills_in(skills).get(reference).cloned()
    } else {
        latest_sponsored_skill_in(skills, reference)
    }
}

static BY_PROCEDURE_HASH: LazyLock<HashMap<String, Value>> =
    LazyLock::new(|| procedure_hash_index(ALL_SPONSORED_SKILLS));

fn procedure_hash_index(skills: &[Value]) -> HashMap<String, Value> {
    let mut index = HashMap::new();
    for skill in skills {
        let hash = sha256_hex(render_sponsored_skill_procedure(skill).trim());
        // `new Map(items)` keeps the last entry for a duplicate key.
        index.insert(hash, skill.clone());
    }
    index
}

fn normalize_procedure_hash(hash: &str) -> String {
    let lowered = hash.to_lowercase();
    lowered
        .strip_prefix("sha256:")
        .unwrap_or(&lowered)
        .to_string()
}

/// The skill version a stored procedure hash came from.
/// Takes raw hex or `sha256:`-tagged hex of the trimmed rendered text.
pub fn sponsored_skill_for_procedure_sha256(hash: Option<&str>) -> Option<Value> {
    sponsored_skill_for_procedure_sha256_in(ALL_SPONSORED_SKILLS, hash)
}

pub fn sponsored_skill_for_procedure_sha256_in(
    skills: &[Value],
    hash: Option<&str>,
) -> Option<Value> {
    let hash = hash?;
    if hash.is_empty() {
        return None;
    }
    if std::ptr::eq(skills, ALL_SPONSORED_SKILLS) {
        return BY_PROCEDURE_HASH
            .get(&normalize_procedure_hash(hash))
            .cloned();
    }
    procedure_hash_index(skills)
        .get(&normalize_procedure_hash(hash))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn skill(id: &str, version: &str) -> Value {
        json!({"id": id, "version": version, "advertiser": "acme", "goal": "signup"})
    }

    #[test]
    fn public_registry_is_empty() {
        assert!(sponsored_skills().is_empty());
        assert!(sponsored_skill_versions("acme").is_empty());
        assert!(latest_sponsored_skill("acme").is_none());
        assert!(resolve_sponsored_skill("acme@1.0.0").is_none());
        assert!(sponsored_skill_for_procedure_sha256(Some("abc")).is_none());
    }

    #[test]
    fn versions_sort_oldest_first_and_resolve() {
        let skills = vec![
            skill("acme", "1.10.0"),
            skill("acme", "1.2.0"),
            skill("other", "2.0.0"),
        ];
        let versions = sponsored_skill_versions_in(&skills, "acme");
        assert_eq!(versions.len(), 2);
        assert_eq!(skill_version(&versions[0]), "1.2.0");
        assert_eq!(skill_version(&versions[1]), "1.10.0");
        assert_eq!(
            skill_version(&latest_sponsored_skill_in(&skills, "acme").expect("latest")),
            "1.10.0"
        );
        assert_eq!(
            skill_version(&resolve_sponsored_skill_in(&skills, "acme@1.2.0").expect("exact")),
            "1.2.0"
        );
        assert!(resolve_sponsored_skill_in(&skills, "missing").is_none());
    }
}
