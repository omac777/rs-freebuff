//! Chat scroll acceleration.
//!
//! Port of `cli/src/utils/chat-scroll-accel.ts`.

use std::collections::BTreeMap;

const ENVIRONMENT_TYPE_VARS: [&str; 6] = [
    "TERM_PROGRAM",
    "TERMINAL_EMULATOR",
    "TERM",
    "EDITOR",
    "ZED_TERM",
    "ZED_SHELL",
];
const ENVIRONMENTS: [&str; 3] = ["zed", "ghostty", "vscode"];

#[derive(Debug, Clone, PartialEq)]
pub struct ScrollEnvironment {
    pub kind: String,
    pub multiplier: f64,
}

/// Resolve the scroll environment and multiplier from the environment.
pub fn resolve_scroll_environment(env: &BTreeMap<String, String>) -> ScrollEnvironment {
    let mut multiplier = env
        .get("CODEBUFF_SCROLL_MULTIPLIER")
        .and_then(|value| value.trim().parse::<f64>().ok())
        .unwrap_or(1.0);
    if multiplier.is_nan() {
        multiplier = 1.0;
    }
    for hint_var in ENVIRONMENT_TYPE_VARS {
        if let Some(value) = env.get(hint_var) {
            for environment in ENVIRONMENTS {
                if value.contains(environment) {
                    return ScrollEnvironment {
                        kind: environment.to_string(),
                        multiplier,
                    };
                }
            }
        }
    }
    ScrollEnvironment {
        kind: "default".to_string(),
        multiplier,
    }
}

fn environment_multiplier(kind: &str) -> f64 {
    match kind {
        "zed" => 0.5,
        _ => 1.0,
    }
}

/// Constant-speed scroll acceleration per tick.
#[derive(Debug, Clone, PartialEq)]
pub struct ConstantScrollAccel {
    multiplier: f64,
    buffer: f64,
}

impl ConstantScrollAccel {
    pub fn new(multiplier: Option<f64>) -> Self {
        Self {
            multiplier: multiplier.unwrap_or(1.0),
            buffer: 0.0,
        }
    }

    pub fn tick(&mut self) -> f64 {
        self.buffer += self.multiplier;
        let rows = if self.buffer > 0.0 {
            self.buffer.floor()
        } else {
            self.buffer.ceil()
        };
        self.buffer -= rows;
        rows
    }

    pub fn reset(&mut self) {
        self.buffer = 0.0;
    }
}

/// Create the chat scroll acceleration from the current environment.
pub fn create_chat_scroll_acceleration_from_env(
    env: &BTreeMap<String, String>,
) -> ConstantScrollAccel {
    let environment = resolve_scroll_environment(env);
    ConstantScrollAccel::new(Some(
        environment_multiplier(&environment.kind) * environment.multiplier,
    ))
}

pub fn create_chat_scroll_acceleration() -> ConstantScrollAccel {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    create_chat_scroll_acceleration_from_env(&env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_and_resets() {
        let mut accel = ConstantScrollAccel::new(Some(0.5));
        assert_eq!(accel.tick(), 0.0);
        assert_eq!(accel.tick(), 1.0);
        accel.reset();
        let env = BTreeMap::from([("TERM_PROGRAM".to_string(), "zed".to_string())]);
        assert_eq!(resolve_scroll_environment(&env).kind, "zed");
        assert_eq!(create_chat_scroll_acceleration_from_env(&env), ConstantScrollAccel::new(Some(0.5)));
    }
}
