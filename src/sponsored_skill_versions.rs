//! How a skill's next version is numbered.
//! Ported from `common/src/ads/sponsored-skill-versions.ts`.

use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillBump {
    Patch,
    Minor,
    Major,
}

/// Key order is not meaning: a skill read back from jsonb has its keys reordered.
fn sorted_json_string(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(sorted_json_string).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let parts: Vec<String> = entries
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap_or_default(),
                        sorted_json_string(value)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Number(number) => {
            if let Some(float) = number.as_f64()
                && float.is_finite()
                && float.fract() == 0.0
                && number.as_i64().is_none()
                && number.as_u64().is_none()
            {
                return format!("{}", float as i64);
            }
            serde_json::to_string(number).unwrap_or_default()
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    let left = a.map(sorted_json_string).unwrap_or_else(|| "undefined".to_string());
    let right = b.map(sorted_json_string).unwrap_or_else(|| "undefined".to_string());
    left == right
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key)
}

fn steps(value: &Value) -> Vec<Value> {
    value
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn shape(value: &Value) -> Value {
    Value::Array(
        steps(value)
            .iter()
            .map(|step| {
                Value::Array(vec![
                    field(step, "id").cloned().unwrap_or(Value::Null),
                    field(step, "kind").cloned().unwrap_or(Value::Null),
                ])
            })
            .collect(),
    )
}

fn user_steps(value: &Value) -> Value {
    Value::Array(
        steps(value)
            .into_iter()
            .filter(|step| field(step, "kind").and_then(Value::as_str) == Some("user"))
            .collect(),
    )
}

/// A check without its label: what decides pass or fail.
fn check_logic(check: &Value) -> Value {
    match check.as_object() {
        Some(map) => {
            let mut clone = map.clone();
            clone.remove("label");
            Value::Object(clone)
        }
        None => check.clone(),
    }
}

fn checks(value: &Value) -> Vec<Value> {
    value
        .get("checks")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(check_logic).collect())
        .unwrap_or_default()
}

fn logic(value: &Value) -> Value {
    let preflight: Vec<Value> = value
        .get("preflight")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(check_logic).collect())
        .unwrap_or_default();
    let step_logic: Vec<Value> = steps(value)
        .iter()
        .map(|step| {
            Value::Array(vec![
                Value::Array(checks(step)),
                field(step, "maxAttempts").cloned().unwrap_or(Value::Null),
            ])
        })
        .collect();
    let mut map = Map::new();
    map.insert("preflight".to_string(), Value::Array(preflight));
    map.insert(
        "fit".to_string(),
        field(value, "fit").cloned().unwrap_or(Value::Null),
    );
    map.insert("steps".to_string(), Value::Array(step_logic));
    map.insert(
        "packages".to_string(),
        field(value, "packages").cloned().unwrap_or(Value::Null),
    );
    map.insert(
        "tools".to_string(),
        field(value, "tools").cloned().unwrap_or(Value::Null),
    );
    Value::Object(map)
}

/// The bump a change needs. Major: steps added, removed, reordered or
/// re-kinded, a user step or its credential changed, or what the user consents
/// to or needs changed. Minor: a check's logic, a check added or removed,
/// attempts, a package or tool. Patch: everything else.
pub fn required_skill_bump(current: &Value, next: &Value) -> SkillBump {
    let shape_same = same(Some(&shape(current)), Some(&shape(next)));
    let user_steps_same = same(Some(&user_steps(current)), Some(&user_steps(next)));
    let consent_same = same(field(current, "consent"), field(next, "consent"));
    let requirements_same =
        same(field(current, "requirements"), field(next, "requirements"));
    let desktop_same = same(field(current, "desktop"), field(next, "desktop"));
    if !shape_same || !user_steps_same || !consent_same || !requirements_same || !desktop_same {
        return SkillBump::Major;
    }
    if same(Some(&logic(current)), Some(&logic(next))) {
        SkillBump::Patch
    } else {
        SkillBump::Minor
    }
}

fn js_number(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value.is_infinite() {
        if value.is_sign_negative() {
            "-Infinity".to_string()
        } else {
            "Infinity".to_string()
        }
    } else if value.fract() == 0.0 && value.abs() < 9.0e15 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

fn parse_part(part: Option<&str>) -> f64 {
    match part {
        Some("") => 0.0,
        Some(text) => text.parse::<f64>().unwrap_or(f64::NAN),
        None => 0.0,
    }
}

pub fn bump_version(version: &str, bump: SkillBump) -> String {
    let core = version.split('-').next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    let major = parse_part(parts.first().copied());
    let minor = parse_part(parts.get(1).copied());
    let patch = parse_part(parts.get(2).copied());
    match bump {
        SkillBump::Major => format!("{}.0.0", js_number(major + 1.0)),
        SkillBump::Minor => format!("{}.{}.0", js_number(major), js_number(minor + 1.0)),
        SkillBump::Patch => format!(
            "{}.{}.{}",
            js_number(major),
            js_number(minor),
            js_number(patch + 1.0)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn skill() -> Value {
        json!({
            "id": "acme",
            "version": "1.2.3",
            "steps": [
                {
                    "id": "setup",
                    "kind": "agent",
                    "checks": [{"label": "Build passes", "kind": "command", "command": "npm test"}],
                    "maxAttempts": 3
                },
                {
                    "id": "login",
                    "kind": "user",
                    "checks": [],
                    "maxAttempts": 1
                }
            ],
            "consent": {"permissions": ["read", "write"]},
            "requirements": {"os": ["linux"]},
            "desktop": {"tools": true},
            "preflight": [{"label": "Node", "kind": "command", "command": "node -v"}],
            "fit": {"ecosystems": ["node"]},
            "packages": [{"name": "acme-sdk", "version": "1.0.0"}],
            "tools": ["node"]
        })
    }

    fn edit(base: &Value, path: &[&str], value: Value) -> Value {
        let mut next = base.clone();
        let mut current = &mut next;
        for key in &path[..path.len() - 1] {
            current = current.get_mut(*key).expect("object path");
        }
        current[*path.last().expect("last key")] = value;
        next
    }

    #[test]
    fn patch_for_label_or_wording_changes() {
        let current = skill();
        let next = edit(
            &current,
            &["steps", "0"],
            json!({
                "id": "setup",
                "kind": "agent",
                "checks": [{"label": "Tests pass", "kind": "command", "command": "npm test"}],
                "maxAttempts": 3
            }),
        );
        assert_eq!(required_skill_bump(&current, &next), SkillBump::Patch);
        let next = edit(&current, &["preflight", "0", "label"], json!("Node 20+"));
        assert_eq!(required_skill_bump(&current, &next), SkillBump::Patch);
        assert_eq!(required_skill_bump(&current, &current), SkillBump::Patch);
    }

    #[test]
    fn major_for_shape_user_consent_requirements_desktop_and_rekind() {
        let current = skill();
        assert_eq!(required_skill_bump(&skill(), &skill()), SkillBump::Patch);
        let reordered = edit(
            &current,
            &["steps"],
            json!([
                {"id": "login", "kind": "user", "checks": [], "maxAttempts": 1},
                {"id": "setup", "kind": "agent", "checks": [], "maxAttempts": 3}
            ]),
        );
        assert_eq!(required_skill_bump(&current, &reordered), SkillBump::Major);
        let rekinded = edit(&current, &["steps", "1", "kind"], json!("agent"));
        assert_eq!(required_skill_bump(&current, &rekinded), SkillBump::Major);
        let login_changed = edit(&current, &["steps", "1", "credential"], json!("env=ACME"));
        assert_eq!(required_skill_bump(&current, &login_changed), SkillBump::Major);
        let consent = edit(&current, &["consent"], json!({"permissions": ["read"]}));
        assert_eq!(required_skill_bump(&current, &consent), SkillBump::Major);
        let requirements = edit(&current, &["requirements", "os"], json!(["darwin"]));
        assert_eq!(required_skill_bump(&current, &requirements), SkillBump::Major);
        let desktop = edit(&current, &["desktop", "tools"], json!(false));
        assert_eq!(required_skill_bump(&current, &desktop), SkillBump::Major);
    }

    #[test]
    fn minor_for_check_logic_attempts_packages_and_tools() {
        let current = skill();
        let command = edit(&current, &["preflight", "0", "command"], json!("node -v && npm -v"));
        assert_eq!(required_skill_bump(&current, &command), SkillBump::Minor);
        let attempts = edit(&current, &["steps", "0", "maxAttempts"], json!(5));
        assert_eq!(required_skill_bump(&current, &attempts), SkillBump::Minor);
        let packages = edit(&current, &["packages", "0", "version"], json!("2.0.0"));
        assert_eq!(required_skill_bump(&current, &packages), SkillBump::Minor);
        let tools = edit(&current, &["tools"], json!(["node", "git"]));
        assert_eq!(required_skill_bump(&current, &tools), SkillBump::Minor);
    }

    #[test]
    fn bumps_versions() {
        assert_eq!(bump_version("1.2.3", SkillBump::Patch), "1.2.4");
        assert_eq!(bump_version("1.2.3", SkillBump::Minor), "1.3.0");
        assert_eq!(bump_version("1.2.3", SkillBump::Major), "2.0.0");
        assert_eq!(bump_version("1.2.3-rc.1", SkillBump::Patch), "1.2.4");
        assert_eq!(bump_version("2", SkillBump::Patch), "2.0.1");
    }
}
