//! What the gateway says when it refuses: one line of plain text of a known size.
//!
//! Server, account and tool names, and errors of an upstream server, are written by others. They reach an agent and its
//! log only cleaned: no control or text direction characters, no unbounded length.

use std::borrow::Cow;

use serde_json::Value;

/// Largest refusal body in bytes. In a JSON-RPC batch it holds for each answer.
pub(super) const MAX_ERROR_BYTES: usize = 512;
const MAX_NAME_BYTES: usize = 40;

/// `name` when it is a valid MCP server name, else its harmless characters, cut to the length of a valid one.
pub(super) fn server_label(name: &str) -> Cow<'_, str> {
    if goat2_contracts::is_valid_mcp_server_name(name) {
        return Cow::Borrowed(name);
    }
    let kept: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(MAX_NAME_BYTES)
        .collect();
    Cow::Owned(if kept.is_empty() {
        "unknown".to_owned()
    } else {
        kept
    })
}

/// Characters that end a line, move a terminal's cursor, reorder the text or are not visible.
fn is_unprintable(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{61c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
        )
}

/// c, or a space for a character [is_unprintable].
pub(super) fn printable(c: char) -> char {
    if is_unprintable(c) { ' ' } else { c }
}

/// `text` on one line without unprintable characters, at most `max` bytes.
pub(super) fn plain(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = printable(c);
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out.truncate(out.trim_end().len());
    out
}

/// `body` with `message` added, cleaned and cut so that the whole body fits [MAX_ERROR_BYTES] as JSON.
pub(super) fn with_message(mut body: Value, message: &str) -> Value {
    body["message"] = Value::String(plain(message, MAX_ERROR_BYTES));
    within_limit(body, "", &[])
}

/// `body` in at most [MAX_ERROR_BYTES] as JSON. `optional` names fields (parent, key) that go first, in this order.
/// Then the `message` in the object at `message_in` is cut.
pub(super) fn within_limit(mut body: Value, message_in: &str, optional: &[(&str, &str)]) -> Value {
    let over = |body: &Value| body.to_string().len().saturating_sub(MAX_ERROR_BYTES);
    for (parent, key) in optional {
        if over(&body) == 0 {
            return body;
        }
        if let Some(Value::Object(fields)) = body.pointer_mut(parent) {
            fields.remove(*key);
        }
    }
    loop {
        let over = over(&body);
        let message = match body.pointer_mut(message_in).map(|o| &mut o["message"]) {
            Some(Value::String(message)) if over > 0 && !message.is_empty() => message,
            _ => return body,
        };
        // Escapes take more bytes in JSON than here, so a cut of this size may need another round.
        let mut keep = message.len() - over.div_ceil(6).min(message.len());
        while !message.is_char_boundary(keep) {
            keep -= 1;
        }
        message.truncate(keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_valid_server_name_stays_and_any_other_is_reduced() {
        assert_eq!(server_label("linear"), "linear");
        assert_eq!(server_label("My Server\n<b>"), "MyServerb");
        assert_eq!(server_label("\u{202e}\u{1b}"), "unknown");
        assert_eq!(server_label(&"A".repeat(500)).len(), 40);
    }

    #[test]
    fn a_body_never_passes_the_limit_and_keeps_its_code() {
        for text in ["\"", "\\", "\u{1f600}", "\n\u{202e}x", "a"] {
            let body = with_message(json!({"error": "code"}), &text.repeat(4000));
            let wire = body.to_string();
            assert!(wire.len() <= MAX_ERROR_BYTES, "{}", wire.len());
            assert!(wire.len() > 400, "{text:?} was cut to {}", wire.len());
            assert_eq!(body["error"], "code");
        }
        let body = with_message(json!({"error": "code"}), "The server is off.");
        assert_eq!(body["message"], "The server is off.");
    }
}
