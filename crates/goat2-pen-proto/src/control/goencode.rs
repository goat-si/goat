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

/// Go's `jsonLine` (`pen/internal/daemon/clientops.go:150-153`): `b, _ := json.Marshal(v); append(b, '\n')`. Go drops a
/// marshal error and writes the bare LF; the types the node writes (strings, integers, sorted string-keyed maps) never fail.
pub fn json_line<T: Serialize>(value: &T) -> Vec<u8> {
    line(value).unwrap_or_else(|_| b"\n".to_vec())
}

/// Go's `json.NewEncoder(c).Encode(v)` with the error dropped (`pen/internal/daemon/control.go:278-279`): on a marshal error
/// Go writes nothing. The types the node writes never fail.
pub fn encoder_line<T: Serialize>(value: &T) -> Vec<u8> {
    line(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    #[test]
    fn dropped_marshal_errors_write_what_go_writes() {
        // A map with non-string keys is the one shape serde_json refuses; Go would refuse it too.
        let bad = BTreeMap::from([(vec![1u8], 1)]);
        assert_eq!(super::json_line(&bad), b"\n");
        assert!(super::encoder_line(&bad).is_empty());
        let ok = BTreeMap::from([("error", "<x>")]);
        assert_eq!(
            super::encoder_line(&ok),
            b"{\"error\":\"\\u003cx\\u003e\"}\n"
        );
    }
}
