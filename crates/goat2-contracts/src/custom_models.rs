//! Custom model settings. v1 shapes: `packages/contracts/src/model.ts:102-114`
//! and `packages/contracts/src/settings.ts:604` at origin/dev.
//!
//! JSON Schema counts Unicode scalar values, not UTF-16 units, and cannot detect two
//! different objects with the same normalized slug. Serde enforces those constraints.

use std::collections::HashSet;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

use crate::probe::ModelCapabilities;

pub const CUSTOM_MODELS_MAX: usize = 200;
pub const CUSTOM_MODEL_TEXT_MAX_UTF16: usize = 256;
pub const DUPLICATE_CUSTOM_MODEL_SLUG: &str = "duplicate custom model slug";
const INVALID_ENTRY: &str = "invalid custom model entry";
const TOO_MANY: &str = "too many custom models";

fn normalized_slug(slug: &str) -> Option<&str> {
    let slug = slug.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    (!slug.is_empty() && slug.encode_utf16().count() <= CUSTOM_MODEL_TEXT_MAX_UTF16).then_some(slug)
}

/// Normalized in memory on read and emitted as an object on write.
#[derive(Debug, Clone, PartialEq, Eq, TS)]
pub struct CustomModelEntry {
    pub slug: String,
    #[ts(optional)]
    pub name: Option<String>,
    #[ts(optional)]
    pub capabilities: Option<ModelCapabilities>,
}

#[derive(Deserialize)]
struct EntryObject {
    slug: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    name: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    capabilities: Option<ModelCapabilities>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum EntryInput {
    Slug(String),
    Object(EntryObject),
}

impl<'de> Deserialize<'de> for CustomModelEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (slug, name, capabilities) = match EntryInput::deserialize(deserializer)? {
            EntryInput::Slug(slug) => (slug, None, None),
            EntryInput::Object(entry) => (entry.slug, entry.name, entry.capabilities),
        };
        let slug = normalized_slug(&slug).ok_or_else(|| serde::de::Error::custom(INVALID_ENTRY))?;
        if name
            .as_ref()
            .is_some_and(|s| s.encode_utf16().count() > CUSTOM_MODEL_TEXT_MAX_UTF16)
        {
            return Err(serde::de::Error::custom(INVALID_ENTRY));
        }
        Ok(Self {
            slug: slug.to_owned(),
            name,
            capabilities,
        })
    }
}

impl Serialize for CustomModelEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let slug =
            normalized_slug(&self.slug).ok_or_else(|| serde::ser::Error::custom(INVALID_ENTRY))?;
        if self
            .name
            .as_ref()
            .is_some_and(|s| s.encode_utf16().count() > CUSTOM_MODEL_TEXT_MAX_UTF16)
        {
            return Err(serde::ser::Error::custom(INVALID_ENTRY));
        }
        let mut entry = serializer.serialize_struct(
            "CustomModelEntry",
            1 + usize::from(self.name.is_some()) + usize::from(self.capabilities.is_some()),
        )?;
        entry.serialize_field("slug", slug)?;
        if let Some(name) = &self.name {
            entry.serialize_field("name", name)?;
        }
        if let Some(capabilities) = &self.capabilities {
            entry.serialize_field("capabilities", capabilities)?;
        }
        entry.end()
    }
}

/// Schema for the legacy string or object input form.
pub fn custom_model_entry_schema(generator: &mut SchemaGenerator) -> Schema {
    let capabilities = generator.subschema_for::<ModelCapabilities>();
    json_schema!({
        "anyOf": [
            {"type": "string", "minLength": 1, "maxLength": 256, "pattern": "\\S"},
            {"type": "object", "required": ["slug"], "properties": {
                "slug": {"type": "string", "minLength": 1, "maxLength": 256, "pattern": "\\S"},
                "name": {"type": "string", "maxLength": 256},
                "capabilities": capabilities
            }}
        ]
    })
}

impl JsonSchema for CustomModelEntry {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "CustomModelEntry".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        custom_model_entry_schema(generator)
    }
}

/// List wrapper validates duplicates on read and write, including normalized slugs.
#[derive(Debug, Clone, Default, PartialEq, Eq, TS)]
pub struct CustomModelList(pub Vec<CustomModelEntry>);

fn validate_list(entries: &[CustomModelEntry]) -> Result<(), &'static str> {
    if entries.len() > CUSTOM_MODELS_MAX {
        return Err(TOO_MANY);
    }
    let mut slugs = HashSet::with_capacity(entries.len());
    for entry in entries {
        let slug = normalized_slug(&entry.slug).ok_or(INVALID_ENTRY)?;
        if !slugs.insert(slug) {
            return Err(DUPLICATE_CUSTOM_MODEL_SLUG);
        }
    }
    Ok(())
}

/// Serde adapter for a `Vec<CustomModelEntry>` field.
pub mod custom_model_list {
    use super::*;
    pub fn serialize<S: Serializer>(
        entries: &[CustomModelEntry],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        validate_list(entries).map_err(serde::ser::Error::custom)?;
        entries.serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<CustomModelEntry>, D::Error> {
        let entries = Vec::<CustomModelEntry>::deserialize(deserializer)?;
        validate_list(&entries).map_err(serde::de::Error::custom)?;
        Ok(entries)
    }
}

impl Serialize for CustomModelList {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        custom_model_list::serialize(&self.0, serializer)
    }
}
impl<'de> Deserialize<'de> for CustomModelList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        custom_model_list::deserialize(deserializer).map(Self)
    }
}

/// Schema adapter for a list field, including exact JSON-value uniqueness.
pub fn custom_model_list_schema(generator: &mut SchemaGenerator) -> Schema {
    let items = generator.subschema_for::<CustomModelEntry>();
    json_schema!({"type": "array", "maxItems": 200, "uniqueItems": true, "items": items})
}
impl JsonSchema for CustomModelList {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "CustomModelList".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        custom_model_list_schema(generator)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_and_object_forms_normalize_and_write_objects() {
        let entries: CustomModelList = serde_json::from_value(
            json!(["  alpha  ", {"slug":" beta ", "name":"Beta", "capabilities":{}}]),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(entries).unwrap(),
            json!([{"slug":"alpha"}, {"slug":"beta", "name":"Beta", "capabilities":{}}])
        );
    }

    #[test]
    fn bounds_duplicates_and_write_validation() {
        assert!(serde_json::from_value::<CustomModelList>(json!([" "])).is_err());
        assert!(serde_json::from_value::<CustomModelList>(json!(["😀".repeat(129)])).is_err());
        assert!(
            serde_json::from_value::<CustomModelList>(
                json!([{ "slug":"a", "name":"😀".repeat(129) }])
            )
            .is_err()
        );
        let error = serde_json::from_value::<CustomModelList>(
            json!([" a ", {"slug":"a", "name":"different"}]),
        )
        .unwrap_err();
        assert!(error.to_string().contains(DUPLICATE_CUSTOM_MODEL_SLUG));
        let entries = CustomModelList(vec![
            CustomModelEntry {
                slug: "a".into(),
                name: None,
                capabilities: None,
            },
            CustomModelEntry {
                slug: " a ".into(),
                name: None,
                capabilities: None,
            },
        ]);
        assert!(
            serde_json::to_value(entries)
                .unwrap_err()
                .to_string()
                .contains(DUPLICATE_CUSTOM_MODEL_SLUG)
        );
        assert!(
            serde_json::from_value::<CustomModelList>(json!(
                (0..201).map(|n| n.to_string()).collect::<Vec<_>>()
            ))
            .is_err()
        );
        assert!(
            serde_json::from_value::<CustomModelList>(json!([{ "slug":"a", "name":null }]))
                .is_err()
        );
    }
}
