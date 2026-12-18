use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::{NotificationError, PushPlatform};

/// Maximum length of a logical device identifier.
pub const MAX_DEVICE_ID_BYTES: usize = 128;
/// Maximum length of an iOS bundle identifier or Android application ID.
pub const MAX_BUNDLE_ID_BYTES: usize = 128;
/// Maximum length of an APNs or FCM device push token.
pub const MAX_PUSH_TOKEN_BYTES: usize = 1024;
/// Maximum registrations held in one local registry instance.
pub const MAX_PUSH_REGISTRATIONS: usize = 32;

/// Composite registration key enforcing strict side-by-side app coexistence safety.
///
/// Production, native preview, and dev builds installed on the same physical device carry distinct
/// `bundle_id` values and therefore occupy strictly disjoint registry slots.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRegistrationKey {
    pub device_id: String,
    pub bundle_id: String,
}

/// Input parameters for registering or updating a push token.
#[derive(Clone, PartialEq, Eq)]
pub struct RegisterPushInput {
    pub device_id: String,
    pub bundle_id: String,
    pub platform: PushPlatform,
    pub push_token: String,
    pub aps_environment: Option<String>,
    pub app_version: Option<String>,
    pub notifications_enabled: bool,
    pub updated_at_ms: u64,
}

impl fmt::Debug for RegisterPushInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisterPushInput")
            .field("device_id", &self.device_id)
            .field("bundle_id", &self.bundle_id)
            .field("platform", &self.platform)
            .field("push_token", &"[REDACTED]")
            .field("aps_environment", &self.aps_environment)
            .field("app_version", &self.app_version)
            .field("notifications_enabled", &self.notifications_enabled)
            .field("updated_at_ms", &self.updated_at_ms)
            .finish()
    }
}

/// Stored push token registration record keyed by [`PushRegistrationKey`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRegistrationRecord {
    pub key: PushRegistrationKey,
    pub platform: PushPlatform,
    pub push_token: String,
    pub aps_environment: Option<String>,
    pub app_version: Option<String>,
    pub notifications_enabled: bool,
    pub updated_at_ms: u64,
    pub generation: u64,
}

impl fmt::Debug for PushRegistrationRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushRegistrationRecord")
            .field("key", &self.key)
            .field("platform", &self.platform)
            .field("push_token", &"[REDACTED]")
            .field("aps_environment", &self.aps_environment)
            .field("app_version", &self.app_version)
            .field("notifications_enabled", &self.notifications_enabled)
            .field("updated_at_ms", &self.updated_at_ms)
            .field("generation", &self.generation)
            .finish()
    }
}

/// Side-by-side-safe push token registry keyed strictly by `(device_id, bundle_id)`.
#[derive(Debug, Default, Clone)]
pub struct PushTokenRegistry {
    records: BTreeMap<PushRegistrationKey, PushRegistrationRecord>,
}

impl PushTokenRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or update the registration for `(device_id, bundle_id)`.
    ///
    /// Returns `(record, changed)` where `changed` is `false` when the token and metadata match
    /// the currently stored registration for that exact `(device_id, bundle_id)` key.
    pub fn register(
        &mut self,
        input: RegisterPushInput,
    ) -> Result<(PushRegistrationRecord, bool), NotificationError> {
        let key = PushRegistrationKey {
            device_id: validate_device_id(&input.device_id)?,
            bundle_id: validate_bundle_id(&input.bundle_id)?,
        };
        let push_token = validate_push_token(&input.push_token)?;
        let aps_environment = validate_aps_environment(input.platform, input.aps_environment)?;
        let app_version = validate_optional_version(input.app_version)?;

        if let Some(existing) = self.records.get(&key)
            && existing.platform == input.platform
            && existing.push_token == push_token
            && existing.aps_environment == aps_environment
            && existing.app_version == app_version
            && existing.notifications_enabled == input.notifications_enabled
        {
            return Ok((existing.clone(), false));
        }

        if !self.records.contains_key(&key) && self.records.len() >= MAX_PUSH_REGISTRATIONS {
            return Err(NotificationError::RegistrationFailed {
                reason: format!("registry capacity of {MAX_PUSH_REGISTRATIONS} reached"),
            });
        }

        let next_gen = self
            .records
            .get(&key)
            .map_or(1, |r| r.generation.saturating_add(1));

        let record = PushRegistrationRecord {
            key: key.clone(),
            platform: input.platform,
            push_token,
            aps_environment,
            app_version,
            notifications_enabled: input.notifications_enabled,
            updated_at_ms: input.updated_at_ms,
            generation: next_gen,
        };
        self.records.insert(key, record.clone());
        Ok((record, true))
    }

    /// Rotate the push token for an existing `(device_id, bundle_id)` registration.
    pub fn rotate_token(
        &mut self,
        device_id: &str,
        bundle_id: &str,
        new_push_token: &str,
        updated_at_ms: u64,
    ) -> Result<PushRegistrationRecord, NotificationError> {
        let key = PushRegistrationKey {
            device_id: validate_device_id(device_id)?,
            bundle_id: validate_bundle_id(bundle_id)?,
        };
        let validated_token = validate_push_token(new_push_token)?;
        let Some(existing) = self.records.get_mut(&key) else {
            return Err(NotificationError::RegistrationFailed {
                reason: "no existing push registration for (device_id, bundle_id)".into(),
            });
        };
        if existing.push_token != validated_token {
            existing.push_token = validated_token;
            existing.updated_at_ms = updated_at_ms;
            existing.generation = existing.generation.saturating_add(1);
        }
        Ok(existing.clone())
    }

    /// Remove only the exact `(device_id, bundle_id)` registration, preserving sibling apps.
    pub fn unregister(&mut self, device_id: &str, bundle_id: &str) -> bool {
        let key = PushRegistrationKey {
            device_id: device_id.trim().to_owned(),
            bundle_id: bundle_id.trim().to_owned(),
        };
        self.records.remove(&key).is_some()
    }

    /// Look up the registration for an exact `(device_id, bundle_id)` pair.
    pub fn get(&self, device_id: &str, bundle_id: &str) -> Option<&PushRegistrationRecord> {
        let key = PushRegistrationKey {
            device_id: device_id.trim().to_owned(),
            bundle_id: bundle_id.trim().to_owned(),
        };
        self.records.get(&key)
    }

    /// List all registrations associated with a specific `device_id` (across side-by-side bundles).
    pub fn list_for_device(&self, device_id: &str) -> Vec<PushRegistrationRecord> {
        let target = device_id.trim();
        self.records
            .values()
            .filter(|rec| rec.key.device_id == target)
            .cloned()
            .collect()
    }

    /// List all active registrations in deterministic key order.
    pub fn list_all(&self) -> Vec<PushRegistrationRecord> {
        self.records.values().cloned().collect()
    }

    /// Total number of stored `(device_id, bundle_id)` registrations.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether no push registrations are stored.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

fn validate_device_id(raw: &str) -> Result<String, NotificationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_DEVICE_ID_BYTES {
        return Err(NotificationError::RegistrationFailed {
            reason: format!("device_id must be 1..={MAX_DEVICE_ID_BYTES} bytes"),
        });
    }
    if trimmed.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return Err(NotificationError::RegistrationFailed {
            reason: "device_id must not contain whitespace or control characters".into(),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_bundle_id(raw: &str) -> Result<String, NotificationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_BUNDLE_ID_BYTES {
        return Err(NotificationError::RegistrationFailed {
            reason: format!("bundle_id must be 1..={MAX_BUNDLE_ID_BYTES} bytes"),
        });
    }
    if !trimmed.contains('.')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(NotificationError::RegistrationFailed {
            reason: "bundle_id must be a valid reverse-DNS identifier".into(),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_push_token(raw: &str) -> Result<String, NotificationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PUSH_TOKEN_BYTES {
        return Err(NotificationError::RegistrationFailed {
            reason: format!("push_token must be 1..={MAX_PUSH_TOKEN_BYTES} bytes"),
        });
    }
    if trimmed.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return Err(NotificationError::RegistrationFailed {
            reason: "push_token contains whitespace or control characters".into(),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_aps_environment(
    platform: PushPlatform,
    raw: Option<String>,
) -> Result<Option<String>, NotificationError> {
    let Some(env) = raw else {
        return Ok(None);
    };
    let normalized = env.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Ok(None);
    }
    if platform != PushPlatform::Apns {
        return Err(NotificationError::RegistrationFailed {
            reason: "aps_environment is only valid for APNs registrations".into(),
        });
    }
    match normalized.as_str() {
        "production" | "sandbox" | "development" => Ok(Some(normalized)),
        _ => Err(NotificationError::RegistrationFailed {
            reason: "aps_environment must be `production`, `sandbox`, or `development`".into(),
        }),
    }
}

fn validate_optional_version(raw: Option<String>) -> Result<Option<String>, NotificationError> {
    let Some(ver) = raw else {
        return Ok(None);
    };
    let trimmed = ver.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > 64 || trimmed.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(NotificationError::RegistrationFailed {
            reason: "app_version is invalid".into(),
        });
    }
    Ok(Some(trimmed.to_owned()))
}
