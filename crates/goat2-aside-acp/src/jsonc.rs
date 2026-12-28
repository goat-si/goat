//! Turns JSON with comments and trailing commas into plain JSON.

/// Blanks `//` and `/* */` comments and trailing commas in place. Text inside strings stays as it is, and
/// invalid JSON stays invalid.
pub(crate) fn blank_comments_and_trailing_commas(text: &mut [u8]) {
    if let Some(mark) = text.get_mut(..3).filter(|mark| *mark == b"\xef\xbb\xbf") {
        mark.fill(b' ');
    }
    let mut trailing_comma = None;
    let mut at = 0;
    while at < text.len() {
        match text[at] {
            b'"' => {
                trailing_comma = None;
                at = string_end(text, at + 1);
                continue;
            }
            b'/' if matches!(text.get(at + 1), Some(b'/' | b'*')) => {
                let end = comment_end(text, at);
                text[at..end].fill(b' ');
                at = end;
                continue;
            }
            b',' => trailing_comma = Some(at),
            b'}' | b']' => {
                if let Some(comma) = trailing_comma.take() {
                    text[comma] = b' ';
                }
            }
            byte if !byte.is_ascii_whitespace() => trailing_comma = None,
            _ => {}
        }
        at += 1;
    }
}

/// The index after the string whose first character is at `from`.
fn string_end(text: &[u8], from: usize) -> usize {
    let mut at = from;
    while at < text.len() {
        match text[at] {
            b'"' => return at + 1,
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
    text.len()
}

fn comment_end(text: &[u8], from: usize) -> usize {
    let body = &text[from + 2..];
    let length = if text[from + 1] == b'/' {
        body.iter().position(|byte| *byte == b'\n')
    } else {
        body.windows(2)
            .position(|pair| pair == b"*/")
            .map(|i| i + 2)
    };
    length.map_or(text.len(), |length| from + 2 + length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn parse(text: &str) -> Option<Value> {
        let mut bytes = text.as_bytes().to_vec();
        blank_comments_and_trailing_commas(&mut bytes);
        serde_json::from_slice(&bytes).ok()
    }

    #[test]
    fn strings_survive_and_only_a_trailing_comma_is_dropped() {
        assert_eq!(
            parse("\u{feff}[1, /* 한 , */ \"a\\\\\", \"\\\"//,]\", // end ]\n]"),
            Some(json!([1, "a\\", "\"//,]"]))
        );
        assert_eq!(parse("{\"a\": [1,], /* , */ }"), Some(json!({"a": [1]})));
        for invalid in ["[1,,]", "[1 2]", "[1", "\"\\", "/"] {
            assert_eq!(parse(invalid), None, "{invalid}");
        }
    }
}
