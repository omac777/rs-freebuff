//! Project name normalization.
//! Ported from `common/src/util/project-name.ts`.

pub const MAX_PROJECT_NAME_LENGTH: usize = 100;

pub fn normalize_project_name(name: &str) -> String {
    let collapsed = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() > MAX_PROJECT_NAME_LENGTH {
        chars[..MAX_PROJECT_NAME_LENGTH]
            .iter()
            .collect::<String>()
            .trim_end()
            .to_string()
    } else {
        collapsed
    }
}
