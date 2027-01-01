//! Image file loading, validation, transcoding, and compression.
//! Ported from `cli/src/utils/image-handler.ts` and
//! `common/src/constants/images.ts`.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageFormat};
use regex::Regex;
use serde_json::{Value, json};

use crate::tools::files::{
    MAX_IMAGE_BASE64_SIZE, get_image_mime_type, is_provider_supported_image_media_type,
    is_supported_image_extension,
};

pub const MAX_IMAGE_FILE_SIZE: u64 = 10 * 1024 * 1024;
pub const MAX_TOTAL_IMAGE_SIZE: usize = 5 * 1024 * 1024;
pub const IMAGE_EXTENSIONS_PATTERN: &str = "jpg|jpeg|png|webp|gif|bmp|tiff|tif";

const COMPRESSION_QUALITIES: [u8; 4] = [85, 70, 50, 30];
const DIMENSION_LIMITS: [u32; 4] = [1500, 1200, 800, 600];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePart {
    pub image: String,
    pub media_type: String,
    pub filename: Option<String>,
    pub size: Option<usize>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl ImagePart {
    pub fn to_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("type".into(), json!("image"));
        object.insert("image".into(), json!(self.image));
        object.insert("mediaType".into(), json!(self.media_type));
        if let Some(filename) = &self.filename {
            object.insert("filename".into(), json!(filename));
        }
        if let Some(size) = self.size {
            object.insert("size".into(), json!(size));
        }
        if let Some(width) = self.width {
            object.insert("width".into(), json!(width));
        }
        if let Some(height) = self.height {
            object.insert("height".into(), json!(height));
        }
        Value::Object(object)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageUploadResult {
    pub success: bool,
    pub image_part: Option<ImagePart>,
    pub error: Option<String>,
    pub was_compressed: bool,
}

impl ImageUploadResult {
    fn failure(error: impl Into<String>) -> Self {
        Self {
            success: false,
            image_part: None,
            error: Some(error.into()),
            was_compressed: false,
        }
    }
}

/// Normalize escape sequences in a user-provided path.
pub fn normalize_user_provided_path(file_path: &str) -> String {
    static UNICODE_RE: OnceLock<Regex> = OnceLock::new();
    static SHELL_RE: OnceLock<Regex> = OnceLock::new();
    let unicode_re = UNICODE_RE.get_or_init(|| {
        Regex::new(r"\\u\{([0-9a-fA-F]+)\}|\\u([0-9a-fA-F]{4})")
            .expect("valid unicode escape regex")
    });
    let normalized = unicode_re
        .replace_all(file_path, |captures: &regex::Captures| {
            let code = captures
                .get(1)
                .or_else(|| captures.get(2))
                .map(|m| m.as_str())
                .unwrap_or("");
            match u32::from_str_radix(code, 16).ok().and_then(char::from_u32) {
                Some(ch) => ch.to_string(),
                None => captures
                    .get(0)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default(),
            }
        })
        .into_owned();
    let shell_re = SHELL_RE
        .get_or_init(|| Regex::new(r#"\\([ \t"'(){}\[\]])"#).expect("valid shell escape regex"));
    shell_re.replace_all(&normalized, "$1").into_owned()
}

pub fn is_image_file(file_path: &str) -> bool {
    let ext = Path::new(file_path)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    is_supported_image_extension(&ext)
}

pub fn resolve_file_path(file_path: &str, cwd: &str) -> String {
    let normalized = normalize_user_provided_path(file_path);
    if let Some(rest) = normalized.strip_prefix('~') {
        let home = std::env::var("HOME").unwrap_or_default();
        return Path::new(&home)
            .join(rest.trim_start_matches('/'))
            .to_string_lossy()
            .into_owned();
    }
    let path = Path::new(&normalized);
    if path.is_absolute() {
        return normalized;
    }
    Path::new(cwd)
        .join(&normalized)
        .to_string_lossy()
        .into_owned()
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

fn jpeg_with_quality(image: &DynamicImage, quality: u8) -> Option<Vec<u8>> {
    let rgb = image.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder.encode_image(&rgb).ok()?;
    Some(out)
}

struct CompressionResult {
    success: bool,
    buffer: Option<Vec<u8>>,
    base64: Option<String>,
    media_type: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    error: Option<String>,
}

fn compress_image_to_fit_size(file_buffer: &[u8]) -> CompressionResult {
    let Ok(original) = image::load_from_memory(file_buffer) else {
        return CompressionResult {
            success: false,
            buffer: None,
            base64: None,
            media_type: None,
            width: None,
            height: None,
            error: Some(
                "Image too large and its format can't be resized here. Convert it to PNG or JPEG (or use a smaller image) and try again."
                    .to_string(),
            ),
        };
    };
    let (original_width, original_height) = original.dimensions();
    let mut best_base64_size = usize::MAX;
    let mut attempts = 0usize;

    for max_dimension in DIMENSION_LIMITS {
        for quality in COMPRESSION_QUALITIES {
            attempts += 1;
            let resized = if original_width > max_dimension || original_height > max_dimension {
                original.resize(max_dimension, max_dimension, FilterType::Triangle)
            } else {
                original.clone()
            };
            let Some(buffer) = jpeg_with_quality(&resized, quality) else {
                continue;
            };
            let encoded = base64::engine::general_purpose::STANDARD.encode(&buffer);
            let size = encoded.len();
            best_base64_size = best_base64_size.min(size);
            if size <= MAX_IMAGE_BASE64_SIZE {
                let (width, height) = resized.dimensions();
                return CompressionResult {
                    success: true,
                    buffer: Some(buffer),
                    base64: Some(encoded),
                    media_type: Some("image/jpeg".to_string()),
                    width: Some(width),
                    height: Some(height),
                    error: None,
                };
            }
        }
    }

    let original_base64 = base64::engine::general_purpose::STANDARD.encode(file_buffer);
    let original_kb = original_base64.len() as f64 / 1024.0;
    let best_kb = best_base64_size as f64 / 1024.0;
    let max_kb = MAX_IMAGE_BASE64_SIZE as f64 / 1024.0;
    CompressionResult {
        success: false,
        buffer: None,
        base64: None,
        media_type: None,
        width: None,
        height: None,
        error: Some(format!(
            "Image too large even after {attempts} compression attempts. Original: {original_kb:.1}KB, best compressed: {best_kb:.1}KB (max {max_kb:.1}KB). Try using a smaller image."
        )),
    }
}

pub async fn process_image_file(file_path: &str, cwd: &str) -> ImageUploadResult {
    let resolved_path = resolve_file_path(file_path, cwd);
    let path = Path::new(&resolved_path);

    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return ImageUploadResult::failure(format!("File not found: {file_path}")),
    };
    if !metadata.is_file() {
        return ImageUploadResult::failure(format!("Path is not a file: {file_path}"));
    }
    if metadata.len() > MAX_IMAGE_FILE_SIZE {
        let size_mb = metadata.len() as f64 / (1024.0 * 1024.0);
        let max_mb = MAX_IMAGE_FILE_SIZE as f64 / (1024.0 * 1024.0);
        return ImageUploadResult::failure(format!(
            "File too large: {size_mb:.1}MB (max {max_mb:.1}MB): {file_path}"
        ));
    }
    if !is_image_file(&resolved_path) {
        let supported = "jpg, jpeg, png, webp, gif, bmp, tiff, tif";
        return ImageUploadResult::failure(format!(
            "Unsupported image format: {file_path}. Supported: {supported}"
        ));
    }
    let extension = extension_lower(path);
    let Some(media_type) = get_image_mime_type(&extension) else {
        return ImageUploadResult::failure(format!(
            "Could not determine image type for: {file_path}"
        ));
    };
    let file_buffer = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return ImageUploadResult::failure(format!("Could not read file: {file_path}")),
    };

    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    if let Ok(image) = image::load_from_memory(&file_buffer) {
        let (w, h) = image.dimensions();
        width = Some(w);
        height = Some(h);
    }

    let mut processed_buffer = file_buffer;
    let mut final_media_type = media_type.to_string();

    if !is_provider_supported_image_media_type(&final_media_type) {
        let Ok(image) = image::load_from_memory(&processed_buffer) else {
            return ImageUploadResult::failure(format!(
                "Unsupported image format: {file_path}. Convert it to PNG or JPEG and try again."
            ));
        };
        let mut out = Cursor::new(Vec::new());
        if image.write_to(&mut out, ImageFormat::Png).is_err() {
            return ImageUploadResult::failure(format!(
                "Unsupported image format: {file_path}. Convert it to PNG or JPEG and try again."
            ));
        }
        processed_buffer = out.into_inner();
        final_media_type = "image/png".to_string();
    }

    let mut base64_data = base64::engine::general_purpose::STANDARD.encode(&processed_buffer);
    let mut was_compressed = false;
    if base64_data.len() > MAX_IMAGE_BASE64_SIZE {
        let result = compress_image_to_fit_size(&processed_buffer);
        if !result.success {
            return ImageUploadResult::failure(
                result
                    .error
                    .unwrap_or_else(|| "Image too large to compress".to_string()),
            );
        }
        base64_data = result.base64.unwrap_or_default();
        processed_buffer = result.buffer.unwrap_or_default();
        final_media_type = result.media_type.unwrap_or_else(|| "image/jpeg".to_string());
        width = result.width;
        height = result.height;
        was_compressed = true;
    }

    ImageUploadResult {
        success: true,
        image_part: Some(ImagePart {
            image: base64_data,
            media_type: final_media_type,
            filename: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            size: Some(processed_buffer.len()),
            width,
            height,
        }),
        error: None,
        was_compressed,
    }
}

pub fn extract_image_paths(input: &str) -> Vec<String> {
    static CODE_RE: OnceLock<Regex> = OnceLock::new();
    let code_re = CODE_RE.get_or_init(|| {
        Regex::new(r"```[\s\S]*?```|`[^`]*`").expect("valid code block regex")
    });
    let clean_input = code_re.replace_all(input, " ").into_owned();
    let mut paths: Vec<String> = Vec::new();

    let add_path = |raw: &str, paths: &mut Vec<String>| {
        let cleaned = raw.trim_end_matches(['.', ',', '!', '?', ';', ')', ']', '}', '>', '"']);
        if is_image_file(cleaned) && !paths.iter().any(|p| p == cleaned) {
            paths.push(cleaned.to_string());
        }
    };

    static AT_RE: OnceLock<Regex> = OnceLock::new();
    let at_re = AT_RE.get_or_init(|| Regex::new(r"@([^\s]+)").expect("valid @path regex"));
    for captures in at_re.captures_iter(&clean_input) {
        if let Some(matched) = captures.get(1) {
            add_path(matched.as_str(), &mut paths);
        }
    }

    let extension = IMAGE_EXTENSIONS_PATTERN;
    let patterns = [
        format!(
            r#"(?i)(?:^|\s)((?:[~/]|[A-Za-z]:\\)[^\s"']*\.(?:{extension}))(?:\s|$|[.,!?;)\]}}>])"#
        ),
        format!(
            r#"(?i)(?:^|\s)(\.\.?[\\/][^\s"']*\.(?:{extension}))(?:\s|$|[.,!?;)\]}}>])"#
        ),
        format!(
            r#"(?i)(?:^|\s)([^\s"':]*[\\/][^\s"']*\.(?:{extension}))(?:\s|$|[.,!?;)\]}}>])"#
        ),
        format!(r#"(?i)["']([^"']*[\\/][^"']*\.(?:{extension}))["']"#),
    ];

    for pattern in &patterns {
        let Ok(regex) = Regex::new(pattern) else {
            continue;
        };
        for captures in regex.captures_iter(&clean_input) {
            let Some(matched) = captures.get(1) else {
                continue;
            };
            let candidate = matched.as_str();
            if candidate.starts_with('@')
                || candidate.contains("://")
                || candidate.starts_with(':')
            {
                continue;
            }
            add_path(candidate, &mut paths);
        }
    }

    paths
}

/// Resolve an image path for a pending attachment.
pub fn display_filename(file_path: &str) -> String {
    PathBuf::from(file_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
