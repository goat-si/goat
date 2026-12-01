//! Model preferences and settings operations, adapted from GOAT 1
//! `packages/contracts/src/settings.ts:238-251,1651-1659` (origin/dev).
//!
//! The compact JSON encoding of a complete `ModelPreferences` is limited to 1 MiB on
//! both serialization and deserialization. This is a semantic budget: transport framing,
//! whitespace and other settings are outside it. JSON Schema expresses per-list limits and
//! provider syntax; UTF-16 length and the aggregate byte budget require serde validation.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _, ser::Error as _};
use ts_rs::TS;

use crate::ids::ProviderInstanceId;

pub const MODEL_PREFERENCES_MAX_BYTES: usize = 1024 * 1024;
pub const MODEL_PREFERENCES_MAX_ITEMS: usize = 500;
pub const MODEL_SLUG_MAX_UTF16: usize = 256;
const INVALID: &str = "invalid model preferences";
const TOO_LARGE: &str = "model preferences exceed byte budget";

fn provider_valid(value: &ProviderInstanceId) -> bool {
    let s = value.as_str();
    let mut chars = s.bytes();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && s.len() <= 64
        && chars.all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}
fn slug_valid(value: &str) -> bool {
    value.encode_utf16().count() <= MODEL_SLUG_MAX_UTF16
}
fn check_provider(value: &ProviderInstanceId) -> Result<(), &'static str> {
    if provider_valid(value) {
        Ok(())
    } else {
        Err(INVALID)
    }
}
fn check_slug(value: &str) -> Result<(), &'static str> {
    if slug_valid(value) {
        Ok(())
    } else {
        Err(INVALID)
    }
}
fn check_list<T>(
    values: &[T],
    check: impl Fn(&T) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if values.len() > MODEL_PREFERENCES_MAX_ITEMS {
        return Err(INVALID);
    }
    for value in values {
        check(value)?;
    }
    Ok(())
}
fn provider_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"string", "minLength":1, "maxLength":64, "pattern":"^[a-zA-Z][a-zA-Z0-9_-]*$"})
}
fn slug_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // JSON Schema counts Unicode scalar values, so the UTF-16 limit is also checked by serde.
    schemars::json_schema!({"type":"string", "maxLength":256})
}
fn slug_list_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let item = slug_schema(generator);
    schemars::json_schema!({"type":"array", "maxItems":500, "items":item})
}
fn provider_map_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let value = generator.subschema_for::<ProviderModelPreference>();
    let key = provider_schema(generator);
    schemars::json_schema!({"type":"object", "propertyNames":key, "additionalProperties":value})
}

/// A favorite model, identified within a provider instance.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelFavorite {
    #[schemars(schema_with = "provider_schema")]
    pub provider: ProviderInstanceId,
    #[schemars(schema_with = "slug_schema")]
    pub model: String,
}
impl ModelFavorite {
    fn validate(&self) -> Result<(), &'static str> {
        check_provider(&self.provider)?;
        check_slug(&self.model)
    }
}

/// Per-provider hidden models and explicit order.
#[derive(Debug, Clone, PartialEq, Eq, Default, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelPreference {
    #[schemars(schema_with = "slug_list_schema")]
    pub hidden_models: Vec<String>,
    #[schemars(schema_with = "slug_list_schema")]
    pub model_order: Vec<String>,
}
impl ProviderModelPreference {
    fn validate(&self) -> Result<(), &'static str> {
        check_list(&self.hidden_models, |s| check_slug(s))?;
        check_list(&self.model_order, |s| check_slug(s))
    }
}

/// Complete model preferences. Validation is performed when reading or writing serde values.
#[derive(Debug, Clone, PartialEq, Eq, Default, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelPreferences {
    #[schemars(length(max = 500))]
    pub favorites: Vec<ModelFavorite>,
    #[schemars(schema_with = "provider_map_schema")]
    pub provider_model_preferences: BTreeMap<ProviderInstanceId, ProviderModelPreference>,
}
impl ModelPreferences {
    /// Check all limits, including compact JSON size. Errors never include supplied values.
    pub fn validate(&self) -> Result<(), &'static str> {
        check_list(&self.favorites, ModelFavorite::validate)?;
        for (provider, prefs) in &self.provider_model_preferences {
            check_provider(provider)?;
            prefs.validate()?;
        }
        let bytes = serde_json::to_vec(&ModelPreferencesWireRef {
            favorites: &self.favorites,
            provider_model_preferences: &self.provider_model_preferences,
        })
        .map_err(|_| INVALID)?;
        if bytes.len() > MODEL_PREFERENCES_MAX_BYTES {
            return Err(TOO_LARGE);
        }
        Ok(())
    }
}

/// One favorite toggle in `setModelFavorites`.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetModelFavorite {
    #[schemars(schema_with = "provider_schema")]
    pub provider: ProviderInstanceId,
    #[schemars(schema_with = "slug_schema")]
    pub model: String,
    pub favorite: bool,
}
impl SetModelFavorite {
    fn validate(&self) -> Result<(), &'static str> {
        check_provider(&self.provider)?;
        check_slug(&self.model)
    }
}

/// One visibility toggle in `setModelsHidden`.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetModelHidden {
    #[schemars(schema_with = "provider_schema")]
    pub provider: ProviderInstanceId,
    #[schemars(schema_with = "slug_schema")]
    pub model: String,
    pub hidden: bool,
}
impl SetModelHidden {
    fn validate(&self) -> Result<(), &'static str> {
        check_provider(&self.provider)?;
        check_slug(&self.model)
    }
}

/// Replacement order for one provider.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetProviderModelOrder {
    #[schemars(schema_with = "provider_schema")]
    pub provider: ProviderInstanceId,
    #[schemars(schema_with = "slug_list_schema")]
    pub model_order: Vec<String>,
}
impl SetProviderModelOrder {
    fn validate(&self) -> Result<(), &'static str> {
        check_provider(&self.provider)?;
        check_list(&self.model_order, |s| check_slug(s))
    }
}

/// Optional operation fields in a settings patch; missing fields are omitted on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Default, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelPreferenceOperations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "Vec<SetModelFavorite>", length(max = 500))]
    pub set_model_favorites: Option<Vec<SetModelFavorite>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "Vec<SetModelHidden>", length(max = 500))]
    pub set_models_hidden: Option<Vec<SetModelHidden>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "SetProviderModelOrder")]
    pub set_provider_model_order: Option<SetProviderModelOrder>,
}
impl ModelPreferenceOperations {
    pub fn validate(&self) -> Result<(), &'static str> {
        if let Some(v) = &self.set_model_favorites {
            check_list(v, SetModelFavorite::validate)?;
        }
        if let Some(v) = &self.set_models_hidden {
            check_list(v, SetModelHidden::validate)?;
        }
        if let Some(v) = &self.set_provider_model_order {
            v.validate()?;
        }
        Ok(())
    }
}

// Wire mirrors allow the public structs to validate on both serde paths, including values
// constructed directly in Rust. Unknown fields follow the other settings contracts.
macro_rules! wire {
    ($name:ident, $wire:ident, $wire_ref:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct $wire { $($field: $ty),* }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct $wire_ref<'a> { $($field: &'a $ty),* }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.validate().map_err(S::Error::custom)?;
                $wire_ref { $($field: &self.$field),* }.serialize(serializer)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = $wire::deserialize(deserializer).map_err(|_| D::Error::custom(INVALID))?;
                let value = Self { $($field: raw.$field),* };
                value.validate().map_err(D::Error::custom)?;
                Ok(value)
            }
        }
    }
}
wire!(
    ModelFavorite,
    ModelFavoriteWire,
    ModelFavoriteWireRef {
        provider: ProviderInstanceId,
        model: String
    }
);
wire!(ProviderModelPreference, ProviderModelPreferenceWire, ProviderModelPreferenceWireRef { hidden_models: Vec<String>, model_order: Vec<String> });
wire!(ModelPreferences, ModelPreferencesWire, ModelPreferencesWireRef { favorites: Vec<ModelFavorite>, provider_model_preferences: BTreeMap<ProviderInstanceId, ProviderModelPreference> });
wire!(
    SetModelFavorite,
    SetModelFavoriteWire,
    SetModelFavoriteWireRef {
        provider: ProviderInstanceId,
        model: String,
        favorite: bool
    }
);
wire!(
    SetModelHidden,
    SetModelHiddenWire,
    SetModelHiddenWireRef {
        provider: ProviderInstanceId,
        model: String,
        hidden: bool
    }
);
wire!(SetProviderModelOrder, SetProviderModelOrderWire, SetProviderModelOrderWireRef { provider: ProviderInstanceId, model_order: Vec<String> });

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelPreferenceOperationsWire {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    set_model_favorites: Option<Vec<SetModelFavorite>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    set_models_hidden: Option<Vec<SetModelHidden>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    set_provider_model_order: Option<SetProviderModelOrder>,
}
impl Serialize for ModelPreferenceOperations {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.validate().map_err(S::Error::custom)?;
        ModelPreferenceOperationsWire {
            set_model_favorites: self.set_model_favorites.clone(),
            set_models_hidden: self.set_models_hidden.clone(),
            set_provider_model_order: self.set_provider_model_order.clone(),
        }
        .serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for ModelPreferenceOperations {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = ModelPreferenceOperationsWire::deserialize(deserializer)
            .map_err(|_| D::Error::custom(INVALID))?;
        let value = Self {
            set_model_favorites: raw.set_model_favorites,
            set_models_hidden: raw.set_models_hidden,
            set_provider_model_order: raw.set_provider_model_order,
        };
        value.validate().map_err(D::Error::custom)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validation_runs_on_read_and_write() {
        let mut value = ModelPreferences::default();
        value.favorites.push(ModelFavorite {
            provider: ProviderInstanceId::from("codex"),
            model: "😀".repeat(128),
        });
        let json = serde_json::to_string(&value).unwrap();
        assert_eq!(
            serde_json::from_str::<ModelPreferences>(&json).unwrap(),
            value
        );
        value.favorites[0].model.push('x');
        assert!(serde_json::to_string(&value).is_err());
        assert!(serde_json::from_value::<ModelPreferences>(
            json!({"favorites":[{"provider":"bad key", "model":"x"}],"providerModelPreferences":{}})
        )
        .is_err());
        assert!(serde_json::from_value::<ModelPreferences>(json!({"favorites":[],"providerModelPreferences":{"1bad":{"hiddenModels":[],"modelOrder":[]}}})).is_err());
        assert!(
            serde_json::from_value::<ModelPreferenceOperations>(json!({"setModelsHidden":null}))
                .is_err()
        );
    }

    #[test]
    fn list_and_total_byte_limits_apply() {
        let mut value = ModelPreferences {
            favorites: vec![
                ModelFavorite {
                    provider: ProviderInstanceId::from("p"),
                    model: "m".into()
                };
                501
            ],
            ..Default::default()
        };
        assert!(serde_json::to_string(&value).is_err());
        value.favorites.clear();
        for n in 0..10 {
            value.provider_model_preferences.insert(
                ProviderInstanceId::new(format!("p{n}")),
                ProviderModelPreference {
                    hidden_models: vec!["😀".repeat(128); 250],
                    model_order: vec![],
                },
            );
        }
        assert_eq!(value.validate(), Err(TOO_LARGE));
        assert!(serde_json::to_string(&value).is_err());
        let wire = ModelPreferencesWireRef {
            favorites: &value.favorites,
            provider_model_preferences: &value.provider_model_preferences,
        };
        let json = serde_json::to_string(&wire).unwrap();
        assert!(serde_json::from_str::<ModelPreferences>(&json).is_err());
    }
}
