//! Text wrapping and visual line measurement for the input box.
//!
//! Port of `cli/src/utils/text-layout.ts`.

pub fn char_width(ch: char) -> usize {
    let code = ch as u32;
    if code == 0 {
        return 0;
    }
    if code < 0x20 || (0x7f..0xa0).contains(&code) {
        return 0;
    }
    // Combining marks and zero-width joiners.
    if (0x0300..=0x036f).contains(&code)
        || (0x200b..=0x200f).contains(&code)
        || (0xfe00..=0xfe0f).contains(&code)
        || code == 0xfeff
    {
        return 0;
    }
    // East Asian wide and emoji ranges.
    if (0x1100..=0x115f).contains(&code)
        || (0x2e80..=0xa4cf).contains(&code)
        || (0xac00..=0xd7a3).contains(&code)
        || (0xf900..=0xfaff).contains(&code)
        || (0xfe30..=0xfe4f).contains(&code)
        || (0xff00..=0xff60).contains(&code)
        || (0xffe0..=0xffe6).contains(&code)
        || (0x1f300..=0x1faff).contains(&code)
        || (0x20000..=0x3fffd).contains(&code)
    {
        return 2;
    }
    1
}

pub fn string_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

fn split_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut current_is_whitespace: Option<bool> = None;
    for ch in text.chars() {
        let is_whitespace = ch.is_whitespace();
        match current_is_whitespace {
            Some(kind) if kind == is_whitespace => current.push(ch),
            Some(_) => {
                tokens.push(std::mem::take(&mut current));
                current.push(ch);
                current_is_whitespace = Some(is_whitespace);
            }
            None => {
                current.push(ch);
                current_is_whitespace = Some(is_whitespace);
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn append_measure_segment(
    segment: &str,
    flush_before_oversize: bool,
    cols: usize,
    lines: &mut usize,
    current: &mut usize,
) {
    if segment.is_empty() {
        return;
    }
    let segment_width = string_width(segment);
    if segment_width > cols {
        if flush_before_oversize && *current > 0 {
            *lines += 1;
            *current = 0;
        }
        let mut acc = 0usize;
        for ch in segment.chars() {
            let width = char_width(ch);
            if acc + width > cols {
                *lines += 1;
                acc = 0;
            }
            acc += width;
        }
        *current = acc;
        return;
    }
    if *current + segment_width > cols {
        *lines += 1;
        *current = 0;
    }
    *current += segment_width;
}

fn measure_lines(text: &str, cols: usize) -> usize {
    if text.is_empty() {
        return 1;
    }
    let mut lines = 1usize;
    let mut current = 0usize;
    for token in split_tokens(text) {
        if token.is_empty() {
            continue;
        }
        if token.contains('\n') {
            let parts: Vec<&str> = token.split('\n').collect();
            for (index, part) in parts.iter().enumerate() {
                append_measure_segment(part, false, cols, &mut lines, &mut current);
                if index + 1 < parts.len() {
                    lines += 1;
                    current = 0;
                }
            }
            continue;
        }
        append_measure_segment(&token, true, cols, &mut lines, &mut current);
    }
    lines
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VisualLines {
    pub lines: Vec<String>,
    pub has_more: bool,
}

fn push_visual_line(lines: &mut Vec<String>, current: &mut String, current_width: &mut usize) {
    lines.push(std::mem::take(current));
    *current_width = 0;
}

fn append_visual_segment(
    segment: &str,
    cols: usize,
    lines: &mut Vec<String>,
    current: &mut String,
    current_width: &mut usize,
) {
    if segment.is_empty() {
        return;
    }
    let segment_width = string_width(segment);
    if segment_width > cols {
        for ch in segment.chars() {
            let width = char_width(ch);
            if *current_width + width > cols {
                push_visual_line(lines, current, current_width);
            }
            current.push(ch);
            *current_width += width;
        }
        return;
    }
    if *current_width + segment_width > cols {
        push_visual_line(lines, current, current_width);
    }
    current.push_str(segment);
    *current_width += segment_width;
}

/// Last `n` visual lines of `text` wrapped at `cols` columns.
pub fn get_last_n_visual_lines(text: &str, cols: usize, n: usize) -> VisualLines {
    if n == 0 || cols == 0 {
        return VisualLines::default();
    }
    if text.is_empty() {
        return VisualLines::default();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;
    for token in split_tokens(text) {
        if token.is_empty() {
            continue;
        }
        if token.contains('\n') {
            let parts: Vec<&str> = token.split('\n').collect();
            for (index, part) in parts.iter().enumerate() {
                append_visual_segment(
                    part,
                    cols,
                    &mut lines,
                    &mut current,
                    &mut current_width,
                );
                if index + 1 < parts.len() {
                    push_visual_line(&mut lines, &mut current, &mut current_width);
                }
            }
            continue;
        }
        append_visual_segment(
            &token,
            cols,
            &mut lines,
            &mut current,
            &mut current_width,
        );
    }
    if !current.is_empty() || lines.is_empty() {
        push_visual_line(&mut lines, &mut current, &mut current_width);
    }
    let has_more = lines.len() > n;
    let last_lines = lines[lines.len() - n..].to_vec();
    VisualLines {
        lines: last_lines,
        has_more,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputLayoutMetrics {
    pub height_lines: usize,
    pub gutter_enabled: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct InputLayoutParams<'a> {
    pub layout_content: &'a str,
    pub cursor_probe: &'a str,
    pub cols: usize,
    pub max_height: usize,
    pub min_height: Option<usize>,
}

/// Compute input box height and gutter state.
pub fn compute_input_layout_metrics(params: InputLayoutParams<'_>) -> InputLayoutMetrics {
    let safe_max_height = params.max_height.max(1);
    let effective_min_height = params
        .min_height
        .unwrap_or(1)
        .max(1)
        .min(safe_max_height);
    let total_lines = measure_lines(params.layout_content, params.cols);
    let cursor_lines = measure_lines(params.cursor_probe, params.cols);
    let gutter_enabled =
        total_lines == 2 && cursor_lines == 2 && total_lines < safe_max_height;
    let raw_height = (total_lines + usize::from(gutter_enabled)).min(safe_max_height);
    let height_lines = effective_min_height.max(raw_height);
    InputLayoutMetrics {
        height_lines,
        gutter_enabled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_and_tails_visual_lines() {
        assert_eq!(string_width("ab"), 2);
        assert_eq!(measure_lines("", 10), 1);
        assert_eq!(measure_lines("hello world", 5), 2);
        let tail = get_last_n_visual_lines("one\ntwo\nthree", 20, 2);
        assert_eq!(tail.lines, vec!["two".to_string(), "three".to_string()]);
        assert!(tail.has_more);
        let metrics = compute_input_layout_metrics(InputLayoutParams {
            layout_content: "a\nb",
            cursor_probe: "a\nb",
            cols: 20,
            max_height: 5,
            min_height: None,
        });
        assert_eq!(metrics.height_lines, 3);
        assert!(metrics.gutter_enabled);
    }
}
