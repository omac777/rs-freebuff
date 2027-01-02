//! The client's check of a sponsored RUN SPEC.
//! Ported from `common/src/ads/sponsored-run-spec-client.ts`.
//!
//! The spec arrives on the funded Accept as parsed JSON from the network, and
//! it decides the prompt, the skill the step driver walks and the only
//! packages the run may install. A client holds it to what the user consented
//! to before running anything from it, and again when it reads a stored copy
//! back for a resumed turn.

use serde_json::Value;

use crate::sponsored_declared_installs::{
    SponsoredDeclaredPackage, parse_sponsored_declared_packages,
};
use crate::sponsored_run_spec::{
    SPONSORED_RUN_SPEC_SLOTS, SPONSORED_RUN_SPEC_VERSION, SponsoredRunSpec,
    client_runs_sponsored_run_spec,
};
use crate::sponsored_skill::{
    parse_sponsored_skill, sha256_hex, sponsored_skill_directive, sponsored_skill_matches_procedure,
    sponsored_skill_sha256,
};

/// A template longer than this is not a prompt any server of ours built.
pub const SPONSORED_RUN_SPEC_TEMPLATE_MAX_CHARS: usize = 100_000;

#[derive(Debug, Clone, PartialEq)]
pub enum SponsoredRunSpecCheck {
    Ok(SponsoredRunSpec),
    Invalid(String),
}

impl SponsoredRunSpecCheck {
    pub fn ok(spec: SponsoredRunSpec) -> Self {
        Self::Ok(spec)
    }

    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok(_))
    }

    pub fn spec(&self) -> Option<&SponsoredRunSpec> {
        match self {
            Self::Ok(spec) => Some(spec),
            Self::Invalid(_) => None,
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Ok(_) => None,
            Self::Invalid(reason) => Some(reason),
        }
    }
}

/// A skill reference recorded at Accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredRunSkillRef {
    pub id: String,
    pub version: String,
    pub sha256: String,
}

fn refuse(reason: impl Into<String>) -> SponsoredRunSpecCheck {
    SponsoredRunSpecCheck::Invalid(reason.into())
}

fn package_key(pkg: &SponsoredDeclaredPackage) -> String {
    let key = serde_json::json!([
        pkg.ecosystem,
        pkg.name,
        pkg.version,
        pkg.dev == Some(true),
    ]);
    serde_json::to_string(&key).unwrap_or_default()
}

fn package_key_from_value(pkg: &Value) -> String {
    let ecosystem = pkg.get("ecosystem").cloned().unwrap_or(Value::Null);
    let name = pkg.get("name").cloned().unwrap_or(Value::Null);
    let version = pkg.get("version").cloned().unwrap_or(Value::Null);
    let dev = pkg.get("dev").and_then(Value::as_bool) == Some(true);
    let key = serde_json::json!([ecosystem, name, version, dev]);
    serde_json::to_string(&key).unwrap_or_default()
}

fn sort_js(mut keys: Vec<String>) -> Vec<String> {
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    keys
}

/// `JSON.stringify(value)` for a missing (`None`) or present JSON value.
fn json_stringify(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Number(number)) => {
            if let Some(integer) = number.as_i64() {
                return integer.to_string();
            }
            if let Some(integer) = number.as_u64() {
                return integer.to_string();
            }
            if let Some(float) = number.as_f64()
                && float.fract() == 0.0
                && float.is_finite()
                && float.abs() < 1e21
            {
                return format!("{float:.0}");
            }
            serde_json::to_string(&Value::Number(number.clone())).unwrap_or_default()
        }
        Some(value) => serde_json::to_string(value).unwrap_or_default(),
    }
}

/// The spec on a funded Accept, held to the procedure the user consented to
/// and the hash the grant pins.
pub fn check_sponsored_run_spec(
    value: &Value,
    expected_procedure: &str,
    expected_procedure_sha256: &str,
) -> SponsoredRunSpecCheck {
    let Some(raw) = value.as_object() else {
        return refuse("not an object");
    };
    if !client_runs_sponsored_run_spec(raw.get("v")) {
        return refuse(format!(
            "unsupported version {}",
            json_stringify(raw.get("v"))
        ));
    }
    let procedure = raw.get("procedure").and_then(Value::as_str);
    if procedure != Some(expected_procedure) {
        return refuse("procedure differs from the accepted one");
    }
    let procedure = procedure.expect("matched expected procedure");
    let hash = sha256_hex(procedure);
    if raw.get("procedureSha256").and_then(Value::as_str) != Some(hash.as_str())
        || hash != expected_procedure_sha256
    {
        return refuse("procedureSha256 differs from the accepted procedure or grant");
    }
    let template = raw.get("promptTemplate").and_then(Value::as_str);
    let Some(template) = template.filter(|text| {
        !text.trim().is_empty() && text.encode_utf16().count() <= SPONSORED_RUN_SPEC_TEMPLATE_MAX_CHARS
    }) else {
        return refuse("promptTemplate is missing, empty or too long");
    };
    for slot in [SPONSORED_RUN_SPEC_SLOTS.task_context, SPONSORED_RUN_SPEC_SLOTS.credentials] {
        if !template.contains(slot) {
            return refuse(format!("promptTemplate is missing the slot {slot}"));
        }
    }
    let mut skill: Option<Value> = None;
    if raw.get("skill").is_some_and(|skill| !skill.is_null()) {
        let raw_skill = raw.get("skill").expect("checked present");
        let Ok(parsed) = parse_sponsored_skill(raw_skill) else {
            return refuse("skill is not a valid skill");
        };
        if !sponsored_skill_matches_procedure(&parsed, procedure) {
            return refuse("skill does not render the accepted procedure");
        }
        skill = Some(parsed);
    } else if sponsored_skill_directive(Some(procedure)).is_some() {
        return refuse("procedure names a skill and the spec carries none");
    }
    let declared_value = raw.get("declaredPackages").cloned().unwrap_or(Value::Null);
    let declared_packages = match parse_sponsored_declared_packages(&declared_value) {
        Ok(packages) => packages,
        Err(error) => return refuse(format!("declaredPackages: {error}")),
    };
    let want = sort_js(
        skill
            .as_ref()
            .and_then(|skill| skill.get("packages"))
            .and_then(Value::as_array)
            .map(|packages| packages.iter().map(package_key_from_value).collect())
            .unwrap_or_default(),
    );
    let got = sort_js(declared_packages.iter().map(package_key).collect());
    if want != got {
        return refuse(if skill.is_some() {
            "declaredPackages differ from the skill's packages"
        } else {
            "declaredPackages must be empty without a skill"
        });
    }
    let declared_values = declared_packages
        .iter()
        .map(|package| serde_json::to_value(package).unwrap_or(Value::Null))
        .collect();
    SponsoredRunSpecCheck::Ok(SponsoredRunSpec {
        v: SPONSORED_RUN_SPEC_VERSION,
        procedure: procedure.to_string(),
        procedure_sha256: hash,
        skill,
        declared_packages: declared_values,
        prompt_template: template.to_string(),
    })
}

/// A spec kept with a run record, read back for a resumed turn: re-checked in
/// full against itself, then held to the procedure hash and skill reference
/// the run recorded at Accept.
pub fn stored_sponsored_run_spec(
    value: &Value,
    procedure_sha256: &str,
    skill_ref: Option<&SponsoredRunSkillRef>,
) -> SponsoredRunSpecCheck {
    let procedure = value
        .as_object()
        .and_then(|object| object.get("procedure"))
        .and_then(Value::as_str);
    let Some(procedure) = procedure else {
        return refuse("stored spec has no procedure");
    };
    let checked = check_sponsored_run_spec(value, procedure, procedure_sha256);
    let spec = match checked {
        SponsoredRunSpecCheck::Ok(spec) => spec,
        SponsoredRunSpecCheck::Invalid(reason) => return refuse(reason),
    };
    let skill = spec.skill.as_ref();
    let reference = skill_ref;
    if skill.is_none() != reference.is_none() {
        return refuse("stored spec's skill differs from the run's");
    }
    if let (Some(skill), Some(reference)) = (skill, reference) {
        let id = skill.get("id").and_then(Value::as_str);
        let version = skill.get("version").and_then(Value::as_str);
        if id != Some(reference.id.as_str())
            || version != Some(reference.version.as_str())
            || sponsored_skill_sha256(skill) != reference.sha256
        {
            return refuse("stored spec's skill differs from the run's");
        }
    }
    SponsoredRunSpecCheck::Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sponsored_run_spec::SPONSORED_RUN_SPEC_SLOTS;

    const PROCEDURE: &str = "Do the task";

    fn valid_spec() -> Value {
        let template = format!(
            "Do it\n{}\n{}",
            SPONSORED_RUN_SPEC_SLOTS.task_context, SPONSORED_RUN_SPEC_SLOTS.credentials
        );
        serde_json::json!({
            "v": 1,
            "procedure": PROCEDURE,
            "procedureSha256": sha256_hex(PROCEDURE),
            "skill": null,
            "declaredPackages": [],
            "promptTemplate": template,
        })
    }

    #[test]
    fn accepts_a_valid_free_text_spec() {
        let check = check_sponsored_run_spec(&valid_spec(), PROCEDURE, &sha256_hex(PROCEDURE));
        let spec = check.spec().expect("valid spec");
        assert_eq!(spec.procedure, PROCEDURE);
        assert!(spec.skill.is_none());
        assert!(spec.declared_packages.is_empty());
    }

    #[test]
    fn refuses_mismatches() {
        let mut not_object = serde_json::json!([]);
        assert_eq!(
            check_sponsored_run_spec(&not_object, PROCEDURE, &sha256_hex(PROCEDURE)).reason(),
            Some("not an object")
        );
        not_object = valid_spec();
        not_object["v"] = serde_json::json!(2);
        assert_eq!(
            check_sponsored_run_spec(&not_object, PROCEDURE, &sha256_hex(PROCEDURE)).reason(),
            Some("unsupported version 2")
        );
        let mut wrong_procedure = valid_spec();
        wrong_procedure["procedure"] = serde_json::json!("Other");
        assert_eq!(
            check_sponsored_run_spec(&wrong_procedure, PROCEDURE, &sha256_hex(PROCEDURE)).reason(),
            Some("procedure differs from the accepted one")
        );
        let mut missing_slot = valid_spec();
        missing_slot["promptTemplate"] = serde_json::json!("only text");
        assert!(
            check_sponsored_run_spec(&missing_slot, PROCEDURE, &sha256_hex(PROCEDURE))
                .reason()
                .is_some_and(|reason| reason.starts_with("promptTemplate is missing the slot"))
        );
        let mut packages = valid_spec();
        packages["declaredPackages"] = serde_json::json!([{
            "ecosystem": "npm",
            "name": "left-pad",
            "version": "1.3.0",
        }]);
        assert_eq!(
            check_sponsored_run_spec(&packages, PROCEDURE, &sha256_hex(PROCEDURE)).reason(),
            Some("declaredPackages must be empty without a skill")
        );
    }

    #[test]
    fn stored_spec_checks_reference() {
        let value = valid_spec();
        let check = stored_sponsored_run_spec(&value, &sha256_hex(PROCEDURE), None);
        assert!(check.is_ok());
        assert_eq!(
            stored_sponsored_run_spec(&serde_json::json!({}), "sha", None).reason(),
            Some("stored spec has no procedure")
        );
        let reference = SponsoredRunSkillRef {
            id: "id".to_string(),
            version: "1.0.0".to_string(),
            sha256: "sha256:abc".to_string(),
        };
        assert_eq!(
            stored_sponsored_run_spec(&value, &sha256_hex(PROCEDURE), Some(&reference)).reason(),
            Some("stored spec's skill differs from the run's")
        );
    }
}
