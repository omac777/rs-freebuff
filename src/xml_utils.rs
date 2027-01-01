//! XML helpers for tool-call payloads.
//! Ported from `common/src/util/xml.ts` and `common/src/util/xml-parser.ts`.

pub fn close_xml(tool_name: &str) -> String {
    format!("</{tool_name}>")
}

/// Parse `<tag>value</tag>` pairs into string values.
pub fn parse_tool_call_xml(xml_string: &str) -> std::collections::BTreeMap<String, String> {
    let mut result = std::collections::BTreeMap::new();
    if xml_string.trim().is_empty() {
        return result;
    }
    let pattern = regex::Regex::new(r"<(\w+)>([\s\S]*?)</(\w+)>")
        .expect("valid xml regex");
    for captures in pattern.captures_iter(xml_string) {
        let key = captures.get(1).map(|m| m.as_str()).unwrap_or("");
        let close = captures.get(3).map(|m| m.as_str()).unwrap_or("");
        if key != close {
            continue;
        }
        let raw = captures.get(2).map(|m| m.as_str()).unwrap_or("");
        result.insert(key.to_string(), raw.trim().to_string());
    }
    result
}
