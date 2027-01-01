//! Python-style integer range helper.
//!
//! Port of `cli/src/utils/arrays.ts`.

/// Python-style range. With `None` for `stop`, `start` becomes the stop
/// value and the range starts at zero.
pub fn range(start: i64, stop: Option<i64>, step: i64) -> Result<Vec<i64>, String> {
    if step == 0 {
        return Err("Step cannot be zero".to_string());
    }
    let (start, stop) = match stop {
        Some(stop) => (start, stop),
        None => (0, start),
    };
    let mut out = Vec::new();
    if step > 0 {
        let mut value = start;
        while value < stop {
            out.push(value);
            match value.checked_add(step) {
                Some(next) => value = next,
                None => break,
            }
        }
    } else {
        let mut value = start;
        while value > stop {
            out.push(value);
            match value.checked_add(step) {
                Some(next) => value = next,
                None => break,
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(range(5, None, 1).unwrap(), vec![0, 1, 2, 3, 4]);
        assert_eq!(range(0, Some(6), 2).unwrap(), vec![0, 2, 4]);
        assert_eq!(range(3, Some(0), -1).unwrap(), vec![3, 2, 1]);
        assert!(range(0, Some(3), 0).is_err());
    }
}
