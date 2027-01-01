//! Build SDK-ready image content from pending attachments and inline paths.
//! Ported from `cli/src/utils/image-processor.ts`.

use serde_json::{Value, json};

use crate::image_handler::{extract_image_paths, process_image_file};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessedImageData {
    pub base64: String,
    pub media_type: String,
}

#[derive(Debug, Clone, Default)]
pub struct PendingImageAttachment {
    pub path: String,
    pub filename: String,
    pub size: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub status: String,
    pub processed_image: Option<ProcessedImageData>,
}

impl PendingImageAttachment {
    pub fn new(path: impl Into<String>, filename: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            filename: filename.into(),
            status: "ready".to_string(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentSummary {
    pub path: String,
    pub filename: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessedImagePart {
    pub image: String,
    pub media_type: String,
    pub filename: Option<String>,
    pub size: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub path: String,
}

impl ProcessedImagePart {
    fn to_content_json(&self) -> Value {
        json!({ "type": "image", "image": self.image, "mediaType": self.media_type })
    }
}

pub struct ProcessImagesResult {
    pub attachments: Vec<AttachmentSummary>,
    pub message_content: Option<Vec<Value>>,
}

pub async fn process_images_for_message(
    content: &str,
    pending_images: &[PendingImageAttachment],
    project_root: &str,
) -> ProcessImagesResult {
    let attachments: Vec<AttachmentSummary> = pending_images
        .iter()
        .map(|img| AttachmentSummary {
            path: img.path.clone(),
            filename: img.filename.clone(),
            size: img.size,
        })
        .collect();

    let mut valid_parts: Vec<ProcessedImagePart> = Vec::new();
    let mut pending_paths: Vec<String> = Vec::new();

    for img in pending_images {
        pending_paths.push(img.path.clone());
        if let Some(processed) = &img.processed_image {
            valid_parts.push(ProcessedImagePart {
                image: processed.base64.clone(),
                media_type: processed.media_type.clone(),
                filename: Some(img.filename.clone()),
                size: img.size,
                width: img.width,
                height: img.height,
                path: img.path.clone(),
            });
        } else if img.status == "ready" {
            let result = process_image_file(&img.path, project_root).await;
            if result.success
                && let Some(part) = result.image_part
            {
                valid_parts.push(ProcessedImagePart {
                    image: part.image,
                    media_type: part.media_type,
                    filename: part.filename,
                    size: part.size.map(|size| size as u64),
                    width: part.width,
                    height: part.height,
                    path: img.path.clone(),
                });
            }
        }
    }

    for image_path in extract_image_paths(content) {
        if pending_paths.iter().any(|p| p == &image_path) {
            continue;
        }
        let result = process_image_file(&image_path, project_root).await;
        if result.success
            && let Some(part) = result.image_part
        {
            valid_parts.push(ProcessedImagePart {
                image: part.image,
                media_type: part.media_type,
                filename: part.filename,
                size: part.size.map(|size| size as u64),
                width: part.width,
                height: part.height,
                path: image_path,
            });
        }
    }

    let message_content = if valid_parts.is_empty() {
        None
    } else {
        Some(valid_parts.iter().map(ProcessedImagePart::to_content_json).collect())
    };

    ProcessImagesResult {
        attachments,
        message_content,
    }
}
