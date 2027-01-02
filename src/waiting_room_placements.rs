//! Available canonical waiting-room inventory.
//! Ported from `common/src/ads/waiting-room-placements.ts`.

use crate::placement_registry::placement_slots;

pub const WAITING_ROOM_MIN_CARD_WIDTH: i64 = 60;

/// Available canonical waiting-room inventory, in catalog order.
pub fn waiting_room_placement_ids() -> Vec<String> {
    placement_slots()
        .iter()
        .filter(|slot| slot.available && slot.surface == "waiting_room")
        .map(|slot| slot.id.to_string())
        .collect()
}

/// The exact canonical prefix that can fit in the landing-screen ad row.
pub fn visible_waiting_room_placement_ids(terminal_width: i64) -> Vec<String> {
    let ids = waiting_room_placement_ids();
    let available_width = terminal_width - 2;
    let floor = ((available_width as f64) / (WAITING_ROOM_MIN_CARD_WIDTH as f64)).floor();
    let count = ids.len().min(floor.max(1.0) as usize);
    ids.into_iter().take(count).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_ids_take_a_width_bounded_prefix() {
        let ids = waiting_room_placement_ids();
        assert_eq!(
            ids,
            vec![
                "Waiting-Room-1-CLI".to_string(),
                "Waiting-Room-2-CLI".to_string(),
                "Waiting-Room-3-CLI".to_string(),
                "Waiting-Room-4-CLI".to_string(),
            ]
        );
        assert_eq!(visible_waiting_room_placement_ids(10).len(), 1);
        assert_eq!(visible_waiting_room_placement_ids(62).len(), 1);
        assert_eq!(visible_waiting_room_placement_ids(122).len(), 2);
        assert_eq!(visible_waiting_room_placement_ids(1000).len(), 4);
    }
}
