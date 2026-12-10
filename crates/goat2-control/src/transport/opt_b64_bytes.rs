use serde::{Deserialize, Deserializer, Serializer, de::Error};

pub fn serialize<S: Serializer>(bytes: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
    match bytes {
        Some(b) => s.serialize_some(&super::b64_bytes::encode(b)),
        None => s.serialize_none(),
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
    let opt = Option::<std::borrow::Cow<'de, str>>::deserialize(d)?;
    opt.map(|text| super::b64_bytes::decode(&text).map_err(D::Error::custom))
        .transpose()
}
