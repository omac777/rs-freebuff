//! Cursor movement across wrapped visual lines.
//!
//! Port of `cli/src/utils/word-wrap-utils.ts`.

fn line_index_for(line_starts: &[usize], cursor_position: usize) -> Option<usize> {
    line_starts
        .iter()
        .rposition(|start| *start <= cursor_position)
}

fn cursor_up(line_starts: &[usize], cursor_position: usize, desired_index: usize) -> usize {
    let Some(line_index) = line_index_for(line_starts, cursor_position) else {
        return 0;
    };
    if line_index == 0 {
        return 0;
    }
    let prev_line_start = line_starts[line_index - 1];
    let prev_line_end_exclusive = line_starts[line_index].saturating_sub(1);
    prev_line_end_exclusive.min(prev_line_start + desired_index)
}

fn cursor_down(line_starts: &[usize], cursor_position: usize, desired_index: usize) -> usize {
    let Some(line_index) = line_index_for(line_starts, cursor_position) else {
        return usize::MAX;
    };
    if line_index + 1 >= line_starts.len() {
        return usize::MAX;
    }
    let next_next = line_starts
        .get(line_index + 2)
        .map(|start| start.saturating_sub(1))
        .unwrap_or(usize::MAX);
    next_next.min(line_starts[line_index + 1].saturating_add(desired_index))
}

/// Move the cursor up or down between wrapped lines.
/// Returns `usize::MAX` when there is no line below (Infinity in the reference).
pub fn calculate_new_cursor_position(
    cursor_position: usize,
    line_starts: &[usize],
    desired_index: usize,
    direction: &str,
) -> Result<usize, String> {
    match direction {
        "up" => Ok(cursor_up(line_starts, cursor_position, desired_index)),
        "down" => Ok(cursor_down(line_starts, cursor_position, desired_index)),
        other => Err(format!("Invalid direction: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_between_lines() {
        let starts = vec![0, 5, 10, 15];
        assert_eq!(
            calculate_new_cursor_position(7, &starts, 2, "up").unwrap(),
            2
        );
        assert_eq!(
            calculate_new_cursor_position(7, &starts, 2, "down").unwrap(),
            12
        );
        assert_eq!(
            calculate_new_cursor_position(17, &starts, 2, "down").unwrap(),
            usize::MAX
        );
    }
}
