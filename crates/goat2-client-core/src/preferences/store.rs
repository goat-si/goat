use serde_json::{Map, Value};

use crate::contracts::CoreContractError;

use super::{
    AgentVisibilityScope, ClientPreferences, NotificationPrivacyMode, PreferencesError,
    ThemePreference,
};

/// Maximum accepted JSON payload size for full preferences or JSON patches (64 KiB).
pub const MAX_PREFERENCES_JSON_BYTES: usize = 64 * 1024;
/// Maximum byte length of `active_machine_id`.
pub const MAX_MACHINE_ID_BYTES: usize = 128;
/// Maximum byte length of `locale` (BCP-47 tag or `"system"`).
pub const MAX_LOCALE_BYTES: usize = 32;

/// Explicit partial patch for [`ClientPreferences`].
///
/// `active_machine_id` uses `Option<Option<String>>` so callers can distinguish between
/// "leave unchanged" (`None`) and "explicitly clear active machine" (`Some(None)`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreferencesPatch {
    pub theme: Option<ThemePreference>,
    pub agent_visibility: Option<AgentVisibilityScope>,
    pub notification_privacy: Option<NotificationPrivacyMode>,
    pub compact_density: Option<bool>,
    pub haptics_enabled: Option<bool>,
    pub active_machine_id: Option<Option<String>>,
    pub live_activities_enabled: Option<bool>,
    pub sync_host_theme: Option<bool>,
    pub locale: Option<String>,
}

/// Deterministic in-memory client preferences store with atomic validated patching.
#[derive(Debug, Clone)]
pub struct PreferencesStore {
    current: ClientPreferences,
    revision: u64,
}

impl Default for PreferencesStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PreferencesStore {
    /// Create a store initialized with privacy-first defaults (`OwnedAgentsOnly`, `SafeGeneric`).
    pub fn new() -> Self {
        Self {
            current: ClientPreferences::default(),
            revision: 0,
        }
    }

    /// Rehydrate a store from a previously persisted JSON object, validating every field.
    pub fn from_json(raw_json: &str) -> Result<Self, PreferencesError> {
        let mut store = Self::new();
        store.apply_patch_json(raw_json)?;
        Ok(store)
    }

    /// Current validated preferences snapshot.
    pub fn snapshot(&self) -> ClientPreferences {
        self.current.clone()
    }

    /// Monotonic revision incremented on every mutating update.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Serialize the current preferences snapshot deterministically to JSON.
    pub fn to_json(&self) -> Result<String, PreferencesError> {
        serde_json::to_string(&self.current).map_err(|err| {
            PreferencesError::Contract(CoreContractError::Internal {
                reason: format!("failed to serialize preferences: {err}"),
            })
        })
    }

    /// Reset all preferences back to safety/privacy defaults.
    pub fn reset_defaults(&mut self) -> ClientPreferences {
        let defaults = ClientPreferences::default();
        if self.current != defaults {
            self.current = defaults;
            self.revision = self.revision.saturating_add(1);
        }
        self.current.clone()
    }

    /// Atomically validate and apply a typed [`PreferencesPatch`].
    ///
    /// On error, existing state and revision remain unchanged.
    pub fn apply_patch(
        &mut self,
        patch: PreferencesPatch,
    ) -> Result<ClientPreferences, PreferencesError> {
        let mut next = self.current.clone();

        if let Some(theme) = patch.theme {
            next.theme = theme;
        }
        if let Some(scope) = patch.agent_visibility {
            next.agent_visibility = scope;
        }
        if let Some(privacy) = patch.notification_privacy {
            next.notification_privacy = privacy;
        }
        if let Some(compact) = patch.compact_density {
            next.compact_density = compact;
        }
        if let Some(haptics) = patch.haptics_enabled {
            next.haptics_enabled = haptics;
        }
        if let Some(machine_update) = patch.active_machine_id {
            next.active_machine_id = match machine_update {
                None => None,
                Some(raw_id) => Some(validate_machine_id(&raw_id)?),
            };
        }
        if let Some(live_activities) = patch.live_activities_enabled {
            next.live_activities_enabled = live_activities;
        }
        if let Some(sync_host_theme) = patch.sync_host_theme {
            next.sync_host_theme = sync_host_theme;
        }
        if let Some(locale) = patch.locale {
            next.locale = validate_locale(&locale)?;
        }

        if next != self.current {
            self.current = next;
            self.revision = self.revision.saturating_add(1);
        }
        Ok(self.current.clone())
    }

    /// Parse, strictly validate, and atomically apply a JSON merge patch object.
    ///
    /// Accepts canonical camelCase keys (and snake_case aliases for ergonomics) while rejecting
    /// unknown keys, non-object JSON, oversized inputs, and mismatched types.
    pub fn apply_patch_json(
        &mut self,
        patch_json: &str,
    ) -> Result<ClientPreferences, PreferencesError> {
        if patch_json.len() > MAX_PREFERENCES_JSON_BYTES {
            return Err(PreferencesError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "preferences_json".into(),
                    limit: MAX_PREFERENCES_JSON_BYTES as u64,
                },
            ));
        }

        let value: Value = serde_json::from_str(patch_json).map_err(|_| {
            PreferencesError::Contract(CoreContractError::InvalidJson {
                context: "preferences patch".into(),
                reason: "payload is not valid JSON".into(),
            })
        })?;

        let Some(map) = value.as_object() else {
            return Err(PreferencesError::InvalidPreference {
                key: "$".into(),
                reason: "preferences patch must be a JSON object".into(),
            });
        };

        let patch = parse_patch_object(map)?;
        self.apply_patch(patch)
    }
}

fn parse_patch_object(map: &Map<String, Value>) -> Result<PreferencesPatch, PreferencesError> {
    let mut patch = PreferencesPatch::default();
    for (key, value) in map {
        match key.as_str() {
            "theme" => {
                patch.theme = Some(parse_theme(key, value)?);
            }
            "agentVisibility" | "agent_visibility" => {
                patch.agent_visibility = Some(parse_agent_visibility(key, value)?);
            }
            "notificationPrivacy" | "notification_privacy" => {
                patch.notification_privacy = Some(parse_notification_privacy(key, value)?);
            }
            "compactDensity" | "compact_density" => {
                patch.compact_density = Some(parse_bool(key, value)?);
            }
            "hapticsEnabled" | "haptics_enabled" => {
                patch.haptics_enabled = Some(parse_bool(key, value)?);
            }
            "activeMachineId" | "active_machine_id" => {
                patch.active_machine_id = Some(parse_optional_string(key, value)?);
            }
            "liveActivitiesEnabled" | "live_activities_enabled" => {
                patch.live_activities_enabled = Some(parse_bool(key, value)?);
            }
            "syncHostTheme" | "sync_host_theme" => {
                patch.sync_host_theme = Some(parse_bool(key, value)?);
            }
            "locale" => {
                let s = value
                    .as_str()
                    .ok_or_else(|| PreferencesError::InvalidPreference {
                        key: key.clone(),
                        reason: "expected string".into(),
                    })?;
                patch.locale = Some(s.to_owned());
            }
            unknown => {
                return Err(PreferencesError::InvalidPreference {
                    key: unknown.to_owned(),
                    reason: "unknown preference key".into(),
                });
            }
        }
    }
    Ok(patch)
}

fn parse_bool(key: &str, value: &Value) -> Result<bool, PreferencesError> {
    value
        .as_bool()
        .ok_or_else(|| PreferencesError::InvalidPreference {
            key: key.to_owned(),
            reason: "expected boolean".into(),
        })
}

fn parse_optional_string(key: &str, value: &Value) -> Result<Option<String>, PreferencesError> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        _ => Err(PreferencesError::InvalidPreference {
            key: key.to_owned(),
            reason: "expected string or null".into(),
        }),
    }
}

fn parse_theme(key: &str, value: &Value) -> Result<ThemePreference, PreferencesError> {
    let raw = value
        .as_str()
        .ok_or_else(|| PreferencesError::InvalidPreference {
            key: key.to_owned(),
            reason: "expected theme string (`system`, `light`, or `dark`)".into(),
        })?;
    match raw {
        "system" => Ok(ThemePreference::System),
        "light" => Ok(ThemePreference::Light),
        "dark" => Ok(ThemePreference::Dark),
        _ => Err(PreferencesError::InvalidPreference {
            key: key.to_owned(),
            reason: "unsupported theme value".into(),
        }),
    }
}

fn parse_agent_visibility(
    key: &str,
    value: &Value,
) -> Result<AgentVisibilityScope, PreferencesError> {
    let raw = value
        .as_str()
        .ok_or_else(|| PreferencesError::InvalidPreference {
            key: key.to_owned(),
            reason: "expected string (`owned_agents_only` or `all_workspace_agents`)".into(),
        })?;
    match raw {
        "owned_agents_only" => Ok(AgentVisibilityScope::OwnedAgentsOnly),
        "all_workspace_agents" => Ok(AgentVisibilityScope::AllWorkspaceAgents),
        _ => Err(PreferencesError::InvalidPreference {
            key: key.to_owned(),
            reason: "unsupported agent visibility value".into(),
        }),
    }
}

fn parse_notification_privacy(
    key: &str,
    value: &Value,
) -> Result<NotificationPrivacyMode, PreferencesError> {
    let raw = value
        .as_str()
        .ok_or_else(|| PreferencesError::InvalidPreference {
            key: key.to_owned(),
            reason: "expected string (`safe_generic` or `full_preview`)".into(),
        })?;
    match raw {
        "safe_generic" => Ok(NotificationPrivacyMode::SafeGeneric),
        "full_preview" => Ok(NotificationPrivacyMode::FullPreview),
        _ => Err(PreferencesError::InvalidPreference {
            key: key.to_owned(),
            reason: "unsupported notification privacy value".into(),
        }),
    }
}

fn validate_machine_id(raw: &str) -> Result<String, PreferencesError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_MACHINE_ID_BYTES {
        return Err(PreferencesError::InvalidPreference {
            key: "activeMachineId".into(),
            reason: format!("machine id must be 1..={MAX_MACHINE_ID_BYTES} bytes"),
        });
    }
    if trimmed.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return Err(PreferencesError::InvalidPreference {
            key: "activeMachineId".into(),
            reason: "machine id must not contain whitespace or control characters".into(),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_locale(raw: &str) -> Result<String, PreferencesError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_LOCALE_BYTES {
        return Err(PreferencesError::InvalidPreference {
            key: "locale".into(),
            reason: format!("locale must be 1..={MAX_LOCALE_BYTES} bytes"),
        });
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(PreferencesError::InvalidPreference {
            key: "locale".into(),
            reason: "locale contains invalid characters".into(),
        });
    }
    Ok(trimmed.to_owned())
}
