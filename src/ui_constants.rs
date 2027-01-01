//! Shared UI constants: colors and border characters.
//!
//! Port of `cli/src/utils/ui-constants.ts`.

pub const INVERTED_CTA_FG: &str = "#10131a";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorderCharacters {
    pub top_left: &'static str,
    pub top_right: &'static str,
    pub bottom_left: &'static str,
    pub bottom_right: &'static str,
    pub horizontal: &'static str,
    pub vertical: &'static str,
    pub top_t: &'static str,
    pub bottom_t: &'static str,
    pub left_t: &'static str,
    pub right_t: &'static str,
    pub cross: &'static str,
}

pub const BORDER_CHARS: BorderCharacters = BorderCharacters {
    top_left: "╭",
    top_right: "╮",
    bottom_left: "╰",
    bottom_right: "╯",
    horizontal: "─",
    vertical: "│",
    top_t: "┬",
    bottom_t: "┴",
    left_t: "├",
    right_t: "┤",
    cross: "┼",
};

pub const DASHED_BORDER_CHARS: BorderCharacters = BorderCharacters {
    top_left: "╭",
    top_right: "╮",
    bottom_left: "╰",
    bottom_right: "╯",
    horizontal: "┄",
    vertical: "┆",
    top_t: "┬",
    bottom_t: "┴",
    left_t: "├",
    right_t: "┤",
    cross: "┼",
};

pub const IMAGE_CARD_BORDER_CHARS: BorderCharacters = BorderCharacters {
    top_left: "┌",
    top_right: "┐",
    bottom_left: "└",
    bottom_right: "┘",
    horizontal: "─",
    vertical: "│",
    top_t: "┬",
    bottom_t: "┴",
    left_t: "├",
    right_t: "┤",
    cross: "┼",
};

pub const PROPOSAL_BORDER_CHARS: BorderCharacters = BorderCharacters {
    top_left: "╭",
    top_right: "╮",
    bottom_left: "╰",
    bottom_right: "╯",
    horizontal: "┈",
    vertical: "┊",
    top_t: "┬",
    bottom_t: "┴",
    left_t: "├",
    right_t: "┤",
    cross: "┼",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_sets() {
        assert_eq!(BORDER_CHARS.top_left, "╭");
        assert_eq!(IMAGE_CARD_BORDER_CHARS.top_left, "┌");
        assert_eq!(PROPOSAL_BORDER_CHARS.horizontal, "┈");
        assert_eq!(INVERTED_CTA_FG, "#10131a");
    }
}
