//! Numeric helpers.
//!
//! Port of `cli/src/utils/math.ts`.

pub fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps() {
        assert_eq!(clamp(5.0, 1.0, 4.0), 4.0);
        assert_eq!(clamp(-2.0, 1.0, 4.0), 1.0);
        assert_eq!(clamp(2.0, 1.0, 4.0), 2.0);
    }
}
