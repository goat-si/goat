//! The beta a Claude request needs when it asks for thinking titles (`thinking.display: "titles"`).

use serde_json::Value;

/// The request header that carries beta names, as every request library here spells it.
pub const ANTHROPIC_BETA_HEADER: &str = "anthropic-beta";

/// The beta that allows `thinking.display: "titles"`.
pub const THINKING_TITLES_BETA: &str = "thinking-display-titles-2026-12-01";

/// Whether `settings` holds a `thinking` object that asks for titles.
pub fn asks_for_thinking_titles(settings: &Value) -> bool {
    settings
        .pointer("/thinking/display")
        .and_then(Value::as_str)
        == Some("titles")
}

/// `existing` (comma-separated beta names) with the titles beta added once, in its order.
pub fn with_thinking_titles_beta(existing: Option<&str>) -> String {
    let mut names: Vec<&str> = Vec::new();
    for name in existing
        .unwrap_or_default()
        .split(',')
        .chain([THINKING_TITLES_BETA])
    {
        let name = name.trim();
        if !name.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            names.push(name);
        }
    }
    names.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_titles_display_asks_for_the_beta() {
        assert!(asks_for_thinking_titles(
            &json!({"thinking": {"type": "adaptive", "display": "titles"}})
        ));
        for other in [
            json!({"thinking": {"display": "summarized"}}),
            json!({"thinking": "titles"}),
            json!({"display": "titles"}),
            json!(null),
        ] {
            assert!(!asks_for_thinking_titles(&other), "{other}");
        }
    }

    #[test]
    fn the_beta_joins_the_others_once() {
        assert_eq!(with_thinking_titles_beta(None), THINKING_TITLES_BETA);
        assert_eq!(
            with_thinking_titles_beta(Some(" a-1, b-2 ,a-1,")),
            format!("a-1,b-2,{THINKING_TITLES_BETA}")
        );
        let once = with_thinking_titles_beta(Some("a-1"));
        assert_eq!(with_thinking_titles_beta(Some(&once)), once);
    }
}
