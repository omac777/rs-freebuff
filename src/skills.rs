//! Skill discovery and parsing, ported from `common/src/util/parse-skill.ts`,
//! `common/src/util/skills.ts`, `common/src/types/skill.ts`, and
//! `common/src/constants/skills.ts`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub const SKILLS_DIR_NAME: &str = "skills";
pub const SKILL_FILE_NAME: &str = "SKILL.md";
pub const SKILL_NAME_MAX_LENGTH: usize = 64;
pub const SKILL_DESCRIPTION_MAX_LENGTH: usize = 1024;

/// Validation regex: lowercase alphanumeric with single hyphen separators.
pub fn is_valid_skill_name(name: &str) -> bool {
    if name.is_empty() || name.chars().count() > SKILL_NAME_MAX_LENGTH {
        return false;
    }
    name.split('-').all(|segment| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkillDefinition {
    pub name: String,
    pub description: String,
    pub license: Option<String>,
    pub disable_model_invocation: Option<bool>,
    pub metadata: Option<Map<String, Value>>,
    /// Full SKILL.md content, including frontmatter.
    pub content: String,
    pub file_path: String,
}

pub type SkillsMap = BTreeMap<String, SkillDefinition>;

#[derive(Debug, Clone, PartialEq)]
pub struct SkillFrontmatter {
    pub name: String,
    pub description: String,
    pub license: Option<String>,
    pub disable_model_invocation: Option<bool>,
    pub metadata: Option<Map<String, Value>>,
}

/// Parse YAML frontmatter between `---` markers at the very top.
fn parse_frontmatter(content: &str) -> Option<(Map<String, Value>, String)> {
    let without_bom = content.strip_prefix('\u{feff}').unwrap_or(content);
    let normalized = without_bom.replace("\r\n", "\n");
    let first_end = normalized.find('\n')?;
    let first_line = &normalized[..first_end];
    let rest = first_line.strip_prefix("---")?;
    if !rest.chars().all(|ch| ch == ' ' || ch == '\t') {
        return None;
    }
    let after_open = &normalized[first_end + 1..];
    let mut frontmatter_lines: Vec<&str> = Vec::new();
    let mut index = 0usize;
    loop {
        let (line, next) = match after_open[index..].find('\n') {
            Some(position) => (
                &after_open[index..index + position],
                index + position + 1,
            ),
            None => (&after_open[index..], after_open.len() + 1),
        };
        if let Some(rest) = line.strip_prefix("---")
            && rest.chars().all(|ch| ch == ' ' || ch == '\t')
        {
            let body = if next <= after_open.len() {
                let body = &after_open[next..];
                body.strip_prefix('\n').unwrap_or(body).to_string()
            } else {
                String::new()
            };
            let yaml = frontmatter_lines.join("\n");
            let value: Value = serde_yaml::from_str(&yaml).ok()?;
            let Value::Object(map) = value else {
                return None;
            };
            if map.is_empty() {
                return None;
            }
            return Some((map, body));
        }
        if next > after_open.len() {
            return None;
        }
        frontmatter_lines.push(line);
        index = next;
    }
}

fn parse_frontmatter_fields(map: &Map<String, Value>) -> Option<SkillFrontmatter> {
    let name = map.get("name")?.as_str()?.to_string();
    if name.is_empty()
        || name.chars().count() > SKILL_NAME_MAX_LENGTH
        || !is_valid_skill_name(&name)
    {
        return None;
    }
    let raw_description = map.get("description")?.as_str()?;
    if raw_description.is_empty() {
        return None;
    }
    let description: String = raw_description
        .chars()
        .take(SKILL_DESCRIPTION_MAX_LENGTH)
        .collect();
    let license = match map.get("license") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.clone()),
        Some(_) => return None,
    };
    let disable_model_invocation = match map.get("disable-model-invocation") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return None,
    };
    let metadata = match map.get("metadata") {
        None | Some(Value::Null) => None,
        Some(Value::Object(value)) => Some(value.clone()),
        Some(_) => return None,
    };
    Some(SkillFrontmatter {
        name,
        description,
        license,
        disable_model_invocation,
        metadata,
    })
}

fn create_skill_definition(
    frontmatter: SkillFrontmatter,
    content: &str,
    file_path: &str,
) -> SkillDefinition {
    SkillDefinition {
        name: frontmatter.name,
        description: frontmatter.description,
        license: frontmatter.license,
        disable_model_invocation: frontmatter.disable_model_invocation,
        metadata: frontmatter.metadata,
        content: content.to_string(),
        file_path: file_path.to_string(),
    }
}

/// Parse and validate one SKILL.md document without touching disk.
pub fn parse_skill_file_content(
    content: &str,
    directory_name: &str,
    file_path: &str,
) -> Option<SkillDefinition> {
    let (map, _body) = parse_frontmatter(content)?;
    let frontmatter = parse_frontmatter_fields(&map)?;
    if frontmatter.name != directory_name {
        return None;
    }
    Some(create_skill_definition(frontmatter, content, file_path))
}

#[derive(Debug, Clone, PartialEq)]
pub enum SkillDocumentError {
    Frontmatter,
    Name,
    Description,
}

/// Read one SKILL.md with no directory to hold its name to.
pub fn read_skill_document(
    content: &str,
    file_path: &str,
) -> Result<(SkillDefinition, String), SkillDocumentError> {
    let Some((map, body)) = parse_frontmatter(content) else {
        return Err(SkillDocumentError::Frontmatter);
    };
    if map.get("name").and_then(Value::as_str).is_none()
        || map
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.is_empty())
    {
        return Err(SkillDocumentError::Name);
    }
    let Some(frontmatter) = parse_frontmatter_fields(&map) else {
        return Err(SkillDocumentError::Description);
    };
    Ok((
        create_skill_definition(frontmatter, content, file_path),
        body,
    ))
}

pub fn is_skill_model_invocable(skill: &SkillDefinition) -> bool {
    skill.disable_model_invocation != Some(true)
}

/// Prefix the skill body with its base directory so relative paths work.
pub fn format_skill_content(skill: &SkillDefinition) -> String {
    let file_path = skill.file_path.replace('\\', "/");
    let base_directory = match file_path.rfind('/') {
        Some(index) => file_path[..=index].to_string(),
        None => "./".to_string(),
    };
    let quoted = serde_json::to_string(&base_directory).unwrap_or_else(|_| "\"./\"".to_string());
    format!(
        "Base directory for this skill: {quoted}\nResolve skill-relative paths (such as scripts/, references/, and assets/) against this directory, not the project's working directory.\n\n{}",
        skill.content
    )
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Format available skills as XML for inclusion in tool descriptions.
pub fn format_available_skills_xml(skills: &SkillsMap) -> String {
    let entries: Vec<&SkillDefinition> = skills
        .values()
        .filter(|skill| is_skill_model_invocable(skill))
        .collect();
    if entries.is_empty() {
        return String::new();
    }
    let entries_xml = entries
        .iter()
        .map(|skill| {
            format!(
                "  <skill>\n    <name>{}</name>\n    <description>{}</description>\n  </skill>",
                skill.name,
                escape_xml(&skill.description)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("<available_skills>\n{entries_xml}\n</available_skills>")
}

/// Resolve the skill directories in precedence order (later overrides earlier).
pub fn resolve_skills_dirs(
    cwd: &Path,
    skills_path: Option<&Path>,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    if let Some(skills_path) = skills_path {
        return vec![skills_path.to_path_buf()];
    }
    let mut dirs = Vec::new();
    if let Some(home_dir) = home_dir {
        dirs.push(home_dir.join(".claude").join(SKILLS_DIR_NAME));
        dirs.push(home_dir.join(".agents").join(SKILLS_DIR_NAME));
    }
    dirs.push(cwd.join(".claude").join(SKILLS_DIR_NAME));
    dirs.push(cwd.join(".agents").join(SKILLS_DIR_NAME));
    dirs
}

/// Discover `<skills_dir>/<skill-name>/SKILL.md` entries.
pub fn discover_skills_from_directory(skills_dir: &Path) -> SkillsMap {
    let mut skills = SkillsMap::new();
    let Ok(entries) = fs::read_dir(skills_dir) else {
        return skills;
    };
    for entry in entries.flatten() {
        let skill_dir = entry.path();
        if !skill_dir.is_dir() {
            continue;
        }
        let Some(directory_name) = skill_dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !is_valid_skill_name(directory_name) {
            continue;
        }
        let skill_file = skill_dir.join(SKILL_FILE_NAME);
        if !skill_file.is_file() {
            continue;
        }
        let Ok(content) = fs::read_to_string(&skill_file) else {
            continue;
        };
        let file_path = skill_file.to_string_lossy().to_string();
        if let Some(skill) = parse_skill_file_content(&content, directory_name, &file_path) {
            skills.insert(skill.name.clone(), skill);
        }
    }
    skills
}

/// Load project and optional home skills. Later directories win.
pub fn load_skills(
    cwd: &Path,
    skills_path: Option<&Path>,
    include_home_skills: bool,
) -> SkillsMap {
    let home = if include_home_skills {
        home_dir()
    } else {
        None
    };
    let dirs = resolve_skills_dirs(cwd, skills_path, home.as_deref());
    let mut skills = SkillsMap::new();
    for dir in dirs {
        for (name, skill) in discover_skills_from_directory(&dir) {
            skills.insert(name, skill);
        }
    }
    skills
}

/// Serialize a skill to the JSON shape held by `ProjectFileContext.skills`.
pub fn skill_to_context_value(skill: &SkillDefinition) -> Value {
    let mut map = Map::new();
    map.insert("name".to_string(), Value::String(skill.name.clone()));
    map.insert(
        "description".to_string(),
        Value::String(skill.description.clone()),
    );
    if let Some(license) = &skill.license {
        map.insert("license".to_string(), Value::String(license.clone()));
    }
    if let Some(disable) = skill.disable_model_invocation {
        map.insert("disableModelInvocation".to_string(), Value::Bool(disable));
    }
    if let Some(metadata) = &skill.metadata {
        map.insert("metadata".to_string(), Value::Object(metadata.clone()));
    }
    map.insert("content".to_string(), Value::String(skill.content.clone()));
    map.insert(
        "filePath".to_string(),
        Value::String(skill.file_path.clone()),
    );
    Value::Object(map)
}

/// Dynamically load a single skill from disk.
pub fn load_skill_from_disk(
    project_root: &Path,
    skill_name: &str,
    include_home_skills: bool,
) -> Option<SkillDefinition> {
    let mut skills_dirs: Vec<PathBuf> = vec![
        project_root.join(".agents").join(SKILLS_DIR_NAME),
        project_root.join(".claude").join(SKILLS_DIR_NAME),
    ];
    if include_home_skills
        && let Some(home) = home_dir()
    {
        skills_dirs.push(home.join(".agents").join(SKILLS_DIR_NAME));
        skills_dirs.push(home.join(".claude").join(SKILLS_DIR_NAME));
    }
    for skills_dir in skills_dirs {
        let skill_dir = skills_dir.join(skill_name);
        let metadata = match fs::metadata(&skill_dir) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !metadata.is_dir() {
            continue;
        }
        let skill_file = skill_dir.join(SKILL_FILE_NAME);
        let Ok(content) = fs::read_to_string(&skill_file) else {
            continue;
        };
        let file_path = skill_file.to_string_lossy().to_string();
        if let Some(skill) = parse_skill_file_content(&content, skill_name, &file_path) {
            return Some(skill);
        }
    }
    None
}

fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill_file(content: &str) -> String {
        content
            .replace("{name}", "my-skill")
            .replace("{path}", "src/SKILL.md")
    }

    #[test]
    fn valid_names_follow_the_rules() {
        assert!(is_valid_skill_name("git-release"));
        assert!(is_valid_skill_name("a1"));
        assert!(!is_valid_skill_name(""));
        assert!(!is_valid_skill_name("-bad"));
        assert!(!is_valid_skill_name("bad-"));
        assert!(!is_valid_skill_name("bad--name"));
        assert!(!is_valid_skill_name("Bad"));
        assert!(!is_valid_skill_name(&"a".repeat(65)));
    }

    #[test]
    fn parses_frontmatter_and_checks_directory_name() {
        let content = "---\nname: my-skill\ndescription: Does things\nlicense: MIT\n---\nBody here\n";
        let skill = parse_skill_file_content(content, "my-skill", "src/SKILL.md").unwrap();
        assert_eq!(skill.name, "my-skill");
        assert_eq!(skill.description, "Does things");
        assert_eq!(skill.license.as_deref(), Some("MIT"));
        assert_eq!(skill.content, content);
        assert!(parse_skill_file_content(content, "other", "src/SKILL.md").is_none());
    }

    #[test]
    fn rejects_bad_frontmatter() {
        assert!(parse_skill_file_content("no frontmatter", "a", "a/SKILL.md").is_none());
        assert!(parse_skill_file_content("---\n---\nbody", "a", "a/SKILL.md").is_none());
        assert!(parse_skill_file_content("---\nname: a\n---\nbody", "a", "a/SKILL.md").is_none());
        assert!(
            parse_skill_file_content("---\nname: Bad Name\ndescription: x\n---\n", "Bad Name", "x")
                .is_none()
        );
        assert!(
            parse_skill_file_content("---\nname: a\ndescription: 5\n---\n", "a", "x").is_none()
        );
        assert!(parse_skill_file_content("---js\nname: a\ndescription: x\n---\n", "a", "x").is_none());
    }

    #[test]
    fn description_is_clamped_and_crlf_is_handled() {
        let long = "d".repeat(2000);
        let content = format!("---\r\nname: my-skill\r\ndescription: {long}\r\n---\r\nbody\r\n");
        let skill = parse_skill_file_content(&content, "my-skill", "src/SKILL.md").unwrap();
        assert_eq!(skill.description.chars().count(), SKILL_DESCRIPTION_MAX_LENGTH);
        let ok = skill_file("---\nname: {name}\ndescription: x\n---\n");
        assert!(parse_skill_file_content(&ok, "my-skill", "src/SKILL.md").is_some());
    }

    #[test]
    fn model_invocation_flag_and_xml() {
        let mut skill = parse_skill_file_content(
            "---\nname: my-skill\ndescription: <a & b>\ndisable-model-invocation: true\n---\nbody",
            "my-skill",
            "x/SKILL.md",
        )
        .unwrap();
        assert!(!is_skill_model_invocable(&skill));
        let mut skills = SkillsMap::new();
        skills.insert(skill.name.clone(), skill.clone());
        assert!(format_available_skills_xml(&skills).is_empty());
        skill.disable_model_invocation = None;
        skills.insert(skill.name.clone(), skill);
        let xml = format_available_skills_xml(&skills);
        assert!(xml.contains("<name>my-skill</name>"));
        assert!(xml.contains("<description>&lt;a &amp; b&gt;</description>"));
    }

    #[test]
    fn format_skill_content_prefixes_base_directory() {
        let skill = SkillDefinition {
            name: "a".to_string(),
            description: "d".to_string(),
            license: None,
            disable_model_invocation: None,
            metadata: None,
            content: "body".to_string(),
            file_path: "/repo/.agents/skills/a/SKILL.md".to_string(),
        };
        let formatted = format_skill_content(&skill);
        assert!(formatted.starts_with(
            "Base directory for this skill: \"/repo/.agents/skills/a/\"\nResolve skill-relative paths"
        ));
        assert!(formatted.ends_with("\n\nbody"));
    }

    #[test]
    fn loads_skill_from_disk_with_project_precedence() {
        let root = std::env::temp_dir().join(format!(
            "freebuff-skills-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let dir = root.join(".agents").join("skills").join("demo");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: demo\ndescription: Demo skill\n---\nDo it.\n",
        )
        .unwrap();
        let skill = load_skill_from_disk(&root, "demo", false).unwrap();
        assert_eq!(skill.name, "demo");
        assert_eq!(skill.description, "Demo skill");
        assert!(load_skill_from_disk(&root, "missing", false).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_document_reports_problem_kind() {
        assert_eq!(
            read_skill_document("nope", "x"),
            Err(SkillDocumentError::Frontmatter)
        );
        assert_eq!(
            read_skill_document("---\ndescription: x\n---\n", "x"),
            Err(SkillDocumentError::Name)
        );
        assert_eq!(
            read_skill_document("---\nname: my-skill\n---\n", "x"),
            Err(SkillDocumentError::Description)
        );
        let (skill, body) =
            read_skill_document("---\nname: my-skill\ndescription: x\n---\nHello", "x").unwrap();
        assert_eq!(skill.name, "my-skill");
        assert_eq!(body, "Hello");
    }

    #[test]
    fn load_skills_reads_project_directories_with_precedence() {
        let root = std::env::temp_dir().join(format!(
            "freebuff-skills-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let agents_dir = root.join(".agents").join("skills").join("demo");
        let claude_dir = root.join(".claude").join("skills").join("demo");
        fs::create_dir_all(&agents_dir).unwrap();
        fs::create_dir_all(&claude_dir).unwrap();
        fs::write(
            agents_dir.join("SKILL.md"),
            "---\nname: demo\ndescription: Agents version\n---\nAgents body\n",
        )
        .unwrap();
        fs::write(
            claude_dir.join("SKILL.md"),
            "---\nname: demo\ndescription: Claude version\n---\nClaude body\n",
        )
        .unwrap();
        let skills = load_skills(&root, None, false);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills["demo"].description, "Agents version");
        let _ = fs::remove_dir_all(&root);
    }
}
