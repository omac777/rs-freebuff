//! AI SDK warning filtering.
//!
//! Port of `cli/src/utils/ai-sdk-warnings.ts`.

use std::collections::BTreeSet;

use serde_json::{Value, json};

const MAX_REMEMBERED_WARNINGS: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct AiSdkWarning {
    pub warning_type: String,
    pub feature: Option<String>,
    pub extra: Value,
}

impl AiSdkWarning {
    pub fn is_v2_compatibility_notice(&self) -> bool {
        self.warning_type == "compatibility" && self.feature.as_deref() == Some("specificationVersion")
    }

    fn to_json(&self) -> Value {
        let mut object = match self.extra.clone() {
            Value::Object(object) => object,
            _ => serde_json::Map::new(),
        };
        object.insert("type".to_string(), Value::String(self.warning_type.clone()));
        if let Some(feature) = &self.feature {
            object.insert("feature".to_string(), Value::String(feature.clone()));
        }
        Value::Object(object)
    }
}

#[derive(Debug, Clone, Default)]
pub struct AiSdkWarningOptions {
    pub provider: String,
    pub model: String,
    pub warnings: Vec<AiSdkWarning>,
}

#[derive(Debug, Default)]
pub struct AiSdkWarningFilter {
    seen: BTreeSet<String>,
}

impl AiSdkWarningFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep only fresh warnings, dropping the v2 compatibility notice.
    pub fn filter(&mut self, options: AiSdkWarningOptions) -> Option<AiSdkWarningOptions> {
        let fresh: Vec<AiSdkWarning> = options
            .warnings
            .into_iter()
            .filter(|warning| {
                if warning.is_v2_compatibility_notice() {
                    return false;
                }
                let key = serde_json::to_string(&json!([
                    options.provider,
                    options.model,
                    warning.to_json()
                ]))
                .unwrap_or_default();
                if self.seen.contains(&key) {
                    return false;
                }
                if self.seen.len() >= MAX_REMEMBERED_WARNINGS {
                    self.seen.clear();
                }
                self.seen.insert(key);
                true
            })
            .collect();
        if fresh.is_empty() {
            return None;
        }
        Some(AiSdkWarningOptions {
            provider: options.provider,
            model: options.model,
            warnings: fresh,
        })
    }
}

pub fn create_ai_sdk_warning_filter(
    mut log: impl FnMut(AiSdkWarningOptions),
) -> impl FnMut(AiSdkWarningOptions) {
    let mut filter = AiSdkWarningFilter::new();
    move |options| {
        if let Some(options) = filter.filter(options) {
            log(options);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_v2_notice_and_duplicates() {
        let logged = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = logged.clone();
        let mut filter = create_ai_sdk_warning_filter(move |options| {
            sink.borrow_mut().push(options);
        });
        let warning = AiSdkWarning {
            warning_type: "other".into(),
            feature: None,
            extra: json!({}),
        };
        let v2 = AiSdkWarning {
            warning_type: "compatibility".into(),
            feature: Some("specificationVersion".into()),
            extra: json!({}),
        };
        filter(AiSdkWarningOptions {
            provider: "p".into(),
            model: "m".into(),
            warnings: vec![warning.clone(), v2],
        });
        filter(AiSdkWarningOptions {
            provider: "p".into(),
            model: "m".into(),
            warnings: vec![warning],
        });
        assert_eq!(logged.borrow().len(), 1);
    }
}
