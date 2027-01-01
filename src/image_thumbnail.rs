//! Image thumbnail pixel extraction.
//! Ported from `cli/src/utils/image-thumbnail.ts`.

use std::io::Cursor;
use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageFormat, Rgba};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThumbnailPixel {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailData {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<Vec<ThumbnailPixel>>,
}

pub fn extract_thumbnail_colors_from_bytes(
    bytes: &[u8],
    target_width: u32,
    target_height: u32,
) -> Option<ThumbnailData> {
    if target_width == 0 || target_height == 0 {
        return None;
    }
    let image = image::load_from_memory(bytes).ok()?;
    Some(thumbnail_from_image(&image, target_width, target_height))
}

pub fn extract_thumbnail_colors(
    image_path: &Path,
    target_width: u32,
    target_height: u32,
) -> Option<ThumbnailData> {
    if target_width == 0 || target_height == 0 {
        return None;
    }
    let bytes = std::fs::read(image_path).ok()?;
    extract_thumbnail_colors_from_bytes(&bytes, target_width, target_height)
}

fn thumbnail_from_image(
    image: &DynamicImage,
    target_width: u32,
    target_height: u32,
) -> ThumbnailData {
    let resized_height = target_height * 2;
    let resized = image
        .resize_exact(target_width, resized_height, FilterType::Triangle)
        .to_rgba8();
    let width = resized.width();
    let height = resized.height();
    let mut pixels = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let Rgba([r, g, b, _]) = *resized.get_pixel(x, y);
            row.push(ThumbnailPixel { r, g, b });
        }
        pixels.push(row);
    }
    ThumbnailData {
        width,
        height,
        pixels,
    }
}

pub fn rgb_to_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Encode image bytes as PNG. Used by tests and preview helpers.
pub fn decode_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let image = image::load_from_memory(bytes).ok()?;
    Some(image.dimensions())
}

/// Transcode an arbitrary supported image into PNG bytes.
pub fn transcode_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory(bytes).ok()?;
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}
