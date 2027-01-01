//! Network validation error helpers.
//!
//! Port of `cli/src/utils/validation-error-helpers.ts`.

pub const NETWORK_ERROR_ID: &str = "network_error";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationErrorItem {
    pub id: String,
    pub message: String,
}

pub fn filter_network_errors(errors: &[ValidationErrorItem]) -> Vec<ValidationErrorItem> {
    errors
        .iter()
        .filter(|error| error.id != NETWORK_ERROR_ID)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_network_errors() {
        let errors = vec![
            ValidationErrorItem {
                id: NETWORK_ERROR_ID.into(),
                message: "down".into(),
            },
            ValidationErrorItem {
                id: "bad_tool".into(),
                message: "bad".into(),
            },
        ];
        let kept = filter_network_errors(&errors);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id, "bad_tool");
    }
}
