//! Strict control fields (`pen/internal/strictjson/strictjson.go`) share a [Value] with
//! ordinary `encoding/json` fields. Signed records use `crate::strictjson`.

use super::godecode::{GoStruct, decode_struct};
use super::gojson::{Error, Value, field_matches};

/// An object's members, refusing a non-object and a duplicate name (strictjson.go Keys).
pub fn keys(value: &Value) -> Result<&[(String, Value)], Error> {
    let Value::Object(members) = value else {
        return Err(Error);
    };
    let mut seen = std::collections::BTreeSet::new();
    for (name, _) in members {
        if !seen.insert(name.as_str()) {
            return Err(Error);
        }
    }
    Ok(members)
}

/// An object whose member names are all in allowed, each once (strictjson.go ExactKeys).
pub fn exact_keys<'v>(value: &'v Value, allowed: &[&str]) -> Result<&'v [(String, Value)], Error> {
    let members = keys(value)?;
    if members
        .iter()
        .all(|(name, _)| allowed.contains(&name.as_str()))
    {
        Ok(members)
    } else {
        Err(Error)
    }
}

/// strictjson.Unmarshal into a struct: exact names, no duplicates, no unknown members.
pub fn unmarshal<T: GoStruct>(dst: &mut T, value: &Value) -> Result<(), Error> {
    exact_keys(value, T::FIELDS)?;
    decode_struct(dst, value)
}

/// `strictjson.UnmarshalNested` ignores unknown names but rejects duplicates and case variants of known names.
pub fn unmarshal_nested<T: GoStruct>(dst: &mut T, value: &Value) -> Result<(), Error> {
    for (name, _) in keys(value)? {
        if !T::FIELDS.contains(&name.as_str())
            && T::FIELDS.iter().any(|field| field_matches(name, field))
        {
            return Err(Error);
        }
    }
    decode_struct(dst, value)
}

/// strictjson.Unmarshal of a whole document: Go's grammar, one value, then [unmarshal].
pub fn unmarshal_bytes<T: GoStruct + Default>(bytes: &[u8]) -> Result<T, Error> {
    let value = super::gojson::parse(bytes)?;
    let mut out = T::default();
    unmarshal(&mut out, &value)?;
    Ok(out)
}
