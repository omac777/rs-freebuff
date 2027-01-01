//! Image display size calculations.
//! Ported from `cli/src/utils/image-display.ts`.

const CELL_ASPECT_RATIO: f64 = 2.0;
const PIXELS_PER_CELL: f64 = 15.0;
const MAX_DISPLAY_WIDTH: i64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplaySizeInput {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub available_width: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplaySize {
    pub width: i64,
    pub height: i64,
}

pub fn calculate_display_size(input: &DisplaySizeInput) -> DisplaySize {
    let max_width = (input.available_width - 4).clamp(1, MAX_DISPLAY_WIDTH);

    let (Some(width), Some(height)) = (input.width, input.height) else {
        return fallback_size(max_width);
    };
    if width == 0 || height == 0 {
        return fallback_size(max_width);
    }

    let aspect_ratio = f64::from(width) / f64::from(height);
    let natural_cell_width = (f64::from(width) / PIXELS_PER_CELL).ceil() as i64;
    let display_width = natural_cell_width.min(max_width).max(1);
    let display_height = ((display_width as f64 / aspect_ratio) / CELL_ASPECT_RATIO)
        .floor()
        .max(1.0) as i64;

    DisplaySize {
        width: display_width,
        height: display_height,
    }
}

fn fallback_size(max_width: i64) -> DisplaySize {
    let fallback_width = ((max_width as f64) * 0.5).floor().max(1.0) as i64;
    let fallback_height = ((fallback_width as f64) / CELL_ASPECT_RATIO)
        .floor()
        .max(1.0) as i64;
    DisplaySize {
        width: fallback_width,
        height: fallback_height,
    }
}
