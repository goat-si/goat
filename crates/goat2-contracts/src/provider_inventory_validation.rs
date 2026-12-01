//! Bounds for provider inventory, on both serialization and deserialization.
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};

fn check_string(value: &str, max: usize) -> Result<(), &'static str> {
    if value.is_empty()
        || value.trim_matches(crate::serde_util::is_ecmascript_whitespace) != value
        || value.encode_utf16().count() > max
    {
        Err("expected a trimmed nonblank bounded string")
    } else {
        Ok(())
    }
}
macro_rules! strings {
    ($required:ident, $optional:ident, $max:expr) => {
        pub mod $required {
            use super::*;
            pub fn serialize<S: Serializer>(value: &String, s: S) -> Result<S::Ok, S::Error> {
                check_string(value, $max).map_err(ser::Error::custom)?;
                value.serialize(s)
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
                let v = String::deserialize(d)?
                    .trim_matches(crate::serde_util::is_ecmascript_whitespace)
                    .to_owned();
                check_string(&v, $max).map_err(de::Error::custom)?;
                Ok(v)
            }
        }
        #[allow(dead_code)] // Some bounds are only needed on required fields.
        pub mod $optional {
            use super::*;
            pub fn serialize<S: Serializer>(
                value: &Option<String>,
                s: S,
            ) -> Result<S::Ok, S::Error> {
                if let Some(v) = value {
                    check_string(v, $max).map_err(ser::Error::custom)?;
                }
                value.serialize(s)
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(
                d: D,
            ) -> Result<Option<String>, D::Error> {
                $required::deserialize(d).map(Some)
            }
        }
    };
}
strings!(s256, s256_opt, 256);
strings!(s1024, s1024_opt, 1024);
strings!(s4096, s4096_opt, 4096);
macro_rules! lists {
    ($required:ident, $optional:ident, $max:expr) => {
        #[allow(dead_code)] // Some bounds are only needed on optional fields.
        pub mod $required {
            use super::*;
            pub fn serialize<S: Serializer, T: Serialize>(
                value: &Vec<T>,
                s: S,
            ) -> Result<S::Ok, S::Error> {
                if value.len() > $max {
                    return Err(ser::Error::custom("inventory list too long"));
                }
                value.serialize(s)
            }
            pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
                d: D,
            ) -> Result<Vec<T>, D::Error> {
                let value = Vec::<T>::deserialize(d)?;
                if value.len() > $max {
                    return Err(de::Error::custom("inventory list too long"));
                }
                Ok(value)
            }
        }
        pub mod $optional {
            use super::*;
            pub fn serialize<S: Serializer, T: Serialize>(
                value: &Option<Vec<T>>,
                s: S,
            ) -> Result<S::Ok, S::Error> {
                if let Some(v) = value
                    && v.len() > $max
                {
                    return Err(ser::Error::custom("inventory list too long"));
                }
                value.serialize(s)
            }
            pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
                d: D,
            ) -> Result<Option<Vec<T>>, D::Error> {
                $required::deserialize(d).map(Some)
            }
        }
    };
}
lists!(list500, list500_opt, 500);
lists!(list32, list32_opt, 32);
