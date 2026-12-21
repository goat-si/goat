//! Grok sign-in for a session: the xAI API key, per-instance credential storage, and the ACP
//! auth method.
//!
//! Ported from v1 `packages/provider-grok/src/server/auth.ts:19-240` (`GROK_API_KEY_ENV`,
//! `applyStoredGrokApiKey`: the stored key fills `XAI_API_KEY` only when the launch environment has
//! none, so instance and process variables win; per-instance secret storage and `makeGrokAuth`) and
//! `acpSupport.ts:30-33,164-168` (`resolveGrokAuthMethodId`). The key is never logged.
//!
//! "The launch environment" is the merged one, as in v1 (adapter.ts:400-416 applies the key to
//! the session environment, the instance variables over the process environment): an instance
//! override that sets `XAI_API_KEY` blank masks an inherited key and is itself filled from the
//! stored key, and the sign-in method follows that result (final review 6 finding B2).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::SessionSpec;
use sha2::{Digest, Sha256};

use super::grok_slots::{DualSlotStatus, GrokAuthSlot, GrokSlotStore, SlotAuthStatus};
use crate::flavor::LaunchCommand;

/// v1 `GROK_API_KEY_ENV`.
pub const GROK_API_KEY_ENV: &str = "XAI_API_KEY";
/// v1 `GROK_AUTH_METHOD_API_KEY`.
pub const GROK_AUTH_METHOD_API_KEY: &str = "xai.api_key";
/// v1 `GROK_AUTH_METHOD_CACHED_TOKEN`.
pub const GROK_AUTH_METHOD_CACHED_TOKEN: &str = "cached_token";
/// v1 `driver.ts:195`: endpoint used to verify a submitted xAI API key.
pub const XAI_MODELS_URL: &str = "https://api.x.ai/v1/models";

/// Reads the stored xAI key at each launch, so a key saved after the factory was built reaches
/// the CLI (v1 `readStoredGrokApiKey`; blank values read as none).
pub type StoredApiKey = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Per-instance xAI API key store and sign-in flow controller (v1 `makeGrokAuth`,
/// `packages/provider-grok/src/server/auth.ts:103-240`).
///
/// Keys live in `<credentials_dir>/<sha256(instanceId)>.key` with mode 0600 inside a 0700 folder,
/// written atomically. Values never appear in Debug output, logs, auth state, or errors.
pub struct GrokAuth {
    credentials_dir: PathBuf,
    slots: GrokSlotStore,
    verify_endpoint: String,
    flows: Arc<crate::sign_in::SignInFlows>,
    /// Discovery for the legacy subscription slot's xAI sign-in (None: xAI, or its env override).
    xai_oauth: Option<super::grok_xai_oauth::XaiOAuthEndpoint>,
}

impl std::fmt::Debug for GrokAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrokAuth")
            .field("verify_endpoint", &self.verify_endpoint)
            .finish_non_exhaustive()
    }
}

impl GrokAuth {
    pub fn new(credentials_dir: PathBuf) -> Self {
        let slots = GrokSlotStore::new(credentials_dir.join("auth"));
        Self {
            credentials_dir,
            slots,
            verify_endpoint: XAI_MODELS_URL.to_owned(),
            flows: Arc::default(),
            xai_oauth: None,
        }
    }

    /// Build a [GrokAuth] rooted at GOAT 2's data dir:
    /// - API keys remain under `<data_dir>/providers/grok/<sha256(instance_id)>.key`
    /// - Dual isolated `GROK_HOME` slots live under `<data_dir>/auth/grok-unified/` and
    ///   `<data_dir>/auth/grok-legacy-sub/` with isolated store namespaces
    ///   `goat2.provider.grok.unified.v1` and `goat2.provider.grok.legacy-sub.v1`.
    pub fn with_data_dir(data_dir: &Path) -> Self {
        Self {
            credentials_dir: data_dir.join("providers").join("grok"),
            slots: GrokSlotStore::under_data_dir(data_dir),
            verify_endpoint: XAI_MODELS_URL.to_owned(),
            flows: Arc::default(),
            xai_oauth: None,
        }
    }

    pub fn slots(&self) -> &GrokSlotStore {
        &self.slots
    }

    pub fn slot_home(&self, slot: GrokAuthSlot, instance_id: &str) -> PathBuf {
        self.slots.slot_home(slot, instance_id)
    }

    pub fn slot_auth_path(&self, slot: GrokAuthSlot, instance_id: &str) -> PathBuf {
        self.slots.slot_auth_path(slot, instance_id)
    }

    pub fn slot_status(&self, slot: GrokAuthSlot, instance_id: &str) -> SlotAuthStatus {
        self.slots.slot_status(slot, instance_id)
    }

    pub fn dual_slot_status(&self, instance_id: &str) -> DualSlotStatus {
        self.slots.dual_status(instance_id)
    }

    /// Override the xAI verification endpoint (tests pass a local mock HTTP server).
    pub fn with_verify_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.verify_endpoint = endpoint.into();
        self
    }

    /// Override where the legacy subscription slot's xAI sign-in starts (tests pass a local server).
    pub fn with_xai_oauth_endpoint(
        mut self,
        endpoint: super::grok_xai_oauth::XaiOAuthEndpoint,
    ) -> Self {
        self.xai_oauth = Some(endpoint);
        self
    }

    /// Where the legacy subscription slot's xAI sign-in starts.
    pub fn xai_oauth_endpoint(&self) -> super::grok_xai_oauth::XaiOAuthEndpoint {
        self.xai_oauth
            .clone()
            .unwrap_or_else(super::grok_xai_oauth::XaiOAuthEndpoint::from_env)
    }

    pub fn verify_endpoint(&self) -> &str {
        &self.verify_endpoint
    }

    pub fn flows(&self) -> Arc<crate::sign_in::SignInFlows> {
        Arc::clone(&self.flows)
    }

    /// Key file for `instance_id`: SHA-256 of the id so case-only differences stay apart and no
    /// path segment can escape `credentials_dir`.
    pub fn credential_path(&self, instance_id: &str) -> PathBuf {
        let digest: String = Sha256::digest(instance_id.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.credentials_dir.join(format!("{digest}.key"))
    }

    /// v1 `readStoredGrokApiKey` (`auth.ts:39-55`): returns None when absent, blank, or unreadable.
    /// A stored key is read only once its folder and file are this user's alone (a key saved
    /// before owner-only ACLs on Windows is made so here, R-FP-5); None when that fails.
    pub fn read_key(&self, instance_id: &str) -> Option<String> {
        let path = self.credential_path(instance_id);
        if !path.exists() {
            return None;
        }
        goat2_engine_api::private_fs::secure_existing_tree(&self.credentials_dir).ok()?;
        let raw = std::fs::read_to_string(path).ok()?;
        non_blank(Some(raw))
    }

    pub fn has_key(&self, instance_id: &str) -> bool {
        self.read_key(instance_id).is_some()
    }

    /// Write `key` atomically to `instance_id`'s credential file, owner-only (0600 inside a 0700
    /// directory; the owner-only DACL on Windows, [goat2_engine_api::private_fs]).
    pub fn save_key(&self, instance_id: &str, key: &str) -> std::io::Result<()> {
        use std::io::Write;
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "empty API key",
            ));
        }
        goat2_engine_api::private_fs::create_private_dir_all(&self.credentials_dir)?;
        let path = self.credential_path(instance_id);
        // A temp name of its own per save (overlapping saves never touch each other's), created
        // exclusively and private.
        let tmp = path.with_extension(format!(
            "key.tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let written =
            goat2_engine_api::private_fs::create_private_file(&tmp).and_then(|mut file| {
                file.write_all(trimmed.as_bytes())?;
                file.sync_all()?;
                drop(file);
                std::fs::rename(&tmp, &path)
            });
        if let Err(err) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::File::open(parent).and_then(|dir| dir.sync_all());
        }
        Ok(())
    }

    /// Delete `instance_id`'s stored key; missing files succeed (idempotent sign-out).
    pub fn remove_key(&self, instance_id: &str) -> std::io::Result<()> {
        match std::fs::remove_file(self.credential_path(instance_id)) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    /// Build a [StoredApiKey] closure bound to `instance_id`.
    pub fn stored_key_reader(self: &Arc<Self>, instance_id: &str) -> StoredApiKey {
        let auth = Arc::clone(self);
        let id = instance_id.to_owned();
        Arc::new(move || auth.read_key(&id))
    }
}

fn non_blank(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// v1 `applyStoredGrokApiKey` on a merged environment: `set` is `XAI_API_KEY` as the launch
/// variables set it (None when they leave it alone) and `inherited` the host's. Returns whether
/// the merged environment ends up with a key, and the stored key to set when it has to fill a
/// blank or missing one.
pub fn resolve_key(
    set: Option<&str>,
    inherited: Option<String>,
    stored: Option<&StoredApiKey>,
) -> (bool, Option<String>) {
    let effective = match set {
        Some(value) => Some(value.to_owned()),
        None => inherited,
    };
    if non_blank(effective).is_some() {
        return (true, None);
    }
    let fill = non_blank(stored.and_then(|read| read()));
    (fill.is_some(), fill)
}

fn inherited_key() -> Option<String> {
    std::env::var(GROK_API_KEY_ENV).ok()
}

/// [resolve_key] for a session: the session's launch variables over the host environment.
pub fn resolve_for_spec(
    spec: &SessionSpec,
    stored: Option<&StoredApiKey>,
) -> (bool, Option<String>) {
    let set = spec
        .launch()
        .and_then(|l| l.env.get(GROK_API_KEY_ENV))
        .map(String::as_str);
    resolve_key(set, inherited_key(), stored)
}

/// Whether the session's merged launch environment carries a non-blank `XAI_API_KEY`: the
/// session's launch variable when it sets one (even blank), otherwise the host's.
pub fn launch_environment_has_key(spec: &SessionSpec) -> bool {
    resolve_for_spec(spec, None).0
}

/// v1 `applyStoredGrokApiKey`: the variable to add for this launch, if any.
pub fn stored_key_variable(spec: &SessionSpec, stored: Option<&StoredApiKey>) -> Option<String> {
    resolve_for_spec(spec, stored).1
}

/// v1 `applyStoredGrokApiKey` on the final command, after the session's launch overrides were
/// merged in: a blank or missing `XAI_API_KEY` (the last one the command sets, else the inherited
/// one unless the command removes it) is filled from the stored key.
pub fn apply_to_merged(command: &mut LaunchCommand, stored: Option<&StoredApiKey>) {
    let set = command
        .env
        .iter()
        .rev()
        .find(|(name, _)| name == GROK_API_KEY_ENV)
        .map(|(_, value)| value.as_str());
    let removed = command.env_remove.iter().any(|name| {
        name == GROK_API_KEY_ENV
            || name
                .strip_suffix('*')
                .is_some_and(|prefix| GROK_API_KEY_ENV.starts_with(prefix))
    });
    let inherited = if removed { None } else { inherited_key() };
    if let (_, Some(key)) = resolve_key(set, inherited, stored) {
        command.env.retain(|(name, _)| name != GROK_API_KEY_ENV);
        command.env.push((GROK_API_KEY_ENV.to_owned(), key));
    }
}

/// v1 `resolveGrokAuthMethodId`: the API key method when the launch environment has a key,
/// otherwise Grok's cached sign-in token.
pub fn auth_method_id(has_key: bool) -> &'static str {
    if has_key {
        GROK_AUTH_METHOD_API_KEY
    } else {
        GROK_AUTH_METHOD_CACHED_TOKEN
    }
}

/// True when a `session/prompt` JSON-RPC error indicates Grok authentication or credential
/// failure requiring sign-in / API key configuration.
pub fn is_prompt_auth_error(error: &crate::flavor::PromptError) -> bool {
    if error.code == -32000 || error.code == 401 {
        return true;
    }
    let mut parts = vec![error.message.clone()];
    if let Some(data) = error.data.as_ref() {
        let mut budget = 64usize;
        crate::usage_limit::collect_json_strings(data, 0, &mut budget, &mut parts);
    }
    let lower = parts.join(" ").to_ascii_lowercase();
    const AUTH_MARKERS: &[&str] = &[
        "auth_required",
        "authentication required",
        "authentication failed",
        "authentication error",
        "unauthenticated",
        "unauthorized",
        "invalid api key",
        "invalid_api_key",
        "api key is invalid",
        "api key expired",
        "missing api key",
        "not authenticated",
        "not logged in",
        "not signed in",
        "login required",
        "sign in required",
        "token expired",
        "expired token",
        "invalid token",
        "session expired",
        "http 401",
        "http/1.1 401",
        "http/2 401",
        "status 401",
        "status: 401",
        "status=401",
        "code 401",
        "code: 401",
        "error 401",
        "401 unauthorized",
    ];
    AUTH_MARKERS.iter().any(|marker| lower.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-FP-5: the API key file and its folder are this user's alone on every platform (the DACL
    /// on Windows, where a mode secures nothing), also when a key is saved again.
    #[test]
    fn saved_keys_are_private() {
        use goat2_engine_api::private_fs::is_private;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("grok-keys");
        let auth = GrokAuth::new(dir.clone());
        auth.save_key("inst-1", " xai-key-1 ").unwrap();
        auth.save_key("inst-1", "xai-key-2").unwrap();
        assert_eq!(auth.read_key("inst-1").as_deref(), Some("xai-key-2"));
        assert!(is_private(&dir).unwrap());
        assert!(is_private(&auth.credential_path("inst-1")).unwrap());
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "no temp file left"
        );
    }

    /// R-FP-5 migration: a key saved before owner-only ACLs on Windows (its folder letting
    /// Everyone read) is made this user's alone before it is read.
    #[cfg(windows)]
    #[test]
    fn an_older_readable_key_is_made_private_before_it_is_read() {
        use goat2_engine_api::private_fs::is_private;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("grok-keys");
        std::fs::create_dir(&dir).unwrap();
        let out = std::process::Command::new("icacls")
            .arg(&dir)
            .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let auth = GrokAuth::new(dir.clone());
        let key = auth.credential_path("inst-1");
        std::fs::write(&key, "xai-old").unwrap();
        assert!(!is_private(&key).unwrap());
        assert_eq!(auth.read_key("inst-1").as_deref(), Some("xai-old"));
        assert!(is_private(&dir).unwrap());
        assert!(is_private(&key).unwrap());
    }
}
