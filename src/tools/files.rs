//! Local file-reading tools: `read_files`, `list_directory`, and `glob`.
//! Ported from `sdk/src/tools/read-files.ts`, `list-directory.ts`, `glob.ts`,
//! `packages/agent-runtime/src/tools/handlers/tool/read-files.ts`, and the
//! env/image policies in `common/src/util/env-file-path.ts` and
//! `common/src/constants/images.ts`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use base64::Engine;
use globset::GlobBuilder;
use serde_json::{Value, json};

use crate::tools::ignore::{is_file_ignored, list_project_files};
use crate::tools::paths::resolve_file_path;
use crate::tools::text::{
    FILE_READ_DOES_NOT_EXIST, FILE_READ_ERROR, FILE_READ_IGNORED, FILE_READ_TEMPLATE,
    FILE_READ_TOO_LARGE, FileReadLimiter, window_file_read,
};

use super::{ToolError, ToolOutputPart};

pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_IMAGES_PER_READ_FILES_CALL: usize = 4;
pub const MAX_IMAGE_BASE64_SIZE: usize = 1024 * 1024;
pub const MAX_IMAGE_READ_BYTES: usize = (MAX_IMAGE_BASE64_SIZE * 3) / 4;
pub const DEFAULT_GLOB_MAX_RESULTS: usize = 10_000;

// ------------------------------------------------------------------ env policy

fn env_basename(file_path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    let normalized = file_path.replace('\\', "/");
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            segments.pop();
            continue;
        }
        segments.push(segment);
    }
    let name = segments.last().copied().unwrap_or("").to_lowercase();
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_lowercase() && bytes[1] == b':' {
        name[2..].to_string()
    } else {
        name
    }
}

pub fn is_env_template_file_path(file_path: &str) -> bool {
    matches!(
        env_basename(file_path).as_str(),
        ".env.example" | ".env.sample" | ".env.template"
    )
}

pub fn is_env_file_path(file_path: &str) -> bool {
    let name = env_basename(file_path);
    let windows_basename = name
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.']);
    windows_basename == ".env" || windows_basename.starts_with(".env.")
}

pub fn is_sensitive_env_file_path(file_path: &str) -> bool {
    is_env_file_path(file_path) && !is_env_template_file_path(file_path)
}

// ---------------------------------------------------------------------- images

const IMAGE_EXTENSIONS: [(&str, &str); 8] = [
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".png", "image/png"),
    (".webp", "image/webp"),
    (".gif", "image/gif"),
    (".bmp", "image/bmp"),
    (".tiff", "image/tiff"),
    (".tif", "image/tiff"),
];

pub fn get_image_mime_type(ext: &str) -> Option<&'static str> {
    let ext = ext.to_lowercase();
    IMAGE_EXTENSIONS
        .iter()
        .find(|(known, _)| *known == ext)
        .map(|(_, media_type)| *media_type)
}

pub fn is_supported_image_extension(ext: &str) -> bool {
    get_image_mime_type(ext).is_some()
}

pub fn is_provider_supported_image_media_type(media_type: &str) -> bool {
    matches!(
        media_type.trim().to_lowercase().as_str(),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

fn is_image_path(path: &str) -> bool {
    let dot = path.rfind('.');
    let separator = path
        .rfind('/')
        .into_iter()
        .chain(path.rfind('\\'))
        .max()
        .map(|index| index as i64)
        .unwrap_or(-1);
    match dot {
        Some(dot) => dot as i64 > separator && is_supported_image_extension(&path[dot..]),
        None => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageReadResult {
    Data {
        path: String,
        data: String,
        media_type: String,
        bytes: u64,
    },
    Error {
        path: String,
        error: String,
    },
}

impl ImageReadResult {
    pub fn path(&self) -> &str {
        match self {
            Self::Data { path, .. } | Self::Error { path, .. } => path,
        }
    }
}

fn format_mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

/// `read_files` image branch: same policy as text reads, but the bytes.
pub fn get_image_file(cwd: &Path, file_path: &str) -> ImageReadResult {
    let resolved = resolve_file_path(cwd, file_path);
    let relative_path = resolved.relative_path.clone();
    let ext = Path::new(&relative_path)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let Some(media_type) = get_image_mime_type(&ext) else {
        return ImageReadResult::Error {
            path: relative_path,
            error: FILE_READ_ERROR.to_string(),
        };
    };
    if !is_provider_supported_image_media_type(media_type) {
        return ImageReadResult::Error {
            path: relative_path.clone(),
            error: format!(
                "{FILE_READ_ERROR} [{ext} images cannot be attached; models accept only PNG, JPEG, GIF and WebP. Convert it with a terminal command (for example `magick {relative_path} /tmp/preview.png`) and read that instead.]"
            ),
        };
    }
    if is_sensitive_env_file_path(&relative_path) {
        return ImageReadResult::Error {
            path: relative_path,
            error: FILE_READ_IGNORED.to_string(),
        };
    }
    if resolved.is_within_project
        && is_file_ignored(cwd, &relative_path, false, true)
    {
        return ImageReadResult::Error {
            path: relative_path,
            error: FILE_READ_IGNORED.to_string(),
        };
    }

    let metadata = match fs::metadata(&resolved.full_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return ImageReadResult::Error {
                path: relative_path,
                error: FILE_READ_DOES_NOT_EXIST.to_string(),
            };
        }
        Err(_) => {
            return ImageReadResult::Error {
                path: relative_path,
                error: FILE_READ_ERROR.to_string(),
            };
        }
    };
    if metadata.len() > MAX_IMAGE_READ_BYTES as u64 {
        let kb = |bytes: u64| (bytes as f64 / 1024.0).round() as u64;
        return ImageReadResult::Error {
            path: relative_path.clone(),
            error: format!(
                "{FILE_READ_TOO_LARGE} [Image is {} KB; images over {} KB cannot be attached. Save a downscaled copy with a terminal command (for example `magick {relative_path} -resize 1024x1024 /tmp/preview.png`) and read that instead.]",
                kb(metadata.len()),
                kb(MAX_IMAGE_READ_BYTES as u64)
            ),
        };
    }
    match fs::read(&resolved.full_path) {
        Ok(bytes) => ImageReadResult::Data {
            path: relative_path,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
            media_type: media_type.to_string(),
            bytes: metadata.len(),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ImageReadResult::Error {
            path: relative_path,
            error: FILE_READ_DOES_NOT_EXIST.to_string(),
        },
        Err(_) => ImageReadResult::Error {
            path: relative_path,
            error: FILE_READ_ERROR.to_string(),
        },
    }
}

// -------------------------------------------------------------------- read_files

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileReadWindow {
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileContentsEntry {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadFileRequest {
    pub path: String,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

/// Read text files with the `read_files` budget and policies. `file_windows`
/// keys are the requested paths as given.
pub fn get_files(
    cwd: &Path,
    requests: &[ReadFileRequest],
    file_windows: Option<&HashMap<String, Vec<FileReadWindow>>>,
    limit_content: bool,
    enforce_env_policy: bool,
) -> Vec<FileContentsEntry> {
    let mut results: Vec<FileContentsEntry> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut limiter = if limit_content {
        Some(FileReadLimiter::new())
    } else {
        None
    };

    for request in requests {
        if request.path.is_empty() {
            continue;
        }
        let resolved = resolve_file_path(cwd, &request.path);
        if seen_paths.contains(&resolved.relative_path) {
            continue;
        }
        seen_paths.insert(resolved.relative_path.clone());
        let relative_path = resolved.relative_path.clone();

        if enforce_env_policy && is_sensitive_env_file_path(&relative_path) {
            results.push(FileContentsEntry {
                path: relative_path,
                content: FILE_READ_IGNORED.to_string(),
            });
            continue;
        }
        let is_env_template =
            enforce_env_policy && is_env_template_file_path(&relative_path);
        let is_example_file = is_env_template;

        if resolved.is_within_project
            && is_file_ignored(cwd, &relative_path, is_env_template, !is_env_template)
        {
            results.push(FileContentsEntry {
                path: relative_path,
                content: FILE_READ_IGNORED.to_string(),
            });
            continue;
        }

        let metadata = match fs::metadata(&resolved.full_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                results.push(FileContentsEntry {
                    path: relative_path,
                    content: FILE_READ_DOES_NOT_EXIST.to_string(),
                });
                continue;
            }
            Err(_) => {
                results.push(FileContentsEntry {
                    path: relative_path,
                    content: FILE_READ_ERROR.to_string(),
                });
                continue;
            }
        };
        if metadata.len() > MAX_FILE_BYTES {
            results.push(FileContentsEntry {
                path: relative_path,
                content: format!(
                    "{FILE_READ_TOO_LARGE} [{}MB exceeds 10MB limit. Use code_search or glob to find specific content.]",
                    format_mb(metadata.len())
                ),
            });
            continue;
        }

        let bytes = match fs::read(&resolved.full_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                results.push(FileContentsEntry {
                    path: relative_path,
                    content: FILE_READ_DOES_NOT_EXIST.to_string(),
                });
                continue;
            }
            Err(_) => {
                results.push(FileContentsEntry {
                    path: relative_path,
                    content: FILE_READ_ERROR.to_string(),
                });
                continue;
            }
        };
        let content = String::from_utf8_lossy(&bytes).into_owned();

        let windowed_content = match (limit_content, file_windows) {
            (true, Some(windows_map)) => {
                let windows = windows_map
                    .get(&request.path)
                    .filter(|windows| !windows.is_empty())
                    .cloned()
                    .unwrap_or_else(|| {
                        vec![FileReadWindow {
                            offset: None,
                            limit: None,
                        }]
                    });
                windows
                    .iter()
                    .map(|window| window_file_read(&content, window.offset, window.limit))
                    .collect::<Vec<_>>()
                    .join("\n\n")
            }
            _ => content,
        };
        let returned = match limiter.as_mut() {
            Some(limiter) => limiter.limit(&windowed_content),
            None => windowed_content,
        };
        let content = if is_example_file {
            format!("{FILE_READ_TEMPLATE}\n{returned}")
        } else {
            returned
        };
        results.push(FileContentsEntry {
            path: relative_path,
            content,
        });
    }
    results
}

fn parse_read_entries(input: &Value) -> Result<Vec<ReadFileRequest>, ToolError> {
    let Some(entries) = input.get("paths").and_then(Value::as_array) else {
        return Err(ToolError::new("Invalid input for read_files: paths must be an array."));
    };
    let mut requests = Vec::new();
    for entry in entries {
        match entry {
            Value::String(path) => {
                if path.is_empty() {
                    return Err(ToolError::new("Paths cannot be empty"));
                }
                requests.push(ReadFileRequest {
                    path: path.clone(),
                    offset: None,
                    limit: None,
                });
            }
            Value::Object(object) => {
                let path = object
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::new("Invalid input for read_files: entry needs a path."))?;
                if path.is_empty() {
                    return Err(ToolError::new("Paths cannot be empty"));
                }
                let offset = match object.get("offset") {
                    None | Some(Value::Null) => None,
                    Some(value) => match value.as_i64() {
                        Some(offset) if offset >= 1 => Some(offset),
                        _ => return Err(ToolError::new("Invalid offset: must be a positive integer.")),
                    },
                };
                let limit = match object.get("limit") {
                    None | Some(Value::Null) => None,
                    Some(value) => match value.as_i64() {
                        Some(limit) if limit >= 1 => Some(limit),
                        _ => return Err(ToolError::new("Invalid limit: must be a positive integer.")),
                    },
                };
                requests.push(ReadFileRequest {
                    path: path.to_string(),
                    offset,
                    limit,
                });
            }
            _ => return Err(ToolError::new("Invalid input for read_files: entries must be paths or window objects.")),
        }
    }
    Ok(requests)
}

/// Execute `read_files`: text files, then image entries and media parts.
pub fn read_files(
    cwd: &Path,
    input: &Value,
    windowed: bool,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    read_files_with_token_callers(cwd, input, windowed, None)
}

fn attach_referenced_by(
    mut entry: Value,
    token_callers: Option<&BTreeMap<String, BTreeMap<String, Vec<String>>>>,
) -> Value {
    let Some(callers) = token_callers.and_then(|map| {
        let path = entry.get("path").and_then(Value::as_str)?;
        map.get(path)
    }) else {
        return entry;
    };
    if callers.is_empty() {
        return entry;
    }
    if let Some(object) = entry.as_object_mut() {
        object.insert("referencedBy".to_string(), json!(callers));
    }
    entry
}

/// Execute `read_files` and attach `referencedBy` from the symbol index.
pub fn read_files_with_token_callers(
    cwd: &Path,
    input: &Value,
    windowed: bool,
    token_callers: Option<&BTreeMap<String, BTreeMap<String, Vec<String>>>>,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let entries = parse_read_entries(input)?;
    let mut requested_files: Vec<ReadFileRequest> = Vec::new();
    let mut image_paths: Vec<String> = Vec::new();
    let mut file_windows: HashMap<String, Vec<FileReadWindow>> = HashMap::new();
    let mut seen_windows: HashMap<String, HashSet<String>> = HashMap::new();

    for entry in entries {
        if is_image_path(&entry.path) {
            if !image_paths.contains(&entry.path) {
                image_paths.push(entry.path);
            }
            continue;
        }
        let path = entry.path.clone();
        requested_files.push(entry.clone());
        if !windowed {
            continue;
        }
        let key = format!(
            "{}:{}",
            entry.offset.map(|value| value.to_string()).unwrap_or_default(),
            entry.limit.map(|value| value.to_string()).unwrap_or_default()
        );
        let seen = seen_windows.entry(path.clone()).or_default();
        if seen.contains(&key) || seen.contains(":") {
            continue;
        }
        seen.insert(key.clone());
        if key == ":" {
            file_windows.insert(
                path,
                vec![FileReadWindow {
                    offset: entry.offset,
                    limit: entry.limit,
                }],
            );
            continue;
        }
        file_windows
            .entry(path)
            .or_default()
            .push(FileReadWindow {
                offset: entry.offset,
                limit: entry.limit,
            });
    }

    let added_files = if !requested_files.is_empty() || image_paths.is_empty() {
        get_files(
            cwd,
            &requested_files,
            if windowed { Some(&file_windows) } else { None },
            true,
            true,
        )
    } else {
        Vec::new()
    };

    let images: Vec<ImageReadResult> = image_paths
        .iter()
        .take(MAX_IMAGES_PER_READ_FILES_CALL)
        .map(|path| get_image_file(cwd, path))
        .collect();
    let mut list: Vec<Value> = added_files
        .iter()
        .map(|entry| {
            attach_referenced_by(
                json!({"path": entry.path, "content": entry.content}),
                token_callers,
            )
        })
        .collect();
    for image in &images {
        match image {
            ImageReadResult::Data {
                path,
                media_type,
                bytes,
                ..
            } => {
                let kb = std::cmp::max(1, (*bytes as f64 / 1024.0).round() as u64);
                list.push(attach_referenced_by(
                    json!({
                        "path": path,
                        "content": format!("[IMAGE] {media_type}, {kb} KB. The image is attached after this result."),
                    }),
                    token_callers,
                ));
            }
            ImageReadResult::Error { path, error } => {
                list.push(attach_referenced_by(
                    json!({"path": path, "content": error}),
                    token_callers,
                ));
            }
        }
    }
    for path in image_paths.iter().skip(MAX_IMAGES_PER_READ_FILES_CALL) {
        list.push(attach_referenced_by(
            json!({
                "path": path,
                "content": format!("{FILE_READ_ERROR} [Not read: read_files attaches at most {MAX_IMAGES_PER_READ_FILES_CALL} images per call. Read this image in a later call.]"),
            }),
            token_callers,
        ));
    }

    let mut parts = vec![ToolOutputPart::Json(Value::Array(list))];
    for image in &images {
        if let ImageReadResult::Data {
            data, media_type, ..
        } = image
        {
            parts.push(ToolOutputPart::Media {
                data: data.clone(),
                media_type: media_type.clone(),
            });
        }
    }
    Ok(parts)
}

// --------------------------------------------------------------- list_directory

pub fn list_directory(project_root: &Path, directory_path: &str) -> Value {
    let resolved = resolve_file_path(project_root, directory_path).full_path;
    match fs::read_dir(&resolved) {
        Ok(entries) => {
            let mut files = Vec::new();
            let mut directories = Vec::new();
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                match entry.file_type() {
                    Ok(file_type) if file_type.is_dir() => directories.push(name),
                    Ok(file_type) if file_type.is_file() => files.push(name),
                    _ => {}
                }
            }
            json!({"files": files, "directories": directories, "path": directory_path})
        }
        Err(error) => json!({"errorMessage": format!("Failed to list directory: {error}")}),
    }
}

// ------------------------------------------------------------------------- glob

fn in_cwd(file_path: &str, cwd: Option<&str>) -> bool {
    let Some(cwd) = cwd else {
        return true;
    };
    let prefix = if cwd.ends_with('/') {
        cwd.to_string()
    } else {
        format!("{cwd}/")
    };
    let without_trailing = cwd.trim_end_matches('/');
    file_path == cwd || file_path.starts_with(&prefix) || file_path == without_trailing
}

pub fn glob(
    project_root: &Path,
    pattern: &str,
    cwd_filter: Option<&str>,
    max_results: Option<usize>,
) -> Value {
    if pattern.is_empty() {
        return json!({"errorMessage": "Failed to search for files: Pattern cannot be empty"});
    }
    let matcher = match GlobBuilder::new(pattern)
        .literal_separator(true)
        .backslash_escape(true)
        .build()
    {
        Ok(glob) => glob.compile_matcher(),
        Err(error) => {
            return json!({"errorMessage": format!("Failed to search for files: {error}")});
        }
    };
    let select = |files: &[String]| -> Vec<String> {
        let mut matched: Vec<String> = files
            .iter()
            .filter(|file| in_cwd(file, cwd_filter))
            .filter(|file| matcher.is_match(file.as_str()))
            .cloned()
            .collect();
        matched.sort_by_key(|file| file.replace('/', "\0"));
        matched
    };
    let listing = list_project_files(project_root, select);
    let total = listing.files.len();
    let max_results = max_results.unwrap_or(DEFAULT_GLOB_MAX_RESULTS).max(1);
    let matching: Vec<String> = listing.files.into_iter().take(max_results).collect();
    let results_capped = matching.len() < total;

    let mut message = format!(
        "Found {total} file(s) matching pattern \"{pattern}\"{}",
        cwd_filter
            .map(|cwd| format!(" in directory \"{cwd}\""))
            .unwrap_or_default()
    );
    if results_capped {
        message.push_str(&format!(
            ". Showing the first {}; narrow the pattern or set cwd to see the rest.",
            matching.len()
        ));
    }
    if let Some(limit) = &listing.scan_limit {
        message.push_str(&format!(
            ". Warning: the project scan hit its {limit}, so some directories were not searched and this result may be incomplete. Narrow the search with cwd, or use run_terminal_command (find/dir) to check."
        ));
    }
    json!({"files": matching, "count": total, "message": message})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-files-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn env_policy_separates_templates_from_secrets() {
        assert!(is_sensitive_env_file_path(".env"));
        assert!(is_sensitive_env_file_path("config/.env.local"));
        assert!(is_sensitive_env_file_path("C:.env"));
        assert!(!is_sensitive_env_file_path(".env.example"));
        assert!(!is_sensitive_env_file_path("config/.env.template"));
        assert!(!is_sensitive_env_file_path(".env.production.example"));
        assert!(!is_sensitive_env_file_path("src/env.ts"));
        assert!(is_env_template_file_path("config/.env.sample"));
        assert!(is_env_file_path(".env.production"));
    }

    #[test]
    fn image_types_and_paths_are_recognized() {
        assert_eq!(get_image_mime_type(".PNG"), Some("image/png"));
        assert_eq!(get_image_mime_type(".jpeg"), Some("image/jpeg"));
        assert_eq!(get_image_mime_type(".txt"), None);
        assert!(is_image_path("assets/logo.png"));
        assert!(!is_image_path("assets/logo.png.txt"));
        assert!(is_provider_supported_image_media_type("image/webp"));
        assert!(!is_provider_supported_image_media_type("image/bmp"));
    }

    #[test]
    fn read_files_attaches_referenced_by_from_callers() {
        let dir = temp_project("callers");
        fs::write(dir.join("def.ts"), "export function foo() {}\n").unwrap();
        let callers = BTreeMap::from([(
            "def.ts".to_string(),
            BTreeMap::from([("foo".to_string(), vec!["use.ts".to_string()])]),
        )]);
        let parts = read_files_with_token_callers(
            &dir,
            &json!({"paths": ["def.ts"]}),
            false,
            Some(&callers),
        )
        .unwrap();
        let ToolOutputPart::Json(Value::Array(entries)) = &parts[0] else {
            panic!("array output");
        };
        assert_eq!(entries[0]["referencedBy"]["foo"], json!(["use.ts"]));
        let plain = read_files(&dir, &json!({"paths": ["def.ts"]}), false).unwrap();
        let ToolOutputPart::Json(Value::Array(entries)) = &plain[0] else {
            panic!("array output");
        };
        assert!(entries[0].get("referencedBy").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_files_reports_statuses_and_windowed_content() {
        let dir = temp_project("read");
        fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(dir.join(".env"), "SECRET=1").unwrap();
        fs::write(dir.join("empty.png"), b"").unwrap();
        let parts = read_files(
            &dir,
            &json!({"paths": ["a.txt", ".env", "missing.txt", "empty.png"]}),
            false,
        )
        .unwrap();
        let ToolOutputPart::Json(Value::Array(list)) = &parts[0] else {
            panic!("expected json list");
        };
        assert_eq!(list[0]["path"], "a.txt");
        assert_eq!(list[0]["content"], "one\ntwo\nthree\n");
        assert_eq!(list[1]["content"], "[BLOCKED]");
        assert_eq!(list[2]["content"], "[FILE_DOES_NOT_EXIST]");
        assert_eq!(list[3]["content"], "[IMAGE] image/png, 1 KB. The image is attached after this result.");
        assert_eq!(parts.len(), 2);
        assert!(matches!(&parts[1], ToolOutputPart::Media { media_type, .. } if media_type == "image/png"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_files_applies_windows_and_the_budget() {
        let dir = temp_project("window");
        fs::write(dir.join("big.txt"), "a\nb\nc\nd\n").unwrap();
        let input = json!({"paths": ["big.txt", {"offset": 2, "limit": 2}]});
        let parts = read_files(&dir, &input, true).unwrap();
        let ToolOutputPart::Json(Value::Array(list)) = &parts[0] else {
            panic!("expected json list");
        };
        let content = list[0]["content"].as_str().unwrap();
        assert!(content.starts_with("b\nc\n"));
        assert!(content.contains("showing lines 2-3 of 4"));
        assert!(read_files(&dir, &json!({"paths": ["x"], "bad": true}), false).is_ok());
        assert!(read_files(&dir, &json!({"paths": ""}), false).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_directory_and_glob_work_on_a_project() {
        let dir = temp_project("list");
        fs::create_dir_all(dir.join("src/nested")).unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(dir.join("src/nested/lib.rs"), "").unwrap();
        fs::write(dir.join("README.md"), "hi").unwrap();
        let listed = list_directory(&dir, "src");
        assert_eq!(listed["path"], "src");
        assert_eq!(listed["directories"], json!(["nested"]));
        assert_eq!(listed["files"], json!(["main.rs"]));
        let missing = list_directory(&dir, "nope");
        assert!(missing["errorMessage"].as_str().unwrap().starts_with("Failed to list directory:"));

        let found = glob(&dir, "**/*.rs", None, None);
        assert_eq!(found["count"], 2);
        assert_eq!(found["files"], json!(["src/main.rs", "src/nested/lib.rs"]));
        let scoped = glob(&dir, "*.md", Some("src"), None);
        assert_eq!(scoped["count"], 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
