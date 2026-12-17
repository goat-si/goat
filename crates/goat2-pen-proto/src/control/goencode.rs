//! Go `encoding/json` compatible encoding for strings and compact JSON.
use serde::Serialize;
use std::io::{self, Write};

/// Serializer formatter escaping HTML and JavaScript line separators like Go's json.Marshal
/// (`encoding/json/encode.go`, appendString).
#[derive(Default)]
pub struct Formatter;

impl serde_json::ser::Formatter for Formatter {
    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let mut start = 0;
        for (i, ch) in fragment.char_indices() {
            let escape: Option<&[u8]> = match ch {
                '<' => Some(b"\\u003c"),
                '>' => Some(b"\\u003e"),
                '&' => Some(b"\\u0026"),
                '\u{2028}' => Some(b"\\u2028"),
                '\u{2029}' => Some(b"\\u2029"),
                _ => None,
            };
            if let Some(escape) = escape {
                writer.write_all(&fragment.as_bytes()[start..i])?;
                writer.write_all(escape)?;
                start = i + ch.len_utf8();
            }
        }
        writer.write_all(&fragment.as_bytes()[start..])
    }
}

/// Encode one value like Go json.Marshal. Map keys must already be sorted like Go map keys.
pub fn marshal<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut output = Vec::new();
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut output,
        Formatter,
    ))?;
    Ok(output)
}

/// Encode one value like Go json.Encoder.Encode, including its final newline.
pub fn line<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut output = marshal(value)?;
    output.push(b'\n');
    Ok(output)
}
