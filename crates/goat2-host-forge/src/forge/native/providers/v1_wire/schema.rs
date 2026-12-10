//! Effect Schema checks the v1 decoders rely on, over `serde_json::Value`: a field that is present
//! with the wrong type fails its whole struct, as `Schema.decodeUnknown` does.

use serde_json::{Map, Value};

use super::frames::js_trim;

pub(in super::super) type Obj = Map<String, Value>;
/// A struct failed its schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Invalid;
pub(in super::super) type Checked<T> = Result<T, Invalid>;

const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

pub(in super::super) fn object(value: &Value) -> Checked<&Obj> {
    value.as_object().ok_or(Invalid)
}

/// `Schema.optional(Schema.NullOr(X))`: absent or null is `None`.
fn optional<'a, T>(
    map: &'a Obj,
    key: &str,
    check: impl FnOnce(&'a Value) -> Option<T>,
) -> Checked<Option<T>> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => check(value).map(Some).ok_or(Invalid),
    }
}

pub(in super::super) fn opt_str<'a>(map: &'a Obj, key: &str) -> Checked<Option<&'a str>> {
    optional(map, key, Value::as_str)
}

pub(in super::super) fn opt_bool(map: &Obj, key: &str) -> Checked<Option<bool>> {
    optional(map, key, Value::as_bool)
}

pub(in super::super) fn opt_obj<'a>(map: &'a Obj, key: &str) -> Checked<Option<&'a Obj>> {
    optional(map, key, Value::as_object)
}

pub(in super::super) fn opt_int(map: &Obj, key: &str) -> Checked<Option<i64>> {
    optional(map, key, int)
}

pub(in super::super) fn opt_number(map: &Obj, key: &str) -> Checked<Option<f64>> {
    optional(map, key, Value::as_f64)
}

/// `Schema.Int`: a safe integer.
pub(in super::super) fn int(value: &Value) -> Option<i64> {
    if let Some(number) = value.as_i64() {
        return (number.unsigned_abs() as f64 <= MAX_SAFE).then_some(number);
    }
    let number = value.as_f64()?;
    (number.fract() == 0.0 && number.abs() <= MAX_SAFE).then_some(number as i64)
}

pub(in super::super) fn req_int(map: &Obj, key: &str) -> Checked<i64> {
    map.get(key).and_then(int).ok_or(Invalid)
}

pub(in super::super) fn req_str<'a>(map: &'a Obj, key: &str) -> Checked<&'a str> {
    map.get(key).and_then(Value::as_str).ok_or(Invalid)
}

pub(in super::super) fn req_obj<'a>(map: &'a Obj, key: &str) -> Checked<&'a Obj> {
    map.get(key).and_then(Value::as_object).ok_or(Invalid)
}

/// `TrimmedNonEmptyString`: decodes to the trimmed text and refuses a blank one.
pub(in super::super) fn req_trimmed<'a>(map: &'a Obj, key: &str) -> Checked<&'a str> {
    let text = js_trim(req_str(map, key)?);
    if text.is_empty() {
        Err(Invalid)
    } else {
        Ok(text)
    }
}

/// v1 `trimmed`: the trimmed text, or none when blank or absent.
pub(in super::super) fn trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(js_trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// An optional nested struct read through a chain of optional nullable structs.
pub(in super::super) fn nested<'a>(map: &'a Obj, path: &[&str]) -> Checked<Option<&'a Obj>> {
    let mut current = map;
    for key in path {
        match opt_obj(current, key)? {
            Some(next) => current = next,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn optional_fields_fail_on_the_wrong_type_only() {
        let value = json!({"a": null, "b": "x", "c": 3, "d": 3.0, "e": 3.5, "f": "  "});
        let map = object(&value).unwrap();
        assert_eq!(opt_str(map, "a"), Ok(None));
        assert_eq!(opt_str(map, "missing"), Ok(None));
        assert_eq!(opt_str(map, "b"), Ok(Some("x")));
        assert_eq!(opt_str(map, "c"), Err(Invalid));
        assert_eq!(opt_int(map, "d"), Ok(Some(3)));
        assert_eq!(opt_int(map, "e"), Err(Invalid));
        assert_eq!(req_trimmed(map, "f"), Err(Invalid));
        assert_eq!(trimmed(Some("  y ")), Some("y".to_owned()));
    }
}
