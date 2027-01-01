//! The evaluator for a sponsored skill's checks.
//! Ported from `common/src/ads/sponsored-skill-checks.ts`.
//!
//! Dependency-free: callers supply file access and command execution through
//! [`SponsoredSkillCheckContext`]. Nothing here asks a model.

use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use serde::Serialize;
use serde_json::Value;

use crate::sponsored_skill::sponsored_skill_glob;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SponsoredSkillCheckStatus {
    Pass,
    Fail,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredSkillCheckResult {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub label: String,
    pub status: SponsoredSkillCheckStatus,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredSkillCommandResult {
    pub exit_code: i64,
    pub output: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unavailable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredSkillScriptRun {
    Missing,
    Completed(SponsoredSkillCommandResult),
}

/// Worktree, sandbox and credential view for check evaluation.
pub trait SponsoredSkillCheckContext {
    fn files(&self) -> Vec<String>;
    fn changed_files(&self) -> Vec<String>;
    fn read_file(&self, path: &str) -> Option<String>;
    /// Outer None: no external pattern tester. Inner None: did not finish.
    fn test_pattern(&self, _pattern: &str, _flags: Option<&str>, _text: &str) -> Option<Option<bool>> {
        None
    }
    fn run_script(&self, script: &str, timeout_seconds: u64) -> SponsoredSkillScriptRun;
    fn run_command(&self, argv: &[String], timeout_seconds: u64) -> SponsoredSkillCommandResult;
    fn credential_provided(&self, env: &str) -> bool;
    fn user_confirmed(&self, check_id: &str) -> bool;
}

const DEFAULT_TIMEOUT_SECONDS: u64 = 120;
const OUTPUT_TAIL: usize = 600;

static PRIVILEGED_SECRET_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        Regex::new(r"(?i)SERVICE_ROLE_KEY").expect("secret pattern valid"),
        Regex::new(
            r"(?i)\b(?:NEXT_PUBLIC|VITE|EXPO_PUBLIC|PUBLIC)_[A-Z0-9_]*(?:SERVICE_ROLE|SECRET)",
        )
        .expect("secret pattern valid"),
        Regex::new(r"\bsb_secret_[A-Za-z0-9_-]{12,}").expect("secret pattern valid"),
        Regex::new(r"\bsk_live_[A-Za-z0-9]{12,}").expect("secret pattern valid"),
        Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----").expect("secret pattern valid"),
        Regex::new(r#"(?i)(?:service[_ -]?role|secret[_ -]?key)\s*[:=]\s*["'][^"']{12,}["']"#)
            .expect("secret pattern valid"),
    ]
    .into_iter()
    .collect()
});

static RUN_ARTIFACT_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [".freebuff-dev.log", ".freebuff/**", "**/*.tsbuildinfo"]
        .into_iter()
        .map(sponsored_skill_glob)
        .collect()
});

fn is_run_artifact(path: &str) -> bool {
    RUN_ARTIFACT_PATTERNS.iter().any(|re| re.is_match(path))
}

fn js_is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{000b}'
            | '\u{000c}'
            | '\r'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(js_is_whitespace)
}

fn tail(text: &str) -> String {
    let trimmed = js_trim(text);
    let units: Vec<u16> = trimmed.encode_utf16().collect();
    if units.len() > OUTPUT_TAIL {
        format!(
            "…{}",
            String::from_utf16_lossy(&units[units.len() - OUTPUT_TAIL..])
        )
    } else {
        trimmed.to_string()
    }
}

fn check_str<'a>(check: &'a Value, field: &str) -> &'a str {
    check.get(field).and_then(Value::as_str).unwrap_or("")
}

fn result(
    check: &Value,
    status: SponsoredSkillCheckStatus,
    detail: impl Into<String>,
) -> SponsoredSkillCheckResult {
    SponsoredSkillCheckResult {
        id: check_str(check, "id").to_string(),
        kind: check
            .get("kind")
            .and_then(Value::as_str)
            .map(str::to_string),
        label: check_str(check, "label").to_string(),
        status,
        detail: detail.into(),
    }
}

fn matching(ctx: &dyn SponsoredSkillCheckContext, glob: &str, changed_only: bool) -> Vec<String> {
    let re = sponsored_skill_glob(glob);
    let candidates = if changed_only {
        ctx.changed_files()
    } else {
        ctx.files()
    };
    let mut hits: Vec<String> = candidates
        .into_iter()
        .filter(|path| re.is_match(path))
        .collect();
    hits.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
    hits
}

fn package_declared(package_json: &str, name: &str) -> bool {
    let Ok(parsed) = serde_json::from_str::<Value>(package_json) else {
        return false;
    };
    let Some(record) = parsed.as_object() else {
        return false;
    };
    [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ]
    .iter()
    .any(|field| {
        record
            .get(*field)
            .and_then(Value::as_object)
            .is_some_and(|deps| deps.contains_key(name))
    })
}

fn env_key_declared(text: &str, key: &str) -> bool {
    let pattern = format!(r"^\s*(?:export\s+)?{key}\s*=");
    let Ok(re) = Regex::new(&pattern) else {
        return false;
    };
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .any(|line| re.is_match(line))
}

fn compile_pattern(pattern: &str, flags: Option<&str>) -> Option<Regex> {
    let mut builder = RegexBuilder::new(pattern);
    if let Some(flags) = flags {
        let mut seen = String::new();
        for flag in flags.chars() {
            if seen.contains(flag) {
                return None;
            }
            seen.push(flag);
            match flag {
                'i' => {
                    builder.case_insensitive(true);
                }
                'm' => {
                    builder.multi_line(true);
                }
                's' => {
                    builder.dot_matches_new_line(true);
                }
                _ => return None,
            }
        }
    }
    builder.build().ok()
}

fn timeout_seconds(check: &Value) -> u64 {
    check
        .get("timeoutSeconds")
        .and_then(Value::as_f64)
        .filter(|number| {
            number.is_finite() && number.fract() == 0.0 && *number >= 1.0
        })
        .map(|number| number as u64)
        .unwrap_or(DEFAULT_TIMEOUT_SECONDS)
}

/// Runs one check. A missing file or non-zero exit is a `fail` with a reason.
pub fn evaluate_sponsored_skill_check(
    check: &Value,
    ctx: &dyn SponsoredSkillCheckContext,
    skill: &Value,
) -> SponsoredSkillCheckResult {
    let kind = check_str(check, "kind");
    match kind {
        "file_exists" => {
            let path_glob = check_str(check, "path");
            let hits = matching(ctx, path_glob, false);
            match hits.first() {
                Some(first) => result(
                    check,
                    SponsoredSkillCheckStatus::Pass,
                    format!("found {first}"),
                ),
                None => result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    format!("no file matches {path_glob}"),
                ),
            }
        }
        "file_contains" => {
            let path_glob = check_str(check, "path");
            let changed_only = check
                .get("changedOnly")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let files = matching(ctx, path_glob, changed_only);
            let pattern = check_str(check, "pattern");
            let flags = check.get("flags").and_then(Value::as_str);
            let fallback = compile_pattern(pattern, flags);
            let matches = |path: &str| -> Option<bool> {
                let text = ctx.read_file(path).unwrap_or_default();
                match ctx.test_pattern(pattern, flags, &text) {
                    Some(result) => result,
                    None => Some(
                        fallback
                            .as_ref()
                            .is_some_and(|re| re.is_match(&text)),
                    ),
                }
            };
            let unfinished = |path: &str| {
                result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    format!("the pattern did not finish on {path}"),
                )
            };
            let scope = if changed_only { "changed file" } else { "file" };
            if check
                .get("absent")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                for path in &files {
                    let Some(matched) = matches(path) else {
                        return unfinished(path);
                    };
                    if matched {
                        return result(
                            check,
                            SponsoredSkillCheckStatus::Fail,
                            format!(
                                "{path} matches /{pattern}/, which must not appear"
                            ),
                        );
                    }
                }
                return result(
                    check,
                    SponsoredSkillCheckStatus::Pass,
                    format!("{} {scope}(s) checked", files.len()),
                );
            }
            if files.is_empty() {
                return result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    format!("no {scope} matches {path_glob}"),
                );
            }
            for path in &files {
                let Some(matched) = matches(path) else {
                    return unfinished(path);
                };
                if matched {
                    return result(
                        check,
                        SponsoredSkillCheckStatus::Pass,
                        format!("{path} matches"),
                    );
                }
            }
            result(
                check,
                SponsoredSkillCheckStatus::Fail,
                format!("no {scope} matching {path_glob} contains /{pattern}/"),
            )
        }
        "package_declared" => {
            let name = check_str(check, "name");
            let Some(package_json) = ctx.read_file("package.json") else {
                return result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    "package.json is missing",
                );
            };
            if package_declared(&package_json, name) {
                result(
                    check,
                    SponsoredSkillCheckStatus::Pass,
                    format!("package.json declares {name}"),
                )
            } else {
                result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    format!("package.json does not declare {name}"),
                )
            }
        }
        "npm_version_floor" => {
            let path_glob = check_str(check, "path");
            let files: Vec<String> = matching(ctx, path_glob, false)
                .into_iter()
                .filter(|path| !path.split(['\\', '/']).any(|part| part == "node_modules"))
                .collect();
            if let Some(versions) = check.get("versions").and_then(Value::as_object) {
                for path in &files {
                    let Some(text) = ctx.read_file(path) else {
                        continue;
                    };
                    let parsed = crate::sponsored_skill_fit_format::parse_package_json_dependencies(
                        &text,
                        crate::sponsored_skill_fit_format::MAX_DEPENDENCY_NAME_CHARS,
                    );
                    for (name, minimum_value) in versions {
                        let minimum = minimum_value.as_str().unwrap_or("");
                        let floor =
                            crate::sponsored_skill_fit_format::sponsored_fit_floor(minimum);
                        if !floor.is_finite() || floor.fract() != 0.0 || floor <= 0.0 {
                            continue;
                        }
                        if let Some(major) = parsed.majors.get(name)
                            && (*major as f64) < floor
                        {
                            return result(
                                check,
                                SponsoredSkillCheckStatus::Fail,
                                format!("{path} pins {name} below {minimum}"),
                            );
                        }
                    }
                }
            }
            result(
                check,
                SponsoredSkillCheckStatus::Pass,
                format!("{} file(s) checked", files.len()),
            )
        }
        "env_key_declared" => {
            let path_glob = check_str(check, "path");
            let key = check_str(check, "key");
            for path in matching(ctx, path_glob, false) {
                let text = ctx.read_file(&path).unwrap_or_default();
                if env_key_declared(&text, key) {
                    return result(
                        check,
                        SponsoredSkillCheckStatus::Pass,
                        format!("{path} declares {key}"),
                    );
                }
            }
            result(
                check,
                SponsoredSkillCheckStatus::Fail,
                format!("no file matching {path_glob} declares {key}="),
            )
        }
        "credential_provided" => {
            let env_key = check_str(check, "envKey");
            if ctx.credential_provided(env_key) {
                result(
                    check,
                    SponsoredSkillCheckStatus::Pass,
                    format!("{env_key} was provided"),
                )
            } else {
                result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    format!("{env_key} was not provided"),
                )
            }
        }
        "user_confirmed" => {
            if ctx.user_confirmed(check_str(check, "id")) {
                result(
                    check,
                    SponsoredSkillCheckStatus::Pass,
                    "the user confirmed it",
                )
            } else {
                result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    "the user has not confirmed it",
                )
            }
        }
        "script_passes" => {
            let script = check_str(check, "script");
            let timeout = timeout_seconds(check);
            match ctx.run_script(script, timeout) {
                SponsoredSkillScriptRun::Missing => {
                    let when_missing = check
                        .get("whenMissing")
                        .and_then(Value::as_str)
                        .unwrap_or("skip");
                    let detail = format!("package.json has no {script} script");
                    if when_missing == "skip" {
                        result(check, SponsoredSkillCheckStatus::Skipped, detail)
                    } else {
                        result(check, SponsoredSkillCheckStatus::Fail, detail)
                    }
                }
                SponsoredSkillScriptRun::Completed(out) => {
                    if out.unavailable {
                        result(
                            check,
                            SponsoredSkillCheckStatus::Fail,
                            format!("could not run {script}: {}", tail(&out.output)),
                        )
                    } else if out.exit_code == 0 {
                        result(
                            check,
                            SponsoredSkillCheckStatus::Pass,
                            format!("{script} exited 0"),
                        )
                    } else {
                        result(
                            check,
                            SponsoredSkillCheckStatus::Fail,
                            format!(
                                "{script} exited {}: {}",
                                out.exit_code,
                                tail(&out.output)
                            ),
                        )
                    }
                }
            }
        }
        "command_succeeds" => {
            let original: Vec<String> = check
                .get("argv")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let head = original.first().cloned().unwrap_or_default();
            let rest = if original.is_empty() {
                Vec::new()
            } else {
                original[1..].to_vec()
            };
            let tool = skill
                .get("tools")
                .and_then(Value::as_array)
                .and_then(|tools| {
                    tools.iter().find(|tool| {
                        tool.get("name").and_then(Value::as_str) == Some(head.as_str())
                    })
                });
            let argv = match tool {
                Some(tool) if tool.get("source").and_then(Value::as_str) == Some("npm") => {
                    let package = tool.get("package").and_then(Value::as_str).unwrap_or("");
                    let version = tool.get("version").and_then(Value::as_str).unwrap_or("");
                    let mut full = vec![
                        "npx".to_string(),
                        "--yes".to_string(),
                        format!("{package}@{version}"),
                    ];
                    full.extend(rest);
                    full
                }
                _ => original.clone(),
            };
            let out = ctx.run_command(&argv, timeout_seconds(check));
            let shown = original.join(" ");
            if out.unavailable {
                result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    format!("could not run {shown}: {}", tail(&out.output)),
                )
            } else if out.exit_code == 0 {
                result(
                    check,
                    SponsoredSkillCheckStatus::Pass,
                    format!("{shown} exited 0"),
                )
            } else {
                result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    format!(
                        "{shown} exited {}: {}",
                        out.exit_code,
                        tail(&out.output)
                    ),
                )
            }
        }
        "no_privileged_secrets" => {
            let patterns: Vec<Regex> = check
                .get("paths")
                .and_then(Value::as_array)
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(Value::as_str)
                        .map(sponsored_skill_glob)
                        .collect()
                })
                .unwrap_or_default();
            let files: Vec<String> = ctx
                .changed_files()
                .into_iter()
                .filter(|path| patterns.iter().any(|re| re.is_match(path)))
                .collect();
            for path in &files {
                let text = ctx.read_file(path).unwrap_or_default();
                if PRIVILEGED_SECRET_PATTERNS
                    .iter()
                    .any(|pattern| pattern.is_match(&text))
                {
                    return result(
                        check,
                        SponsoredSkillCheckStatus::Fail,
                        format!("{path} names or contains a privileged key"),
                    );
                }
            }
            result(
                check,
                SponsoredSkillCheckStatus::Pass,
                format!("{} changed file(s) are clean", files.len()),
            )
        }
        "changes_within" => {
            let patterns: Vec<Regex> = check
                .get("paths")
                .and_then(Value::as_array)
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(Value::as_str)
                        .map(sponsored_skill_glob)
                        .collect()
                })
                .unwrap_or_default();
            let outside: Vec<String> = ctx
                .changed_files()
                .into_iter()
                .filter(|path| {
                    !is_run_artifact(path) && !patterns.iter().any(|re| re.is_match(path))
                })
                .collect();
            if outside.is_empty() {
                result(
                    check,
                    SponsoredSkillCheckStatus::Pass,
                    "every change is in scope",
                )
            } else {
                let listed: Vec<&str> = outside.iter().take(5).map(String::as_str).collect();
                result(
                    check,
                    SponsoredSkillCheckStatus::Fail,
                    format!(
                        "changed outside the skill's scope: {}",
                        listed.join(", ")
                    ),
                )
            }
        }
        _ => result(
            check,
            SponsoredSkillCheckStatus::Fail,
            format!("unknown check kind {kind}"),
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredSkillChecksOutcome {
    pub passed: bool,
    pub results: Vec<SponsoredSkillCheckResult>,
}

/// Runs checks in order; the step passes when none fails.
pub fn evaluate_sponsored_skill_checks(
    checks: &[Value],
    ctx: &dyn SponsoredSkillCheckContext,
    skill: &Value,
) -> SponsoredSkillChecksOutcome {
    let results: Vec<SponsoredSkillCheckResult> = checks
        .iter()
        .map(|check| evaluate_sponsored_skill_check(check, ctx, skill))
        .collect();
    let passed = results
        .iter()
        .all(|result| result.status != SponsoredSkillCheckStatus::Fail);
    SponsoredSkillChecksOutcome { passed, results }
}

/// The retry prompt handed to the agent after a failed check.
pub fn sponsored_skill_check_feedback(results: &[SponsoredSkillCheckResult]) -> String {
    let mut lines = vec![
        "These checks failed. Fix the cause, then stop; the checks run again.".to_string(),
    ];
    for result in results
        .iter()
        .filter(|result| result.status == SponsoredSkillCheckStatus::Fail)
    {
        lines.push(format!("- {}: {}", result.label, result.detail));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct MockContext {
        files: Vec<String>,
        changed: Vec<String>,
        contents: std::collections::HashMap<String, String>,
        credential: bool,
        confirmed: bool,
    }

    impl SponsoredSkillCheckContext for MockContext {
        fn files(&self) -> Vec<String> {
            self.files.clone()
        }
        fn changed_files(&self) -> Vec<String> {
            self.changed.clone()
        }
        fn read_file(&self, path: &str) -> Option<String> {
            self.contents.get(path).cloned()
        }
        fn run_script(&self, script: &str, _timeout_seconds: u64) -> SponsoredSkillScriptRun {
            if script == "missing" {
                SponsoredSkillScriptRun::Missing
            } else {
                SponsoredSkillScriptRun::Completed(SponsoredSkillCommandResult {
                    exit_code: if script == "test" { 1 } else { 0 },
                    output: "out".to_string(),
                    unavailable: false,
                })
            }
        }
        fn run_command(
            &self,
            argv: &[String],
            _timeout_seconds: u64,
        ) -> SponsoredSkillCommandResult {
            SponsoredSkillCommandResult {
                exit_code: if argv.first().map(String::as_str) == Some("fail") {
                    1
                } else {
                    0
                },
                output: "done".to_string(),
                unavailable: false,
            }
        }
        fn credential_provided(&self, env: &str) -> bool {
            self.credential && env == "ACME_KEY"
        }
        fn user_confirmed(&self, _check_id: &str) -> bool {
            self.confirmed
        }
    }

    fn context() -> MockContext {
        let mut contents = std::collections::HashMap::new();
        contents.insert(
            "package.json".to_string(),
            r#"{"dependencies":{"acme":"^1.2.0"},"scripts":{"lint":"eslint"}}"#.to_string(),
        );
        contents.insert("src/app.ts".to_string(), "import acme".to_string());
        contents.insert(".env.example".to_string(), "ACME_KEY=\n".to_string());
        MockContext {
            files: vec![
                "package.json".to_string(),
                "src/app.ts".to_string(),
                ".env.example".to_string(),
            ],
            changed: vec!["src/app.ts".to_string()],
            contents,
            credential: true,
            confirmed: true,
        }
    }

    #[test]
    fn evaluates_file_package_and_secret_checks() {
        let ctx = context();
        let skill = json!({ "tools": [] });
        let check = |value: Value| evaluate_sponsored_skill_check(&value, &ctx, &skill);
        assert_eq!(
            check(json!({
                "id": "exists", "label": "exists", "kind": "file_exists", "path": "src/*.ts"
            }))
            .status,
            SponsoredSkillCheckStatus::Pass
        );
        assert_eq!(
            check(json!({
                "id": "contains", "label": "contains", "kind": "file_contains",
                "path": "src/**/*.ts", "pattern": "acme"
            }))
            .status,
            SponsoredSkillCheckStatus::Pass
        );
        assert_eq!(
            check(json!({
                "id": "pkg", "label": "pkg", "kind": "package_declared", "name": "acme"
            }))
            .status,
            SponsoredSkillCheckStatus::Pass
        );
        assert_eq!(
            check(json!({
                "id": "env", "label": "env", "kind": "env_key_declared",
                "path": ".env.example", "key": "ACME_KEY"
            }))
            .status,
            SponsoredSkillCheckStatus::Pass
        );
        assert_eq!(
            check(json!({
                "id": "secrets", "label": "secrets", "kind": "no_privileged_secrets",
                "paths": ["src/**"]
            }))
            .status,
            SponsoredSkillCheckStatus::Pass
        );
    }

    #[test]
    fn script_missing_and_command_results() {
        let ctx = context();
        let skill = json!({
            "tools": [{ "name": "acme", "source": "npm", "package": "@acme/cli", "version": "1.0.0" }]
        });
        let skipped = evaluate_sponsored_skill_check(
            &json!({
                "id": "missing", "label": "missing", "kind": "script_passes", "script": "missing"
            }),
            &ctx,
            &skill,
        );
        assert_eq!(skipped.status, SponsoredSkillCheckStatus::Skipped);
        let failed = evaluate_sponsored_skill_check(
            &json!({
                "id": "test", "label": "test", "kind": "script_passes", "script": "test"
            }),
            &ctx,
            &skill,
        );
        assert_eq!(failed.status, SponsoredSkillCheckStatus::Fail);
        let feedback = sponsored_skill_check_feedback(&[failed.clone(), skipped]);
        assert!(feedback.contains("- test: test exited 1:"));
        let command = evaluate_sponsored_skill_check(
            &json!({
                "id": "cmd", "label": "cmd", "kind": "command_succeeds",
                "argv": ["acme", "run"]
            }),
            &ctx,
            &skill,
        );
        assert_eq!(command.status, SponsoredSkillCheckStatus::Pass);
    }

    #[test]
    fn changes_within_ignores_run_artifacts() {
        let mut ctx = context();
        ctx.changed = vec![
            "src/app.ts".to_string(),
            ".freebuff/log.txt".to_string(),
            "README.md".to_string(),
        ];
        let check = evaluate_sponsored_skill_check(
            &json!({
                "id": "scope", "label": "scope", "kind": "changes_within", "paths": ["src/**"]
            }),
            &ctx,
            &json!({}),
        );
        assert_eq!(check.status, SponsoredSkillCheckStatus::Fail);
        assert!(check.detail.contains("README.md"));
        assert!(!check.detail.contains(".freebuff/log.txt"));
    }
}
