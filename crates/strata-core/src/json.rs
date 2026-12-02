//! jsonb text helpers.
//!
//! `serde_json` is built with `preserve_order`, so keys keep the order the
//! user typed them in instead of being sorted.

use serde_json::Value;

/// Parse `text` and return it compact (no whitespace), or the parse error.
pub fn compact(text: &str) -> Result<String, String> {
    serde_json::from_str::<Value>(text)
        .map(|v| v.to_string())
        .map_err(|e| e.to_string())
}

/// Pretty-print `text`, or return it unchanged when it does not parse.
pub fn pretty(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacts_and_keeps_key_order() {
        assert_eq!(compact("{ \"b\": 1,\n \"a\": [ true ] }").unwrap(), r#"{"b":1,"a":[true]}"#);
    }

    #[test]
    fn reports_errors() {
        assert!(compact("{\"a\": }").is_err());
    }

    #[test]
    fn pretty_falls_back_to_input() {
        assert_eq!(pretty("nope"), "nope");
        assert_eq!(pretty(r#"{"a":1}"#), "{\n  \"a\": 1\n}");
    }
}
