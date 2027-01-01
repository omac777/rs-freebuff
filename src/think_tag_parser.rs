//! Parser for ` thinking...</think>` tags.
//!
//! Port of `cli/src/utils/think-tag-parser.ts`.

pub const THINK_OPEN_TAG: &str = " thinking";
pub const THINK_CLOSE_TAG: &str = " response";

const PARTIAL_OPEN_PREFIXES: [&str; 6] = ["<", "<t", "<th", "<thi", "<thin", "<think"];
const PARTIAL_CLOSE_PREFIXES: [&str; 7] = [
    "</",
    "</t",
    "</th",
    "</thi",
    "</thin",
    "</think",
    "</think>",
];

// `</think>` plus the closing angle is kept in the prefix list above only
// through the shorter variants; the list mirrors the reference prefixes.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThinkSegmentType {
    Text,
    Thinking,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkSegment {
    pub kind: ThinkSegmentType,
    pub content: String,
}

/// Length of a trailing partial tag prefix that should be buffered.
pub fn get_partial_tag_length(text: &str) -> usize {
    for prefix in PARTIAL_CLOSE_PREFIXES {
        if text.ends_with(prefix) {
            return prefix.len();
        }
    }
    for prefix in PARTIAL_OPEN_PREFIXES {
        if text.ends_with(prefix) {
            return prefix.len();
        }
    }
    0
}

/// Split text into text and thinking segments.
pub fn parse_think_tags(text: &str) -> Vec<ThinkSegment> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut segments = Vec::new();
    let mut remaining = text;
    let mut inside_think = false;

    while !remaining.is_empty() {
        if inside_think {
            match remaining.find(THINK_CLOSE_TAG) {
                None => {
                    segments.push(ThinkSegment {
                        kind: ThinkSegmentType::Thinking,
                        content: remaining.to_string(),
                    });
                    break;
                }
                Some(close_idx) => {
                    if close_idx > 0 {
                        segments.push(ThinkSegment {
                            kind: ThinkSegmentType::Thinking,
                            content: remaining[..close_idx].to_string(),
                        });
                    }
                    remaining = &remaining[close_idx + THINK_CLOSE_TAG.len()..];
                    inside_think = false;
                }
            }
        } else {
            let open_idx = remaining.find(THINK_OPEN_TAG);
            let close_idx = remaining.find(THINK_CLOSE_TAG);
            if let Some(close) = close_idx
                && (open_idx.is_none() || close < open_idx.unwrap())
            {
                if close > 0 {
                    segments.push(ThinkSegment {
                        kind: ThinkSegmentType::Thinking,
                        content: remaining[..close].to_string(),
                    });
                }
                remaining = &remaining[close + THINK_CLOSE_TAG.len()..];
                continue;
            }
            let Some(open) = open_idx else {
                segments.push(ThinkSegment {
                    kind: ThinkSegmentType::Text,
                    content: remaining.to_string(),
                });
                break;
            };
            if open > 0 {
                segments.push(ThinkSegment {
                    kind: ThinkSegmentType::Text,
                    content: remaining[..open].to_string(),
                });
            }
            remaining = &remaining[open + THINK_OPEN_TAG.len()..];
            inside_think = true;
        }
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_complete_and_partial_tags() {
        let segments = parse_think_tags("a thinkingb</think>c");
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].kind, ThinkSegmentType::Text);
        assert_eq!(segments[1].content, "b");
        assert_eq!(segments[2].content, "c");
        assert_eq!(get_partial_tag_length("abc</think"), 7);
        assert_eq!(get_partial_tag_length("abc"), 0);
    }
}
