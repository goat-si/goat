//! Forward-compatible persisted string enums.
macro_rules! open_enum {
    ($(#[$meta:meta])* pub enum $name:ident => $known:ident { $($(#[$variant_meta:meta])* $variant:ident => $wire:literal,)* }) => {
        crate::open_enum! { $(#[$meta])* pub enum $name { $($(#[$variant_meta])* $variant => $wire,)* } }
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, ts_rs::TS, schemars::JsonSchema)]
        pub enum $known { $(#[serde(rename = $wire)] $variant,)* }
        impl<'de> serde::Deserialize<'de> for $known {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = <String as serde::Deserialize>::deserialize(deserializer)
                    .map_err(|_| serde::de::Error::custom("invalid enum value"))?;
                match value.as_str() { $($wire => Ok(Self::$variant),)* _ => Err(serde::de::Error::custom("invalid enum value")) }
            }
        }
        impl From<$known> for $name {
            fn from(value: $known) -> Self { match value { $($known::$variant => Self::$variant,)* } }
        }
        impl From<$name> for Option<$known> {
            fn from(value: $name) -> Self { match value { $($name::$variant => Some($known::$variant),)* $name::Unknown(_) => None } }
        }
    };
    ($(#[$meta:meta])* pub enum $name:ident { $($(#[$variant_meta:meta])* $variant:ident => $wire:literal,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$variant_meta])* $variant,)*
            /// A value written by a newer build.
            Unknown(String),
        }
        impl $name {
            pub fn as_str(&self) -> &str {
                match self { $(Self::$variant => $wire,)* Self::Unknown(value) => value }
            }
            pub fn is_known(&self) -> bool { !matches!(self, Self::Unknown(_)) }
        }
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = <String as serde::Deserialize>::deserialize(deserializer)?;
                Ok(match value.as_str() { $($wire => Self::$variant,)* _ => Self::Unknown(value) })
            }
        }
        impl ts_rs::TS for $name {
            type WithoutGenerics = Self;
            type OptionInnerType = Self;
            fn output_path() -> Option<std::path::PathBuf> { Some(format!("{}.ts", stringify!($name)).into()) }
            fn name(_: &ts_rs::Config) -> String { stringify!($name).to_owned() }
            fn inline(_: &ts_rs::Config) -> String {
                let mut values = vec![$(format!("\"{}\"", $wire),)*];
                values.push("(string & {})".to_owned());
                values.join(" | ")
            }
            fn decl(cfg: &ts_rs::Config) -> String { format!("type {} = {};", <Self as ts_rs::TS>::name(cfg), <Self as ts_rs::TS>::inline(cfg)) }
            fn decl_concrete(cfg: &ts_rs::Config) -> String { <Self as ts_rs::TS>::decl(cfg) }
        }
        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> { stringify!($name).into() }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!({"anyOf": [{"type": "string", "enum": [$($wire),*]}, {"type": "string"}]})
            }
        }
    };
}
pub(crate) use open_enum;
