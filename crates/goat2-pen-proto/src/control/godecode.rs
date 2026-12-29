//! Go field decoding (`encoding/json/decode.go`). `null` preserves scalar fields and resets pointers,
//! slices and maps. Duplicate fields reuse struct pointers, maps and [GoSlice] backing arrays.

use super::gojson::{Error, Value, field_matches};
use std::collections::BTreeMap;

/// A Go field type decoded with encoding/json's rules.
pub trait GoDecode {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error>;
}

impl GoDecode for String {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        match value {
            Value::Null => Ok(()),
            Value::String(s) => {
                s.clone_into(self);
                Ok(())
            }
            _ => Err(Error),
        }
    }
}

impl GoDecode for bool {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        match value {
            Value::Null => Ok(()),
            Value::Bool(b) => {
                *self = *b;
                Ok(())
            }
            _ => Err(Error),
        }
    }
}

/// Go int and int64 (64-bit): strconv.ParseInt of the number's spelling, so no fraction or exponent.
impl GoDecode for i64 {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        match value {
            Value::Null => Ok(()),
            Value::Number(n) => {
                *self = n.parse().map_err(|_| Error)?;
                Ok(())
            }
            _ => Err(Error),
        }
    }
}

/// Go uint64: strconv.ParseUint of the number's spelling, so no sign, fraction or exponent.
impl GoDecode for u64 {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        match value {
            Value::Null => Ok(()),
            Value::Number(n) if !n.starts_with(['-', '+']) => {
                *self = n.parse().map_err(|_| Error)?;
                Ok(())
            }
            _ => Err(Error),
        }
    }
}

/// Duplicates reuse backing storage (`decode.go`), so a longer array can expose elements hidden
/// by a shorter one. Both `[]` (empty) and `null` (nil) discard that storage.
#[derive(Clone, Default)]
pub struct GoSlice<T> {
    backing: Vec<T>,
    len: Option<usize>,
}

impl<T> GoSlice<T> {
    pub fn nil() -> Self {
        Self {
            backing: Vec::new(),
            len: None,
        }
    }

    /// The elements; None is nil.
    pub fn as_slice(&self) -> Option<&[T]> {
        self.len.map(|len| &self.backing[..len])
    }

    /// The elements, empty for nil.
    pub fn items(&self) -> &[T] {
        self.as_slice().unwrap_or_default()
    }

    pub fn is_nil(&self) -> bool {
        self.len.is_none()
    }

    /// The slice is nil or empty (Go's omitempty).
    pub fn is_empty(&self) -> bool {
        self.items().is_empty()
    }
}

impl<T> From<Option<Vec<T>>> for GoSlice<T> {
    fn from(items: Option<Vec<T>>) -> Self {
        match items {
            None => Self::nil(),
            Some(backing) => Self {
                len: Some(backing.len()),
                backing,
            },
        }
    }
}

impl<T: PartialEq> PartialEq for GoSlice<T> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: Eq> Eq for GoSlice<T> {}

impl<T: std::fmt::Debug> std::fmt::Debug for GoSlice<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_slice().fmt(f)
    }
}

impl<T: serde::Serialize> serde::Serialize for GoSlice<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_slice().serialize(serializer)
    }
}

impl<T: GoDecode + Default> GoDecode for GoSlice<T> {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        match value {
            Value::Null => {
                *self = Self::nil();
                Ok(())
            }
            Value::Array(items) if items.is_empty() => {
                *self = Self {
                    backing: Vec::new(),
                    len: Some(0),
                };
                Ok(())
            }
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    if i == self.backing.len() {
                        self.backing.push(T::default());
                    }
                    self.len = Some(i + 1);
                    self.backing[i].go_decode(item)?;
                }
                Ok(())
            }
            _ => Err(Error),
        }
    }
}

/// `map[string]int64` merges duplicates. `None` means nil and a `null` entry stores zero.
impl GoDecode for Option<BTreeMap<String, i64>> {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        match value {
            Value::Null => {
                *self = None;
                Ok(())
            }
            Value::Object(members) => {
                let map = self.get_or_insert_with(BTreeMap::new);
                for (key, value) in members {
                    let mut element = 0i64;
                    element.go_decode(value)?;
                    map.insert(key.clone(), element);
                }
                Ok(())
            }
            _ => Err(Error),
        }
    }
}

/// A Go struct whose members decode by name.
pub trait GoStruct {
    /// The JSON names of the fields, in struct order.
    const FIELDS: &'static [&'static str];
    /// Decode one member into the field at index in FIELDS.
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error>;
}

/// The field a member name selects: the exact name first, then Go's case folding (decode.go object).
pub fn field_index(name: &str, fields: &[&str]) -> Option<usize> {
    fields
        .iter()
        .position(|field| *field == name)
        .or_else(|| fields.iter().position(|field| field_matches(name, field)))
}

/// Decode an object into a struct value; null leaves it unchanged; unknown members are skipped.
pub fn decode_struct<T: GoStruct>(dst: &mut T, value: &Value) -> Result<(), Error> {
    match value {
        Value::Null => Ok(()),
        Value::Object(members) => {
            for (name, value) in members {
                if let Some(index) = field_index(name, T::FIELDS) {
                    dst.decode_field(index, value)?;
                }
            }
            Ok(())
        }
        _ => Err(Error),
    }
}

/// Decode into a Go pointer to a struct: null resets it, an object decodes into the existing value or a new one.
pub fn decode_pointer<T: GoStruct + Default>(
    dst: &mut Option<T>,
    value: &Value,
) -> Result<(), Error> {
    match value {
        Value::Null => {
            *dst = None;
            Ok(())
        }
        Value::Object(_) => decode_struct(dst.get_or_insert_with(T::default), value),
        _ => Err(Error),
    }
}

/// Declare a struct decoded with Go's rules. Each field names its JSON member; the struct gets serde
/// renames, so Serialize follows the same names (add skip_serializing_if per field for omitempty).
macro_rules! go_struct {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $( $(#[$field_meta:meta])* $field:ident: $ty:ty => $json:literal, )*
        }
    ) => {
        $(#[$meta])*
        pub struct $name {
            $( $(#[$field_meta])* #[serde(rename = $json)] pub $field: $ty, )*
        }

        impl $crate::control::godecode::GoStruct for $name {
            const FIELDS: &'static [&'static str] = &[$($json),*];

            fn decode_field(
                &mut self,
                index: usize,
                value: &$crate::control::gojson::Value,
            ) -> Result<(), $crate::control::gojson::Error> {
                let mut fields = Self::FIELDS.iter();
                $(
                    if fields.next().is_some_and(|name| *name == Self::FIELDS[index]) {
                        return $crate::control::godecode::GoDecode::go_decode(&mut self.$field, value);
                    }
                )*
                Ok(())
            }
        }
    };
}
pub(crate) use go_struct;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::gojson::parse;

    #[test]
    fn exact_name_wins_over_folded_name() {
        // Go looks up the exact name first, then the folded one (decode.go object).
        assert_eq!(field_index("A", &["a", "A"]), Some(1));
        assert_eq!(field_index("a", &["A", "a"]), Some(1));
        assert_eq!(field_index("\u{212a}", &["k"]), Some(0));
        assert_eq!(field_index("\u{130}", &["i"]), None);
    }

    #[test]
    fn slices_reuse_the_backing_array_and_maps_merge() {
        let mut list = GoSlice::<String>::nil();
        let strings =
            |items: &[&str]| Some(items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        list.go_decode(&parse(br#"["a","b"]"#).unwrap()).unwrap();
        list.go_decode(&parse(br#"["c"]"#).unwrap()).unwrap();
        assert_eq!(list.as_slice().map(<[String]>::to_vec), strings(&["c"]));
        list.go_decode(&parse(br#"[null,null,null]"#).unwrap())
            .unwrap();
        assert_eq!(
            list.as_slice().map(<[String]>::to_vec),
            strings(&["c", "b", ""])
        );
        list.go_decode(&parse(b"[]").unwrap()).unwrap();
        list.go_decode(&parse(br#"[null]"#).unwrap()).unwrap();
        assert_eq!(list.as_slice().map(<[String]>::to_vec), strings(&[""]));
        list.go_decode(&parse(br#"["x","y"]"#).unwrap()).unwrap();
        list.go_decode(&parse(b"null").unwrap()).unwrap();
        assert!(list.is_nil());
        list.go_decode(&parse(br#"[null,null]"#).unwrap()).unwrap();
        assert_eq!(list.as_slice().map(<[String]>::to_vec), strings(&["", ""]));
        let mut map: Option<BTreeMap<String, i64>> = None;
        map.go_decode(&parse(br#"{"a":1}"#).unwrap()).unwrap();
        map.go_decode(&parse(br#"{"b":null}"#).unwrap()).unwrap();
        assert_eq!(
            map,
            Some(BTreeMap::from([("a".into(), 1), ("b".into(), 0)]))
        );
    }
}
