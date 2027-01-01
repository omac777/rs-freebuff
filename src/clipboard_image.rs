//! Clipboard image and file-path reading.
//! Ported from `cli/src/utils/clipboard-image.ts` for macOS and Linux.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::image_handler::{is_image_file, resolve_file_path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImageResult {
    pub success: bool,
    pub image_path: Option<String>,
    pub filename: Option<String>,
    pub error: Option<String>,
}

impl ClipboardImageResult {
    fn success(image_path: String, filename: String) -> Self {
        Self {
            success: true,
            image_path: Some(image_path),
            filename: Some(filename),
            error: None,
        }
    }

    fn failure(error: impl Into<String>) -> Self {
        Self {
            success: false,
            image_path: None,
            filename: None,
            error: Some(error.into()),
        }
    }
}

fn clipboard_temp_dir() -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("codebuff-clipboard-images");
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn generate_image_filename() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "clipboard-{:04}-{:02}-{:02}T{:02}-{:02}-{:02}-{:03}Z.png",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

fn run_output(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new(program).args(args).output().ok()?;
    if output.status.success() {
        Some(output.stdout)
    } else {
        None
    }
}

fn run_stdout_string(program: &str, args: &[&str]) -> Option<String> {
    let bytes = run_output(program, args)?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn has_image_macos() -> bool {
    let Some(output) = run_stdout_string("osascript", &["-e", "clipboard info"]) else {
        return false;
    };
    [
        "«class PNGf»",
        "TIFF",
        "«class JPEG»",
        "public.png",
        "public.tiff",
        "public.jpeg",
    ]
    .iter()
    .any(|needle| output.contains(needle))
}

fn read_image_macos() -> ClipboardImageResult {
    let Some(temp_dir) = clipboard_temp_dir() else {
        return ClipboardImageResult::failure("Could not create clipboard temp directory");
    };
    let filename = generate_image_filename();
    let image_path = temp_dir.join(&filename);
    let image_path_str = image_path.to_string_lossy().into_owned();

    if run_output("pngpaste", &[&image_path_str]).is_some() && image_path.exists() {
        return ClipboardImageResult::success(image_path_str, filename);
    }

    let script = format!(
        r#"
      set thePath to "{image_path_str}"
      try
        set imageData to the clipboard as «class PNGf»
        set fileRef to open for access thePath with write permission
        write imageData to fileRef
        close access fileRef
        return "success"
      on error
        try
          set imageData to the clipboard as TIFF picture
          set tiffPath to "{image_path_str}.tiff"
          set fileRef to open for access tiffPath with write permission
          write imageData to fileRef
          close access fileRef
          do shell script "sips -s format png " & quoted form of tiffPath & " --out " & quoted form of thePath
          do shell script "rm " & quoted form of tiffPath
          return "success"
        on error errMsg
          return "error: " & errMsg
        end try
      end try
    "#
    );
    if let Some(output) = run_stdout_string("osascript", &["-e", &script])
        && image_path.exists()
    {
        let _ = output;
        return ClipboardImageResult::success(image_path_str, filename);
    }
    ClipboardImageResult::failure("Failed to read image from clipboard")
}

fn has_image_linux() -> bool {
    if let Some(output) = run_stdout_string(
        "xclip",
        &["-selection", "clipboard", "-t", "TARGETS", "-o"],
    ) {
        return output.contains("image/png")
            || output.contains("image/jpeg")
            || output.contains("image/tiff");
    }
    if let Some(output) = run_stdout_string("wl-paste", &["--list-types"]) {
        return output.contains("image/");
    }
    false
}

fn read_image_linux() -> ClipboardImageResult {
    let Some(temp_dir) = clipboard_temp_dir() else {
        return ClipboardImageResult::failure("Could not create clipboard temp directory");
    };
    let filename = generate_image_filename();
    let image_path = temp_dir.join(&filename);
    let image_path_str = image_path.to_string_lossy().into_owned();

    let xclip = run_output(
        "xclip",
        &["-selection", "clipboard", "-t", "image/png", "-o"],
    );
    if let Some(bytes) = xclip
        && !bytes.is_empty()
        && fs::write(&image_path, bytes).is_ok()
    {
        return ClipboardImageResult::success(image_path_str, filename);
    }

    let wl = run_output("wl-paste", &["--type", "image/png"]);
    if let Some(bytes) = wl
        && !bytes.is_empty()
        && fs::write(&image_path, bytes).is_ok()
    {
        return ClipboardImageResult::success(image_path_str, filename);
    }

    ClipboardImageResult::failure("No image found in clipboard or failed to read")
}

pub fn has_clipboard_image() -> bool {
    if cfg!(target_os = "macos") {
        has_image_macos()
    } else if cfg!(target_os = "linux") {
        has_image_linux()
    } else {
        false
    }
}

pub fn read_clipboard_image() -> ClipboardImageResult {
    if cfg!(target_os = "macos") {
        read_image_macos()
    } else if cfg!(target_os = "linux") {
        read_image_linux()
    } else {
        ClipboardImageResult::failure(format!(
            "Unsupported platform: {}",
            std::env::consts::OS
        ))
    }
}

fn single_line_path(text: &str) -> Option<String> {
    if text.contains('\n') || text.contains('\r') {
        return None;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let decoded = match trimmed.strip_prefix("file://") {
        Some(rest) => percent_decode(rest),
        None => trimmed.to_string(),
    };
    if decoded.contains("://") {
        return None;
    }
    let mut result = decoded;
    if (result.starts_with('"') && result.ends_with('"'))
        || (result.starts_with('\'') && result.ends_with('\''))
    {
        result = result[1..result.len() - 1].to_string();
    }
    Some(result)
}

pub fn get_file_or_folder_path_from_text(
    text: &str,
    cwd: &str,
) -> Option<(String, bool)> {
    let trimmed = single_line_path(text)?;
    let resolved = resolve_file_path(&trimmed, cwd);
    let path = Path::new(&resolved);
    if !path.exists() {
        return None;
    }
    if is_image_file(&resolved) {
        return None;
    }
    let metadata = fs::metadata(path).ok()?;
    Some((resolved, metadata.is_dir()))
}

pub fn get_image_file_path_from_text(text: &str, cwd: &str) -> Option<String> {
    let trimmed = single_line_path(text)?;
    let resolved = resolve_file_path(&trimmed, cwd);
    if !Path::new(&resolved).exists() {
        return None;
    }
    if !is_image_file(&resolved) {
        return None;
    }
    Some(resolved)
}

fn read_clipboard_file_path_macos() -> Option<String> {
    let info = run_stdout_string("osascript", &["-e", "clipboard info"])?;
    if !info.contains("«class furl»") && !info.contains("public.file-url") {
        return None;
    }
    let script = r#"
      try
        set theFile to the clipboard as «class furl»
        return POSIX path of theFile
      on error
        return ""
      end try
    "#;
    let output = run_stdout_string("osascript", &["-e", script])?;
    let file_path = output.trim().to_string();
    if !file_path.is_empty() && Path::new(&file_path).exists() {
        return Some(file_path);
    }
    None
}

fn read_clipboard_file_path_linux() -> Option<String> {
    let output = run_stdout_string(
        "xclip",
        &["-selection", "clipboard", "-t", "text/uri-list", "-o"],
    )
    .or_else(|| run_stdout_string("wl-paste", &["--type", "text/uri-list"]))?;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("file://") {
            let file_path = percent_decode(rest);
            if Path::new(&file_path).exists() {
                return Some(file_path);
            }
        }
    }
    None
}

pub fn read_clipboard_file_path() -> Option<String> {
    if cfg!(target_os = "macos") {
        read_clipboard_file_path_macos()
    } else if cfg!(target_os = "linux") {
        read_clipboard_file_path_linux()
    } else {
        None
    }
}

pub fn read_clipboard_image_file_path() -> Option<String> {
    let file_path = read_clipboard_file_path()?;
    if is_image_file(&file_path) {
        Some(file_path)
    } else {
        None
    }
}

const LINUX_TEXT_READERS: [(&str, &[&str]); 3] = [
    ("xclip", &["-selection", "clipboard", "-o"]),
    ("xsel", &["--clipboard", "--output"]),
    ("wl-paste", &["--no-newline", "--type", "text/plain"]),
];

fn trim_trailing_newlines(text: &str) -> String {
    text.trim_end_matches('\n').to_string()
}

pub fn read_clipboard_text() -> Option<String> {
    if cfg!(target_os = "macos") {
        let output = run_stdout_string("pbpaste", &[])?;
        return Some(trim_trailing_newlines(&output));
    }
    if cfg!(target_os = "linux") {
        for (command, args) in LINUX_TEXT_READERS {
            if let Some(output) = run_stdout_string(command, args) {
                let trimmed = trim_trailing_newlines(&output);
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
        return None;
    }
    None
}
