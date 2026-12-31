//! Context token calibration and recount helpers. Ported from
//! `packages/agent-runtime/src/util/context-token-count.ts`.

use serde_json::Value;

use crate::agent_state::{AgentState, ContextTokenBaseline};
use crate::token_counter::{count_tokens, count_tokens_json, count_tokens_messages};

/// The calibration's bounds.
const MIN_SCALE: f64 = 0.5;
const MAX_SCALE: f64 = 2.5;

/// Freebuff catalog handles (`fbm1.…`) start with this prefix.
const FREEBUFF_MODEL_HANDLE_PREFIX: &str = "fbm1.";

pub fn is_freebuff_model_handle(value: Option<&str>) -> bool {
    value.is_some_and(|value| value.starts_with(FREEBUFF_MODEL_HANDLE_PREFIX))
}

/// Whether a token receipt for `anchor_model` still describes `model`.
pub fn same_context_model(anchor_model: Option<&str>, model: Option<&str>) -> bool {
    anchor_model == model
        || (is_freebuff_model_handle(anchor_model) && is_freebuff_model_handle(model))
}

/// Latest receipt plus the estimated change since it.
pub fn estimate_context_tokens(
    agent_state: &AgentState,
    system_prompt: &str,
    tools_for_token_count: &Value,
    model: Option<&str>,
) -> usize {
    let estimated_tokens = count_tokens_messages(&agent_state.message_history)
        + count_tokens(system_prompt)
        + count_tokens_json(tools_for_token_count);
    let Some(baseline) = &agent_state.context_token_baseline else {
        return estimated_tokens;
    };
    if !same_context_model(Some(&baseline.model), model) {
        return estimated_tokens;
    }
    let scale = baseline.scale.unwrap_or(1.0);
    let adjusted = baseline.tokens as f64
        + (estimated_tokens as f64 - baseline.estimated_tokens as f64) * scale;
    let rounded = adjusted.round();
    if rounded.is_finite() && rounded >= 0.0 {
        rounded as usize
    } else {
        estimated_tokens
    }
}

/// Record one provider usage receipt on the state.
pub fn record_context_usage(
    agent_state: &mut AgentState,
    model: &str,
    input_tokens: f64,
    output_tokens: f64,
    estimated_input_tokens: usize,
    estimated_output_tokens: usize,
) {
    if !input_tokens.is_finite()
        || input_tokens <= 0.0
        || !output_tokens.is_finite()
        || output_tokens < 0.0
    {
        return;
    }
    let scale = if estimated_input_tokens > 0 {
        (input_tokens / estimated_input_tokens as f64).clamp(MIN_SCALE, MAX_SCALE)
    } else {
        1.0
    };
    agent_state.context_token_baseline = Some(ContextTokenBaseline {
        model: model.to_string(),
        tokens: (input_tokens + output_tokens).round() as u64,
        estimated_tokens: (estimated_input_tokens + estimated_output_tokens) as u64,
        scale: Some(scale),
    });
}

/// Refresh the root's displayed context; subagents keep their count.
pub fn recount_context_tokens(
    agent_state: &AgentState,
    system_prompt: &str,
    tools_for_token_count: &Value,
    model: Option<&str>,
) -> usize {
    if agent_state.parent_id.is_some() {
        return agent_state.context_token_count as usize;
    }
    estimate_context_tokens(agent_state, system_prompt, tools_for_token_count, model)
}

/// Carry `context_token_count` across a history edit made after the last recount.
pub fn adjust_context_token_count_for_history_edit(
    context_token_count: usize,
    previous_history: &[Value],
    next_history: &[Value],
    scale: Option<f64>,
) -> usize {
    if previous_history == next_history {
        return context_token_count;
    }
    let delta = ((count_tokens_messages(next_history) as f64
        - count_tokens_messages(previous_history) as f64)
        * scale.unwrap_or(1.0))
    .round();
    (context_token_count as f64 + delta).max(0.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn estimates_without_a_baseline_and_scales_with_one() {
        let mut state = AgentState::new("a");
        state.message_history = vec![json!({"role": "user", "content": [{"type": "text", "text": "hello"}]})];
        let tools = json!([]);
        let bare = estimate_context_tokens(&state, "sys", &tools, Some("m"));
        assert!(bare > 0);
        record_context_usage(&mut state, "m", 200.0, 20.0, 100, 10);
        let reported = estimate_context_tokens(&state, "sys", &tools, Some("m"));
        assert!(reported >= 220);
        // A different model ignores the anchor.
        assert_eq!(estimate_context_tokens(&state, "sys", &tools, Some("other")), bare);
        // Freebuff handles are the same model.
        record_context_usage(&mut state, "fbm1.a", 200.0, 0.0, 100, 0);
        assert!(same_context_model(Some("fbm1.a"), Some("fbm1.b")));
    }

    #[test]
    fn history_edit_adjusts_the_count() {
        let previous = vec![json!({"role": "user", "content": [{"type": "text", "text": "aaaaaa"}]})];
        let next = vec![];
        let adjusted = adjust_context_token_count_for_history_edit(100, &previous, &next, None);
        assert!(adjusted < 100);
    }
}
