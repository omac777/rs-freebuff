//! Skill registry cache.
//!
//! Port of `cli/src/utils/skill-registry.ts`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::project_files::get_project_root;
use crate::skills::{SkillDefinition, SkillsMap, load_skills};

static SKILLS_CACHE: OnceLock<Mutex<SkillsMap>> = OnceLock::new();
static SKILLS_LOADED: AtomicBool = AtomicBool::new(false);

fn cache_slot() -> &'static Mutex<SkillsMap> {
    SKILLS_CACHE.get_or_init(|| Mutex::new(SkillsMap::new()))
}

/// Load skills from the project and home directories into the cache.
pub fn initialize_skill_registry_from(cwd: &Path) {
    let skills = load_skills(cwd, None, true);
    if let Ok(mut cache) = cache_slot().lock() {
        *cache = skills;
    }
    SKILLS_LOADED.store(true, Ordering::SeqCst);
}

pub fn initialize_skill_registry() {
    let cwd = get_project_root()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    initialize_skill_registry_from(&cwd);
}

pub fn get_loaded_skills() -> SkillsMap {
    cache_slot()
        .lock()
        .map(|cache| cache.clone())
        .unwrap_or_default()
}

pub fn get_skill_by_name(name: &str) -> Option<SkillDefinition> {
    cache_slot()
        .lock()
        .ok()
        .and_then(|cache| cache.get(name).cloned())
}

pub fn is_skill_registry_loaded() -> bool {
    SKILLS_LOADED.load(Ordering::SeqCst)
}

pub fn get_skill_count() -> usize {
    cache_slot().lock().map(|cache| cache.len()).unwrap_or(0)
}

pub fn reset_skill_registry_for_tests() {
    if let Ok(mut cache) = cache_slot().lock() {
        cache.clear();
    }
    SKILLS_LOADED.store(false, Ordering::SeqCst);
}

pub fn set_skills_for_tests(skills: SkillsMap) {
    if let Ok(mut cache) = cache_slot().lock() {
        *cache = skills;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_skills() {
        reset_skill_registry_for_tests();
        assert_eq!(get_skill_count(), 0);
        assert!(!is_skill_registry_loaded());
        initialize_skill_registry_from(std::env::temp_dir().as_path());
        assert!(is_skill_registry_loaded());
        reset_skill_registry_for_tests();
    }
}
