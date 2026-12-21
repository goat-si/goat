//! Encrypted host vault storage and masked status for Live Voice BYOK API keys.
//!
//! All 4 BYOK providers (`elevenlabs`, `openai`, `gemini`, `xai`) store their explicit
//! API keys exclusively inside `ManagedSecretsVault` (`<data_dir>/secrets/`, `0600` `.bin`)
//! with environment-variable fallback. Plaintext keys are NEVER persisted in `settings.json`,
//! NEVER logged, and NEVER echoed back to any client.

use std::path::Path;

use goat2_contracts::{
    LiveVoiceByokConfigSnapshot, LiveVoiceByokProvider, LiveVoiceKeySource,
    LiveVoiceProviderStatus, LiveVoiceSettings, LiveVoiceVoiceOption, SecretPlaintext, SecretScope,
};
use goat2_host_secrets::{CreateManagedSecretInput, ManagedSecretsVault, system_clock};

use super::auth_guard::{
    AuthGuardError, CONSUMER_OAUTH_PROXYING_ALLOWED, ValidatedByokApiKey,
    resolve_byok_api_key_from_env, validate_byok_api_key,
};
use super::{DEFAULT_REALTIME_VOICES, LiveVoiceError};

pub const ALL_BYOK_PROVIDERS: [LiveVoiceByokProvider; 4] = [
    LiveVoiceByokProvider::Elevenlabs,
    LiveVoiceByokProvider::Openai,
    LiveVoiceByokProvider::Gemini,
    LiveVoiceByokProvider::Xai,
];

pub const SECRET_ELEVENLABS_API_KEY: &str = "ELEVENLABS_API_KEY";
pub const SECRET_OPENAI_API_KEY: &str = "OPENAI_API_KEY";
pub const SECRET_GEMINI_API_KEY: &str = "GEMINI_API_KEY";
pub const SECRET_XAI_API_KEY: &str = "XAI_API_KEY";

pub const DEFAULT_ELEVENLABS_VOICE_ID: &str = "JBFqnCBsd6RMkjVDRZzb";
pub const DEFAULT_OPENAI_VOICE_ID: &str = "marin";
pub const DEFAULT_GEMINI_VOICE_ID: &str = "Kore";
pub const DEFAULT_XAI_VOICE_ID: &str = "eve";

pub fn secret_spec(provider: LiveVoiceByokProvider) -> (&'static str, &'static str) {
    match provider {
        LiveVoiceByokProvider::Elevenlabs => (SECRET_ELEVENLABS_API_KEY, "api.elevenlabs.io"),
        LiveVoiceByokProvider::Openai => (SECRET_OPENAI_API_KEY, "api.openai.com"),
        LiveVoiceByokProvider::Gemini => {
            (SECRET_GEMINI_API_KEY, "generativelanguage.googleapis.com")
        }
        LiveVoiceByokProvider::Xai => (SECRET_XAI_API_KEY, "api.x.ai"),
    }
}

pub fn provider_slug(provider: LiveVoiceByokProvider) -> &'static str {
    match provider {
        LiveVoiceByokProvider::Elevenlabs => "elevenlabs",
        LiveVoiceByokProvider::Openai => "openai",
        LiveVoiceByokProvider::Gemini => "gemini",
        LiveVoiceByokProvider::Xai => "xai",
    }
}

pub fn parse_provider_slug(raw: &str) -> Option<LiveVoiceByokProvider> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "elevenlabs" => Some(LiveVoiceByokProvider::Elevenlabs),
        "openai" => Some(LiveVoiceByokProvider::Openai),
        "gemini" | "google" => Some(LiveVoiceByokProvider::Gemini),
        "xai" | "grok" => Some(LiveVoiceByokProvider::Xai),
        _ => None,
    }
}

pub fn provider_label(provider: LiveVoiceByokProvider) -> &'static str {
    match provider {
        LiveVoiceByokProvider::Elevenlabs => "ElevenLabs",
        LiveVoiceByokProvider::Openai => "OpenAI",
        LiveVoiceByokProvider::Gemini => "Gemini",
        LiveVoiceByokProvider::Xai => "Grok (xAI)",
    }
}

pub fn default_voice(provider: LiveVoiceByokProvider) -> &'static str {
    match provider {
        LiveVoiceByokProvider::Elevenlabs => DEFAULT_ELEVENLABS_VOICE_ID,
        LiveVoiceByokProvider::Openai => DEFAULT_OPENAI_VOICE_ID,
        LiveVoiceByokProvider::Gemini => DEFAULT_GEMINI_VOICE_ID,
        LiveVoiceByokProvider::Xai => DEFAULT_XAI_VOICE_ID,
    }
}

pub fn curated_voices(provider: LiveVoiceByokProvider) -> Vec<LiveVoiceVoiceOption> {
    match provider {
        LiveVoiceByokProvider::Elevenlabs => vec![
            voice("JBFqnCBsd6RMkjVDRZzb", "George", Some("premade")),
            voice("21m00Tcm4TlvDq8ikWAM", "Rachel", Some("premade")),
            voice("EXAVITQu4vr4xnSDxMaL", "Sarah", Some("premade")),
            voice("TX3LPaxmHKxFdv7VOQHJ", "Liam", Some("premade")),
            voice("pNInz6obpgDQGcFmaJgB", "Adam", Some("premade")),
            voice("Xb7hH8MSUJpSbSDYk0k2", "Alice", Some("premade")),
            voice("cgSgspJ2msm6clMCkdW9", "Jessica", Some("premade")),
            voice("cjVigY5qzO86Huf0OWal", "Eric", Some("premade")),
        ],
        LiveVoiceByokProvider::Openai => DEFAULT_REALTIME_VOICES
            .iter()
            .map(|id| {
                let mut chars = id.chars();
                let name = match chars.next() {
                    Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                    None => (*id).to_owned(),
                };
                voice(id, &name, Some("realtime"))
            })
            .collect(),
        LiveVoiceByokProvider::Gemini => vec![
            voice("Kore", "Kore", Some("prebuilt")),
            voice("Zephyr", "Zephyr", Some("prebuilt")),
            voice("Puck", "Puck", Some("prebuilt")),
            voice("Charon", "Charon", Some("prebuilt")),
            voice("Fenrir", "Fenrir", Some("prebuilt")),
            voice("Aoede", "Aoede", Some("prebuilt")),
            voice("Leda", "Leda", Some("prebuilt")),
            voice("Orus", "Orus", Some("prebuilt")),
        ],
        LiveVoiceByokProvider::Xai => vec![
            voice("eve", "Eve", Some("realtime")),
            voice("ara", "Ara", Some("realtime")),
            voice("rex", "Rex", Some("realtime")),
            voice("sal", "Sal", Some("realtime")),
            voice("leo", "Leo", Some("realtime")),
        ],
    }
}

fn voice(id: &str, name: &str, category: Option<&str>) -> LiveVoiceVoiceOption {
    LiveVoiceVoiceOption {
        id: id.to_owned(),
        name: name.to_owned(),
        category: category.map(str::to_owned),
    }
}

fn open_vault(data_dir: &Path) -> Result<ManagedSecretsVault, LiveVoiceError> {
    ManagedSecretsVault::open(data_dir.join("secrets"), system_clock()).map_err(|_| {
        LiveVoiceError::Unavailable("Could not open host encrypted secrets vault.".into())
    })
}

/// Resolves an explicit BYOK API key from `ManagedSecretsVault` first, then host env fallback.
pub fn resolve_byok_api_key(
    data_dir: &Path,
    provider: LiveVoiceByokProvider,
) -> Result<ValidatedByokApiKey, AuthGuardError> {
    let (secret_name, _) = secret_spec(provider);
    if let Ok(vault) = ManagedSecretsVault::open(data_dir.join("secrets"), system_clock())
        && let Ok(Some(plaintext)) = vault.read_secret_value_by_name(secret_name)
    {
        return validate_byok_api_key(provider, plaintext.as_str().trim());
    }
    resolve_byok_api_key_from_env(provider)
}

/// Checks masked key presence and readiness without ever returning plaintext.
pub fn provider_status(
    data_dir: &Path,
    provider: LiveVoiceByokProvider,
) -> LiveVoiceProviderStatus {
    let (secret_name, _) = secret_spec(provider);
    let has_stored_key = ManagedSecretsVault::open(data_dir.join("secrets"), system_clock())
        .ok()
        .and_then(|v| v.has_secret_by_name(secret_name).ok())
        .unwrap_or(false);

    let (key_source, resolved) = if has_stored_key {
        (
            LiveVoiceKeySource::Vault,
            resolve_byok_api_key(data_dir, provider),
        )
    } else {
        match resolve_byok_api_key_from_env(provider) {
            Ok(key) => (LiveVoiceKeySource::Env, Ok(key)),
            Err(err) => (LiveVoiceKeySource::None, Err(err)),
        }
    };

    let (ready, reason) = match resolved {
        Ok(_) => (true, None),
        Err(AuthGuardError::Missing) => (
            false,
            Some(format!(
                "Add a {} API key in Settings -> Voice -> Live Voice (stored in host vault) or set {secret_name}.",
                provider_label(provider)
            )),
        ),
        Err(err) => (false, Some(err.to_string())),
    };

    LiveVoiceProviderStatus {
        provider,
        label: provider_label(provider).to_owned(),
        has_stored_key,
        key_source,
        ready,
        supports_realtime: matches!(
            provider,
            LiveVoiceByokProvider::Openai
                | LiveVoiceByokProvider::Gemini
                | LiveVoiceByokProvider::Xai
        ),
        supports_stt: true,
        supports_tts: true,
        default_voice: default_voice(provider).to_owned(),
        voices: curated_voices(provider),
        reason,
    }
}

/// Validates and stores/rotates a provider API key strictly inside `ManagedSecretsVault`.
pub fn set_byok_api_key(
    data_dir: &Path,
    provider: LiveVoiceByokProvider,
    raw_api_key: &str,
) -> Result<(), LiveVoiceError> {
    let trimmed = raw_api_key.trim();
    let validated = validate_byok_api_key(provider, trimmed).map_err(|err| match err {
        AuthGuardError::ConsumerOAuthForbidden(label) => LiveVoiceError::AuthForbidden(format!(
            "Consumer OAuth tokens and session credentials cannot be used ({label})."
        )),
        other => LiveVoiceError::InvalidRequest(other.to_string()),
    })?;
    let (secret_name, domain) = secret_spec(provider);
    let vault = open_vault(data_dir)?;
    let entries = vault.list().map_err(|_| {
        LiveVoiceError::Unavailable("Could not list host encrypted secrets vault.".into())
    })?;
    let value = SecretPlaintext::new(validated.expose().to_owned());
    if let Some(existing) = entries
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(secret_name))
    {
        vault.rotate(&existing.id, value).map_err(|_| {
            LiveVoiceError::Unavailable("Could not update API key in host secrets vault.".into())
        })?;
    } else {
        vault
            .create(CreateManagedSecretInput {
                name: secret_name.to_owned(),
                scope: SecretScope::Global,
                domain: Some(domain.to_owned()),
                description: Some(format!("{} Live Voice API key", provider_label(provider))),
                value,
            })
            .map_err(|_| {
                LiveVoiceError::Unavailable("Could not save API key in host secrets vault.".into())
            })?;
    }
    Ok(())
}

/// Revokes a provider API key from `ManagedSecretsVault` (idempotent when absent).
pub fn delete_byok_api_key(
    data_dir: &Path,
    provider: LiveVoiceByokProvider,
) -> Result<(), LiveVoiceError> {
    let (secret_name, _) = secret_spec(provider);
    let vault = open_vault(data_dir)?;
    let entries = vault.list().map_err(|_| {
        LiveVoiceError::Unavailable("Could not list host encrypted secrets vault.".into())
    })?;
    if let Some(existing) = entries
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(secret_name))
    {
        vault.revoke(&existing.id).map_err(|_| {
            LiveVoiceError::Unavailable("Could not remove API key from host secrets vault.".into())
        })?;
    }
    Ok(())
}

pub fn build_config_snapshot(
    data_dir: &Path,
    settings: &LiveVoiceSettings,
) -> LiveVoiceByokConfigSnapshot {
    LiveVoiceByokConfigSnapshot {
        consumer_oauth_proxying_allowed: CONSUMER_OAUTH_PROXYING_ALLOWED,
        providers: ALL_BYOK_PROVIDERS
            .iter()
            .map(|&provider| provider_status(data_dir, provider))
            .collect(),
        settings: settings.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_round_trip_stores_in_vault_only_and_never_leaks_plaintext() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let eleven_key = "sk_1234567890abcdef1234567890abcdef";
        set_byok_api_key(tmp.path(), LiveVoiceByokProvider::Elevenlabs, eleven_key)
            .expect("store elevenlabs key");

        let status = provider_status(tmp.path(), LiveVoiceByokProvider::Elevenlabs);
        assert!(status.has_stored_key);
        assert_eq!(status.key_source, LiveVoiceKeySource::Vault);
        assert!(status.ready);

        // Snapshot JSON must never contain the raw API key.
        let snapshot = build_config_snapshot(tmp.path(), &LiveVoiceSettings::default());
        let json = serde_json::to_string(&snapshot).expect("serialize snapshot");
        assert!(!json.contains(eleven_key));
        assert!(!json.contains("sk_1234567890"));

        // Metadata index must never contain plaintext.
        let meta = std::fs::read_to_string(tmp.path().join("secrets/managed-secrets.json"))
            .expect("read metadata");
        assert!(!meta.contains(eleven_key));

        // Resolve returns validated key.
        let resolved = resolve_byok_api_key(tmp.path(), LiveVoiceByokProvider::Elevenlabs)
            .expect("resolve from vault");
        assert_eq!(resolved.expose(), eleven_key);

        // Rotate overwrites cleanly.
        let rotated = "sk_abcdefabcdefabcdefabcdef12345678";
        set_byok_api_key(tmp.path(), LiveVoiceByokProvider::Elevenlabs, rotated)
            .expect("rotate key");
        let resolved2 = resolve_byok_api_key(tmp.path(), LiveVoiceByokProvider::Elevenlabs)
            .expect("resolve rotated");
        assert_eq!(resolved2.expose(), rotated);

        // Delete removes cleanly and is idempotent.
        delete_byok_api_key(tmp.path(), LiveVoiceByokProvider::Elevenlabs).expect("delete key");
        delete_byok_api_key(tmp.path(), LiveVoiceByokProvider::Elevenlabs)
            .expect("idempotent delete");
        let after = provider_status(tmp.path(), LiveVoiceByokProvider::Elevenlabs);
        assert!(!after.has_stored_key);
    }

    #[test]
    fn rejects_oauth_token_before_touching_vault() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let err = set_byok_api_key(
            tmp.path(),
            LiveVoiceByokProvider::Openai,
            "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signature1234567890",
        )
        .expect_err("must reject JWT");
        assert!(matches!(err, LiveVoiceError::AuthForbidden(_)));
        assert!(!tmp.path().join("secrets/managed-secrets.json").exists());
    }
}
