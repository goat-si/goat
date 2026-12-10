use serde::{Deserialize, Deserializer, Serializer, de::Error};

const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= bytes.len() {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8) | bytes[i + 2] as u32;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
        i += 3;
    }
    match bytes.len() - i {
        1 => {
            let n = (bytes[i] as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

fn val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn decode(text: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err("base64 payload length is not a multiple of 4");
    }
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let chunks = bytes.len() / 4;
    for (idx, q) in bytes.chunks_exact(4).enumerate() {
        let last = idx + 1 == chunks;
        let a = val(q[0]).ok_or("invalid base64 character")?;
        let b = val(q[1]).ok_or("invalid base64 character")?;
        if q[2] == b'=' {
            if !last || q[3] != b'=' {
                return Err("invalid base64 padding");
            }
            if (b & 0x0f) != 0 {
                return Err("non-zero trailing base64 bits");
            }
            out.push((a << 2) | (b >> 4));
        } else if q[3] == b'=' {
            if !last {
                return Err("invalid base64 padding");
            }
            let c = val(q[2]).ok_or("invalid base64 character")?;
            if (c & 0x03) != 0 {
                return Err("non-zero trailing base64 bits");
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = val(q[2]).ok_or("invalid base64 character")?;
            let d = val(q[3]).ok_or("invalid base64 character")?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Ok(out)
}

pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&encode(bytes))
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
    decode(&text).map_err(D::Error::custom)
}

#[cfg(test)]
mod tests {
    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct W(#[serde(with = "super")] Vec<u8>);

    #[test]
    fn round_trips_all_byte_values_and_padding_lengths() {
        for sample in [
            vec![],
            vec![0u8],
            vec![0u8, 255u8],
            vec![1u8, 2u8, 3u8],
            (0..=255u8).collect(),
        ] {
            let json = serde_json::to_string(&W(sample.clone())).expect("json");
            assert_eq!(serde_json::from_str::<W>(&json).expect("back"), W(sample));
        }
        assert!(serde_json::from_str::<W>("\"abc\"").is_err());
        assert!(serde_json::from_str::<W>("\"!!!!\"").is_err());
        assert!(serde_json::from_str::<W>("\"AA=A\"").is_err());
        assert!(serde_json::from_str::<W>("\"AB==\"").is_err());
    }
}
