//! Project picker visibility rule.
//! Ported from `cli/src/utils/project-picker.ts`.

use std::path::Path;

pub fn should_show_project_picker(start_cwd: &str, home_dir: &str) -> bool {
    let cwd = Path::new(start_cwd);
    let home = Path::new(home_dir);
    home.strip_prefix(cwd).is_ok()
}
