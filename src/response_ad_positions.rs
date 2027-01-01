//! Ad placement positions inside a streamed assistant response.
//! Ported from `common/src/util/response-ad-positions.ts`.

pub const RESPONSE_AD_FIRST_NODE_COUNT: i64 = 2;
pub const RESPONSE_AD_NODE_STEP: i64 = 3;
pub const RESPONSE_AD_END_SLOT_COUNT: i64 = 1;
pub const RESPONSE_AD_END_MIN_NODE_COUNT: i64 = RESPONSE_AD_FIRST_NODE_COUNT + 1;

pub fn response_ad_slot_count(
    node_count: i64,
    step: Option<i64>,
    first_ad_after_nodes: Option<i64>,
) -> i64 {
    let step = step.unwrap_or(RESPONSE_AD_NODE_STEP).max(1);
    let first = first_ad_after_nodes
        .unwrap_or(RESPONSE_AD_FIRST_NODE_COUNT)
        .max(1);
    ((node_count - first - 1).div_euclid(step) + 1).max(0)
}

pub fn response_ad_node_positions(
    node_count: i64,
    ad_count: i64,
    step: Option<i64>,
    first_ad_after_nodes: Option<i64>,
) -> Vec<i64> {
    let step = step.unwrap_or(RESPONSE_AD_NODE_STEP).max(1);
    let first = first_ad_after_nodes
        .unwrap_or(RESPONSE_AD_FIRST_NODE_COUNT)
        .max(1);
    let eligible = ad_count
        .max(0)
        .min(response_ad_slot_count(node_count, Some(step), Some(first)));
    (0..eligible)
        .map(|index| first - 1 + index * step)
        .collect()
}

pub fn response_ad_end_slot_count(node_count: i64, is_complete: bool) -> i64 {
    if is_complete && node_count >= RESPONSE_AD_END_MIN_NODE_COUNT {
        RESPONSE_AD_END_SLOT_COUNT
    } else {
        0
    }
}
