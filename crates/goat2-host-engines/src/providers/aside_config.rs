//! Read-only, WAL-safe resolution of an Aside provider instance's runtime settings from
//! `<dataDir>/provider-instances.json` and `<dataDir>/provider-secrets.json`.
//!
//! `Debug` strictly redacts `api_token` and `aside_bin` stays non-secret.

use std::fmt;
use std::path::{Path, PathBuf};

use super::{
    is_secret_config_storage_key, saved, secret_config_storage_key, settings, valid_instance_id,
};

/// Errors when resolving an Aside provider instance from disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsideConfigError {
    InvalidInstanceId,
    NotFound,
    WrongDriver,
    Unreadable(&'static str),
}

impl fmt::Display for AsideConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInstanceId => f.write_str("Invalid provider instance ID."),
            Self::NotFound => f.write_str("Aside provider instance was not found."),
            Self::WrongDriver => f.write_str("Provider instance does not use the Aside driver."),
            Self::Unreadable(reason) => f.write_str(reason),
        }
    }
}

/// Resolved settings for one Aside provider instance. Never prints `api_token` in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedAsideInstance {
    pub instance_id: String,
    pub api_url: Option<String>,
    pub aside_account: Option<String>,
    pub aside_profile: Option<String>,
    pub aside_host: Option<String>,
    pub aside_bin: Option<PathBuf>,
    pub aside_home: Option<PathBuf>,
    api_token: Option<String>,
}

impl ResolvedAsideInstance {
    /// Server-side-only Remote Control API token. Never serialize or send to UI clients.
    pub fn api_token(&self) -> Option<&str> {
        self.api_token.as_deref()
    }

    pub fn has_api_token(&self) -> bool {
        self.api_token.is_some()
    }
}

impl fmt::Debug for ResolvedAsideInstance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedAsideInstance")
            .field("instance_id", &self.instance_id)
            .field("api_url", &self.api_url)
            .field("aside_account", &self.aside_account)
            .field("aside_profile", &self.aside_profile)
            .field("aside_host", &self.aside_host)
            .field("aside_bin", &self.aside_bin)
            .field("aside_home", &self.aside_home)
            .field("has_api_token", &self.api_token.is_some())
            .finish()
    }
}

fn non_empty_trimmed(raw: Option<&String>) -> Option<String> {
    raw.map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The ids of the Aside providers in Settings. None when the settings cannot be read.
pub fn aside_instance_ids(data_dir: &Path) -> Option<Vec<String>> {
    let mut disk = saved::read(data_dir).ok()?;
    saved::add_default_slots(&mut disk.instances, ["aside"]);
    let aside = disk.instances.into_iter().filter(|i| i.driver == "aside");
    Some(aside.map(|i| i.instance_id).collect())
}

/// Resolve an Aside provider instance's effective non-secret config and server-side-only token
/// from `data_dir` without modifying any files on disk.
pub fn resolve_aside_instance(
    data_dir: &Path,
    instance_id: &str,
) -> Result<ResolvedAsideInstance, AsideConfigError> {
    if !valid_instance_id(instance_id) {
        return Err(AsideConfigError::InvalidInstanceId);
    }
    let mut disk = saved::read(data_dir).map_err(AsideConfigError::Unreadable)?;
    saved::add_default_slots(&mut disk.instances, ["aside"]);
    let Some(instance) = disk
        .instances
        .into_iter()
        .find(|i| i.instance_id == instance_id)
    else {
        return Err(AsideConfigError::NotFound);
    };
    if instance.driver != "aside" {
        return Err(AsideConfigError::WrongDriver);
    }

    let declares_token = instance
        .secret_config
        .iter()
        .any(|k| k == settings::ASIDE_API_TOKEN);
    let declares_env = !instance.environment.is_empty();

    let secrets_map = match disk.secrets {
        Ok(map) => map.get(&instance.instance_id).cloned(),
        Err(reason) if declares_token || declares_env => {
            return Err(AsideConfigError::Unreadable(reason));
        }
        Err(_) => None,
    };

    let env_val = |name: &str| -> Option<String> {
        if is_secret_config_storage_key(name) || !instance.environment.iter().any(|n| n == name) {
            return None;
        }
        non_empty_trimmed(secrets_map.as_ref().and_then(|m| m.get(name)))
    };

    let api_token = if declares_token {
        let storage_key = secret_config_storage_key(settings::ASIDE_API_TOKEN);
        non_empty_trimmed(secrets_map.as_ref().and_then(|m| m.get(&storage_key)))
    } else {
        env_val("ASIDE_API_TOKEN")
    };

    let api_url = non_empty_trimmed(instance.config.get(settings::ASIDE_API_URL))
        .or_else(|| env_val("ASIDE_API_URL"));
    let aside_account = non_empty_trimmed(instance.config.get(settings::ASIDE_ACCOUNT))
        .or_else(|| env_val("ASIDE_ACCOUNT"));
    let aside_profile = non_empty_trimmed(instance.config.get(settings::ASIDE_PROFILE))
        .or_else(|| env_val("ASIDE_PROFILE"));
    let aside_host = non_empty_trimmed(instance.config.get(settings::ASIDE_HOST))
        .or_else(|| env_val("ASIDE_HOST"));
    let aside_bin = env_val("ASIDE_BIN").map(PathBuf::from);
    let aside_home = env_val("ASIDE_HOME").map(PathBuf::from);

    Ok(ResolvedAsideInstance {
        instance_id: instance.instance_id,
        api_url,
        aside_account,
        aside_profile,
        aside_host,
        aside_bin,
        aside_home,
        api_token,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_default_aside_slot_and_redacts_token_in_debug() {
        let dir = tempfile::tempdir().expect("tempdir");
        let default_res = resolve_aside_instance(dir.path(), "aside").expect("default slot");
        assert_eq!(default_res.instance_id, "aside");
        assert!(!default_res.has_api_token());

        std::fs::write(
            dir.path().join("provider-instances.json"),
            serde_json::to_vec(&json!([{
                "instanceId": "aside",
                "driver": "aside",
                "enabled": true,
                "config": {
                    "apiUrl": "https://api.aside.example",
                    "asideAccount": "u0",
                    "asideProfile": "prof-1",
                    "asideHost": "studio.local"
                },
                "secretConfig": ["apiToken"],
                "environment": ["ASIDE_BIN"]
            }]))
            .expect("json"),
        )
        .expect("write instances");
        std::fs::write(
            dir.path().join("provider-secrets.json"),
            serde_json::to_vec(&json!({
                "aside": {
                    "__config__:apiToken": "secret_aside_token_999",
                    "ASIDE_BIN": "/opt/bin/aside"
                }
            }))
            .expect("json"),
        )
        .expect("write secrets");

        let resolved = resolve_aside_instance(dir.path(), "aside").expect("resolved");
        assert_eq!(
            resolved.api_url.as_deref(),
            Some("https://api.aside.example")
        );
        assert_eq!(resolved.aside_account.as_deref(), Some("u0"));
        assert_eq!(resolved.aside_profile.as_deref(), Some("prof-1"));
        assert_eq!(resolved.aside_host.as_deref(), Some("studio.local"));
        assert_eq!(resolved.aside_bin, Some(PathBuf::from("/opt/bin/aside")));
        assert_eq!(resolved.api_token(), Some("secret_aside_token_999"));
        let dbg = format!("{resolved:?}");
        assert!(!dbg.contains("secret_aside_token_999"));
        assert!(dbg.contains("has_api_token: true"));
    }

    #[test]
    fn rejects_invalid_ids_and_non_aside_instances() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("provider-instances.json"),
            serde_json::to_vec(&json!([{
                "instanceId": "codex",
                "driver": "codex",
                "enabled": true
            }]))
            .expect("json"),
        )
        .expect("write instances");

        assert_eq!(
            resolve_aside_instance(dir.path(), "../bad"),
            Err(AsideConfigError::InvalidInstanceId)
        );
        assert_eq!(
            resolve_aside_instance(dir.path(), "codex"),
            Err(AsideConfigError::WrongDriver)
        );
        assert_eq!(
            resolve_aside_instance(dir.path(), "missing-id"),
            Err(AsideConfigError::NotFound)
        );
    }
}
