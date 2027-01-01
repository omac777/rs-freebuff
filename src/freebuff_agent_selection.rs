//! Root agent selection for Freebuff CLI turns.
//!
//! Port of `cli/src/utils/freebuff-agent-selection.ts`. The CLI harness is
//! locked to base3.

use crate::bundled_agents::{
    FREEBUFF_CLI_CATALOG_ROOT_AGENT_ID, agent_id_for_model,
};
use crate::freebuff_catalog_store::FreebuffModelDirectory;

pub const CLI_HARNESS: &str = "base3";

/// Root agent id for a plain model id.
pub fn get_freebuff_cli_agent_id_for_model(model: &str) -> String {
    if CLI_HARNESS == "base3" {
        agent_id_for_model(model)
    } else {
        crate::bundled_base2::base2_agent_id_for_model(model)
    }
}

/// Root agent id for a selection; catalog keys use the shared catalog root.
pub fn get_freebuff_cli_agent_id_for_selection(
    directory: &FreebuffModelDirectory,
    selection: &str,
) -> String {
    let is_catalog_key = directory
        .row(Some(selection))
        .is_some_and(|row| row.key == selection);
    if is_catalog_key {
        FREEBUFF_CLI_CATALOG_ROOT_AGENT_ID.to_string()
    } else {
        get_freebuff_cli_agent_id_for_model(selection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_base3_root() {
        assert_eq!(
            get_freebuff_cli_agent_id_for_model(
                crate::bundled_agents::FREEBUFF_DEEPSEEK_V4_FLASH_MODEL_ID
            ),
            "base3-free-deepseek-flash"
        );
        let directory = FreebuffModelDirectory::compiled();
        assert_eq!(
            get_freebuff_cli_agent_id_for_selection(&directory, "unknown/model"),
            "base2-free"
        );
    }
}
