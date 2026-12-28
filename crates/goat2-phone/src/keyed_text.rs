//! Long text on an iOS Simulator (#7409).
//!
//! The Simulator driver types printable ASCII key by key and then reads the field. For 24 and 30
//! characters that works. From 38 on it does not get its confirmation: it empties the field and
//! reports an unknown outcome. Other text is pasted. So GOAT has the driver fill in a first piece it
//! can confirm, types the rest behind it, and reads the field before every further piece.

use serde_json::Value;

use crate::chunked_typing::split_utf16_chunks;
use crate::cover::{is_editable_text_role, is_secure_role, norm};

/// The longest text that goes to the driver in one fill, as measured on the iOS 27.0 Simulator.
const LONGEST_FILL: usize = 30;
/// The length of a piece. The measured limit may depend on the time the keys take, and a capital
/// letter takes longer than a small one, so this stays below it.
const PIECE: usize = 24;
/// The shortest value that may be one the driver cut off, instead of all the field holds.
const SHORTEST_CUT: usize = 200;

/// The pieces to type `text` in, or `None` when the driver takes it in one fill.
pub fn keyed_pieces(text: &str) -> Option<Vec<&str>> {
    let keyed = text.bytes().all(|byte| (0x20..0x7f).contains(&byte));
    (keyed && text.len() > LONGEST_FILL).then(|| split_utf16_chunks(text, PIECE))
}

/// What a frame says about text that was typed into a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedText {
    /// A text field holds exactly this text.
    Shown,
    /// A text field shows a long beginning of it, so the driver may have cut the value off.
    ShownInPart,
    /// No text field holds it.
    Missing,
}

/// Looks for `typed` in the text fields of an observe receipt's `detail`. White space at the end does
/// not count, because drivers trim it.
pub fn find_typed_text(detail: &Value, typed: &str) -> TypedText {
    let typed = typed.trim_end();
    let mut found = TypedText::Missing;
    let elements = detail.get("elements").and_then(Value::as_array);
    for element in elements.into_iter().flatten() {
        let text = |key: &str| element.get(key).and_then(Value::as_str);
        let role = norm(text("role").unwrap_or_default());
        let secure = is_secure_role(&role)
            || element
                .get("isSecure")
                .is_some_and(|secure| secure != &Value::Bool(false));
        let Some(value) = text("value").filter(|_| is_editable_text_role(&role) && !secure) else {
            continue;
        };
        let value = value.trim_end();
        if value == typed {
            return TypedText::Shown;
        }
        let start = value.trim_end_matches(['…', '.']);
        if start.len() >= SHORTEST_CUT && typed.starts_with(start) {
            found = TypedText::ShownInPart;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_long_text_the_driver_types_by_key_is_split() {
        assert_eq!(keyed_pieces(""), None);
        assert_eq!(keyed_pieces(&"x".repeat(30)), None);
        for other in [
            "안녕하세요 ".repeat(20),
            "a line\n".repeat(20),
            "é".repeat(40),
        ] {
            assert_eq!(keyed_pieces(&other), None);
        }
        for length in [31, 38, 48, 237, 5000] {
            let text: String = ('!'..='~').cycle().take(length).collect();
            let pieces = keyed_pieces(&text).unwrap();
            assert_eq!(pieces.concat(), text);
            assert!(pieces.len() > 1);
            assert!(pieces.iter().all(|piece| (1..=24).contains(&piece.len())));
        }
    }

    fn field(role: &str, value: &str, secure: Value) -> Value {
        json!({ "elements": [
            { "role": "static_text", "value": "abc" },
            { "role": role, "value": value, "isSecure": secure },
        ] })
    }

    #[test]
    fn typed_text_counts_only_in_a_plain_text_field() {
        let no = json!(false);
        let find = |detail: &Value| find_typed_text(detail, "abc ");
        assert_eq!(
            find(&field("text_field", "abc", no.clone())),
            TypedText::Shown
        );
        assert_eq!(
            find(&field("text_field", "ab", no.clone())),
            TypedText::Missing
        );
        assert_eq!(
            find(&field("text_field", "xabc", no.clone())),
            TypedText::Missing
        );
        assert_eq!(
            find(&field("button", "abc", no.clone())),
            TypedText::Missing
        );
        assert_eq!(
            find(&field("secure_text_field", "abc", no)),
            TypedText::Missing
        );
        assert_eq!(
            find(&field("text_field", "abc", json!(true))),
            TypedText::Missing
        );
        assert_eq!(find(&json!({})), TypedText::Missing);
    }

    #[test]
    fn only_a_long_beginning_passes_for_a_cut_off_value() {
        let text = "abcdefgh".repeat(40);
        let shown =
            |value: String| find_typed_text(&field("text_view", &value, json!(false)), &text);
        assert_eq!(shown(text.clone()), TypedText::Shown);
        for end in ["", "…", "..."] {
            assert_eq!(
                shown(format!("{}{end}", &text[..256])),
                TypedText::ShownInPart
            );
            assert_eq!(shown(format!("{}{end}", &text[..199])), TypedText::Missing);
        }
        assert_eq!(shown(format!("x{}", &text[..256])), TypedText::Missing);
    }
}
