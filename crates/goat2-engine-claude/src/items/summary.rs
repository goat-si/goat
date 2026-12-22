//! One-line summaries Claude's structured results give a dynamic tool row, and the text of a
//! thinking block that carries a title.

use super::*;

pub const OUTSIDE_LOOP_SUMMARY: &str = "Scheduled wakeup (outside active loop)";

fn text_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    })
}

/// Why a `Glob` or `Grep` stopped before it had every match (`tool_use_result.stoppedByMessage`).
/// Raw provider text: the caller cleans and scrubs it.
pub fn search_stopped_reason(tool_name: &str, structured: Option<&Value>) -> Option<String> {
    if !matches!(normalize_tool_name(tool_name).as_str(), "glob" | "grep") {
        return None;
    }
    text_field(structured?, &["stoppedByMessage", "stopped_by_message"]).map(str::to_owned)
}

/// Whether `value` says a wakeup was set outside a `/loop`.
pub fn is_outside_loop(value: &Value) -> bool {
    ["outsideLoop", "outside_loop"]
        .iter()
        .any(|key| value.get(*key).and_then(Value::as_bool) == Some(true))
}

/// Whether a `ScheduleWakeup` call (its result, else its input) was made outside a `/loop`.
pub fn is_wakeup_outside_loop(tool_name: &str, input: &Value, structured: Option<&Value>) -> bool {
    normalize_tool_name(tool_name) == "schedulewakeup"
        && (structured.is_some_and(is_outside_loop) || is_outside_loop(input))
}

/// Provider text as one line: no terminal sequences, control characters or runs of whitespace.
pub fn one_line(text: &str) -> String {
    strip_vt(text)
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The title of a thinking block or delta (`thinking_title`, else `title`).
pub fn thinking_title(block: &Value) -> Option<&str> {
    text_field(block, &["thinking_title", "title"])
}

/// The text of a thinking block: its title, a blank line and its thinking, or whichever it has.
pub fn thinking_text(block: &Value) -> Option<String> {
    let text = block
        .get("thinking")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty());
    match (thinking_title(block), text) {
        (Some(title), Some(text)) if !text.trim_start().starts_with(title) => {
            Some(format!("{title}\n\n{text}"))
        }
        (_, Some(text)) => Some(text.to_owned()),
        (Some(title), None) => Some(title.to_owned()),
        (None, None) => None,
    }
}
