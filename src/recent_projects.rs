//! Recent projects list persistence.
//!
//! Port of `cli/src/utils/recent-projects.ts`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::project_files::get_config_dir;

const MAX_RECENT_PROJECTS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentProject {
    pub path: String,
    pub last_opened: i64,
}

pub fn get_recent_projects_path(config_dir: &Path) -> PathBuf {
    config_dir.join("recent-projects.json")
}

fn load_recent_projects_from_path(path: &Path) -> Vec<RecentProject> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(items) = parsed.as_array() else {
        return Vec::new();
    };
    let mut projects: Vec<RecentProject> = items
        .iter()
        .filter_map(|item| {
            let object = item.as_object()?;
            let path = object.get("path")?.as_str()?.to_string();
            let last_opened = object.get("lastOpened")?.as_i64()?;
            Some(RecentProject { path, last_opened })
        })
        .filter(|project| Path::new(&project.path).exists())
        .collect();
    projects.sort_by_key(|project| std::cmp::Reverse(project.last_opened));
    projects
}

/// Load recent projects that still exist, newest first.
pub fn load_recent_projects_from(config_dir: &Path) -> Vec<RecentProject> {
    load_recent_projects_from_path(&get_recent_projects_path(config_dir))
}

pub fn load_recent_projects() -> Vec<RecentProject> {
    load_recent_projects_from(&get_config_dir())
}

fn save_recent_project_at(
    config_dir: &Path,
    project_path: &str,
    now_ms: i64,
) -> bool {
    if !Path::new(project_path).exists() {
        return false;
    }
    let recent_path = get_recent_projects_path(config_dir);
    let _ = fs::create_dir_all(config_dir);
    let existing = load_recent_projects_from_path(&recent_path);
    let mut updated: Vec<Value> = Vec::new();
    updated.push(json!({ "path": project_path, "lastOpened": now_ms }));
    for project in existing {
        if project.path == project_path {
            continue;
        }
        updated.push(json!({
            "path": project.path,
            "lastOpened": project.last_opened,
        }));
    }
    updated.truncate(MAX_RECENT_PROJECTS);
    fs::write(
        recent_path,
        serde_json::to_string_pretty(&Value::Array(updated)).unwrap_or_default(),
    )
    .is_ok()
}

/// Save a project to the recent list when its path exists.
pub fn save_recent_project(project_path: &str) -> bool {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    save_recent_project_at(&get_config_dir(), project_path, now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_existing_projects() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-recent-projects-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let project = dir.join("project");
        fs::create_dir_all(&project).unwrap();
        let config_dir = dir.join("config");
        let project_text = project.to_string_lossy().to_string();
        assert!(save_recent_project_at(&config_dir, &project_text, 100));
        let loaded = load_recent_projects_from(&config_dir);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].path, project_text);
        assert_eq!(loaded[0].last_opened, 100);
        assert!(!save_recent_project_at(
            &config_dir,
            "/nonexistent/freebuff-project",
            200
        ));
        let _ = fs::remove_dir_all(&dir);
    }
}
