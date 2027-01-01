//! Generic object helpers over JSON values.
//! Ported from `common/src/util/object.ts`.

use serde_json::{Map, Value};

pub fn remove_undefined_props(value: &Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(object.clone()),
        other => other.clone(),
    }
}

pub fn remove_null_or_undefined_props(value: &Value, exceptions: &[&str]) -> Value {
    let Value::Object(object) = value else {
        return value.clone();
    };
    let mut out = Map::new();
    for (key, item) in object {
        if (!item.is_null()) || exceptions.contains(&key.as_str()) {
            out.insert(key.clone(), item.clone());
        }
    }
    Value::Object(out)
}

fn numeric_map(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

pub fn add_objects(left: &Value, right: &Value) -> Value {
    let left = numeric_map(left);
    let right = numeric_map(right);
    let mut out = Map::new();
    for (key, value) in &left {
        let a = value.as_f64().unwrap_or(0.0);
        let b = right.get(key).and_then(Value::as_f64).unwrap_or(0.0);
        out.insert(key.clone(), number(a + b));
    }
    for (key, value) in &right {
        if !out.contains_key(key) {
            let b = value.as_f64().unwrap_or(0.0);
            out.insert(key.clone(), number(b));
        }
    }
    Value::Object(out)
}

pub fn subtract_objects(left: &Value, right: &Value) -> Value {
    let left = numeric_map(left);
    let right = numeric_map(right);
    let mut out = Map::new();
    for (key, value) in &left {
        let a = value.as_f64().unwrap_or(0.0);
        let b = right.get(key).and_then(Value::as_f64).unwrap_or(0.0);
        out.insert(key.clone(), number(a - b));
    }
    for (key, value) in &right {
        if !out.contains_key(key) {
            let b = value.as_f64().unwrap_or(0.0);
            out.insert(key.clone(), number(-b));
        }
    }
    Value::Object(out)
}

fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value >= 0.0 && value <= u64::MAX as f64 {
        Value::from(value as u64)
    } else {
        Value::from(value)
    }
}

pub fn has_changes(value: &Value, partial: &Value) -> bool {
    let Some(partial_object) = partial.as_object() else {
        return false;
    };
    let empty = Map::new();
    let value_object = value.as_object().unwrap_or(&empty);
    let mut current = Map::new();
    for key in partial_object.keys() {
        if let Some(item) = value_object.get(key) {
            current.insert(key.clone(), item.clone());
        }
    }
    current != *partial_object
}

pub fn has_significant_deep_changes(value: &Value, partial: &Value, epsilon: f64) -> bool {
    fn compare(current: Option<&Value>, partial: &Value, epsilon: f64) -> bool {
        let Some(current) = current else {
            return true;
        };
        if let (Some(a), Some(b)) = (current.as_f64(), partial.as_f64()) {
            return (a - b).abs() > epsilon;
        }
        if current.is_object() && partial.is_object() {
            return has_significant_deep_changes(current, partial, epsilon);
        }
        current != partial
    }
    let Some(partial_object) = partial.as_object() else {
        return false;
    };
    for (key, partial_value) in partial_object {
        let current = value.get(key);
        if compare(current, partial_value, epsilon) {
            return true;
        }
    }
    false
}

pub fn filter_object(value: &Value, predicate: &dyn Fn(&Value, &str) -> bool) -> Value {
    let Some(object) = value.as_object() else {
        return value.clone();
    };
    let mut out = Map::new();
    for (key, item) in object {
        if predicate(item, key) {
            out.insert(key.clone(), item.clone());
        }
    }
    Value::Object(out)
}

pub fn assert_condition(condition: bool, message: &str) {
    if !condition {
        panic!("Assertion failed: {message}");
    }
}
