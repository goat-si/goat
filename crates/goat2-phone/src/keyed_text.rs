//! Printable ASCII on the iOS Simulator. At 32 bytes the native HID bridge switches from keys
//! to a paste that can leave a cleared field empty. Keep one replacement and checked appends,
//! stopping if the driver cannot confirm which field still has focus.

use serde_json::Value;

use crate::cover::{is_editable_text_role, is_secure_role, norm};

const PASTE_THRESHOLD: usize = 32;
const PIECE: usize = 24;

/// The pieces to type `text` in, or `None` when the driver takes it in one fill. A piece ends before
/// white space where it can, because a look does not always show white space at the end.
pub fn keyed_pieces(text: &str) -> Option<Vec<&str>> {
    let keyed = text.bytes().all(|byte| (0x20..0x7f).contains(&byte));
    if !keyed || text.len() < PASTE_THRESHOLD {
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
/// does not positively identify this field as the only focused element.
pub fn find_typed_text(
    detail: &Value,
    typed: &str,
    before: Option<&TypedField>,
) -> Option<TypedField> {
    let elements = detail.get("elements")?.as_array()?;
    let focus_keys = ["focused", "isFocused", "is_focused"];
    let mut holding = elements.iter().enumerate().filter_map(|(index, element)| {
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
        (value.trim_end() == typed.trim_end()).then_some((field, index))
    });
    let (Some((field, target)), None) = (holding.next(), holding.next()) else {
        return None;
    };
    let same = before.is_none_or(|before| before.is_at(&field));
    let consistent = elements.iter().enumerate().all(|(index, element)| {
        focus_keys
            .iter()
            .filter_map(|key| element.get(key))
            .all(|flag| flag.as_bool() == Some(index == target))
    });
    // alpha.30 omits the key for both negative and unknown focus.
    let focused = focus_keys.iter().any(|key| elements[target][*key] == true);
    (same && focused && consistent).then_some(field)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_long_text_the_driver_types_by_key_is_split() {
        assert_eq!(keyed_pieces(""), None);
        for n in [30, 31] {
            assert_eq!(keyed_pieces(&"x".repeat(n)), None);
        }
        for other in [
            "안녕하세요 ".repeat(20),
            "a line\n".repeat(20),
            "é".repeat(40),
        ] {
            assert_eq!(keyed_pieces(&other), None);
        }
        for length in [32, 38, 48, 237, 5000] {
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
            "focused": role != "static_text",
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
        assert!(find(std::slice::from_ref(&here), "abc").is_some());
        assert_eq!(
            find(&[here.clone(), field("text_field", "", 5.0)], "abc"),
            None
        );
        here["focused"] = json!(false);
        assert_eq!(find(std::slice::from_ref(&here), "abc"), None);
        here.as_object_mut().unwrap().remove("focused");
        assert_eq!(find(&[here], "abc"), None);
    }
}
