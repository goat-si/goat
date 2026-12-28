//! Long text on an iOS Simulator (#7409).
//!
//! The Simulator driver types printable ASCII key by key and then reads the field. For 24 and 30
//! characters that works. From 38 on it does not get its confirmation: it empties the field and
//! reports an unknown outcome. Other text is pasted. So GOAT has the driver fill in a first piece it
//! can confirm, types the rest behind it, and reads the field before every further piece.

use serde_json::Value;

use crate::cover::{is_editable_text_role, is_secure_role, norm};

/// The longest text that goes to the driver in one fill, as measured on the iOS 27.0 Simulator.
const LONGEST_FILL: usize = 30;
/// The length of a piece. The measured limit may depend on the time the keys take, and a capital
/// letter takes longer than a small one, so this stays below it.
const PIECE: usize = 24;

/// The pieces to type `text` in, or `None` when the driver takes it in one fill. A piece ends before
/// white space where it can, because a look does not always show white space at the end.
pub fn keyed_pieces(text: &str) -> Option<Vec<&str>> {
    let keyed = text.bytes().all(|byte| (0x20..0x7f).contains(&byte));
    if !keyed || text.len() <= LONGEST_FILL {
        return None;
    }
    let mut pieces = Vec::new();
    let mut left = text;
    while left.len() > PIECE {
        let end = match left[..PIECE].trim_end().len() {
            0 => PIECE,
            end => end,
        };
        let (piece, rest) = left.split_at(end);
        pieces.push(piece);
        left = rest;
    }
    pieces.push(left);
    Some(pieces)
}

/// The text field that shows the typed text. A field has no name that lasts, so this is its kind and
/// its place from side to side. It may move up and down and grow while text comes in.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedField {
    role: String,
    x: f64,
    width: f64,
    /// Whether the field shows the text to the last character. Drivers and apps may drop white space
    /// at the end.
    pub exact: bool,
}

impl TypedField {
    fn is_at(&self, other: &Self) -> bool {
        const SLACK: f64 = 2.0;
        self.role == other.role
            && (self.x - other.x).abs() <= SLACK
            && (self.width - other.width).abs() <= SLACK
    }
}

/// The one plain text field in an observe receipt's `detail` that holds `typed`, and nothing else.
/// `None` when no field does, when several do, when it is not the `before` one, or when the driver
/// says that another element has the focus.
pub fn find_typed_text(
    detail: &Value,
    typed: &str,
    before: Option<&TypedField>,
) -> Option<TypedField> {
    let elements = detail.get("elements")?.as_array()?;
    let focused = |element: &Value| {
        ["focused", "isFocused", "is_focused"]
            .iter()
            .any(|key| element.get(*key) == Some(&Value::Bool(true)))
    };
    let focus_reported = elements.iter().any(focused);
    let mut holding = elements.iter().filter_map(|element| {
        let text = |key: &str| element.get(key).and_then(Value::as_str);
        let role = norm(text("role")?);
        let plain = element
            .get("isSecure")
            .is_none_or(|secure| secure == &Value::Bool(false));
        if !plain || is_secure_role(&role) || !is_editable_text_role(&role) {
            return None;
        }
        let value = text("value")?;
        let place = |key: &str| element.get("bounds")?.get(key)?.as_f64();
        let field = TypedField {
            role,
            x: place("x")?,
            width: place("width")?,
            exact: value == typed,
        };
        (value.trim_end() == typed.trim_end()).then_some((field, focused(element)))
    });
    let (Some((field, has_focus)), None) = (holding.next(), holding.next()) else {
        return None;
    };
    let same = before.is_none_or(|before| before.is_at(&field));
    (same && (has_focus || !focus_reported)).then_some(field)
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
        // A look cannot always see white space at the end, so no piece but the last ends in it.
        for text in [
            "word and ".repeat(20),
            format!("{}{}", "a ".repeat(30), "end"),
        ] {
            let pieces = keyed_pieces(&text).unwrap();
            assert_eq!(pieces.concat(), text);
            let (_, others) = pieces.split_last().unwrap();
            assert!(
                others.iter().all(|piece| !piece.ends_with(' ')),
                "{pieces:?}"
            );
        }
        // Nothing but spaces cannot be split that way, and still ends.
        let spaces = " ".repeat(60);
        assert_eq!(keyed_pieces(&spaces).unwrap().concat(), spaces);
    }

    fn field(role: &str, value: &str, x: f64) -> Value {
        json!({
            "role": role, "value": value, "isSecure": false,
            "bounds": { "x": x, "y": 10.0, "width": 300.0, "height": 40.0 }
        })
    }

    fn find(elements: &[Value], typed: &str) -> Option<TypedField> {
        find_typed_text(&json!({ "elements": elements }), typed, None)
    }

    #[test]
    fn typed_text_counts_only_in_one_plain_text_field() {
        let good = field("text_field", "abc", 5.0);
        assert!(
            find(&[field("static_text", "abc", 1.0), good.clone()], "abc")
                .unwrap()
                .exact
        );
        for value in ["ab", "xabc", "abcd", ""] {
            assert_eq!(find(&[field("text_field", value, 5.0)], "abc"), None);
        }
        for role in ["button", "secure_text_field", "static_text"] {
            assert_eq!(find(&[field(role, "abc", 5.0)], "abc"), None);
        }
        for secure in [json!(true), json!("no")] {
            let mut odd = good.clone();
            odd["isSecure"] = secure;
            assert_eq!(find(&[odd], "abc"), None);
        }
        let twins = [good.clone(), field("text_view", "abc", 5.0)];
        assert_eq!(find(&twins, "abc"), None);
        assert_eq!(find_typed_text(&json!({}), "abc", None), None);
        // The end of the text may be cut, and that is said.
        assert!(!find(&[good], "abc ").unwrap().exact);
    }

    #[test]
    fn the_field_stays_the_same_and_keeps_the_focus() {
        let first = find(&[field("text_field", "abc", 5.0)], "abc").unwrap();
        let next = |element: Value| {
            find_typed_text(&json!({ "elements": [element] }), "abcdef", Some(&first))
        };
        let mut moved = field("AXTextField", "abcdef", 6.0);
        moved["bounds"]["y"] = json!(400.0);
        moved["bounds"]["height"] = json!(90.0);
        assert!(
            next(moved).is_some(),
            "up, down and taller is the same field"
        );
        assert_eq!(next(field("text_field", "abcdef", 60.0)), None);
        assert_eq!(next(field("search_field", "abcdef", 5.0)), None);

        let mut here = field("text_field", "abc", 5.0);
        let mut other = field("text_field", "", 5.0);
        other["focused"] = json!(true);
        assert_eq!(find(&[here.clone(), other], "abc"), None);
        here["focused"] = json!(true);
        assert!(find(&[here], "abc").is_some());
    }
}
