use serde::{Deserialize, Deserializer, Serializer, de::Error};

const DIGITS: &[u8; 16] = b"0123456789abcdef";

pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0xf) as usize] as char);
    }
    s.serialize_str(&out)
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(D::Error::custom("snapshot data is not lowercase hex")),
    };
    let text = text.as_bytes();
    if text.len() % 2 != 0 {
        return Err(D::Error::custom("snapshot data has an odd hex length"));
    }
    text.chunks(2)
        .map(|p| Ok(nibble(p[0])? << 4 | nibble(p[1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct W(#[serde(with = "super")] Vec<u8>);

    #[test]
    fn round_trips_every_byte_as_two_hex_digits() {
        let all: Vec<u8> = (0..=255).collect();
        let json = serde_json::to_string(&W(all.clone())).expect("json");
        assert_eq!(json.len(), 2 + 512);
        assert_eq!(serde_json::from_str::<W>(&json).expect("back"), W(all));
        assert!(serde_json::from_str::<W>("\"0g\"").is_err());
        assert!(serde_json::from_str::<W>("\"abc\"").is_err());
    }
}
