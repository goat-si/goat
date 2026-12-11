//! GOAT's stored Cursor browser sign-in and which Cursor credential an instance runs with.
//!
//! The engine helper's browser sign-in (`@cursor/sdk` `Cursor.auth.login`) saved a Cursor API key
//! that Cursor minted for GOAT in a private file per instance
//! (apps/engine-helper/src/engines/cursor/credentialStore.ts and the helper supervisor's `credential_path`, both
//! deleted in Node Exit EH-2). The native driver reads that same file, so a person who signed in through the
//! helper stays signed in: a valid key for the instance's backend reaches every `cursor-agent` it
//! starts as `CURSOR_API_KEY`, the variable the Cursor CLI documents for API keys. Nothing here
//! talks to Cursor's private login service.
//!
//! [Scope] follows the helper's order (`index.ts` `resolveCursorKey` and `setupEnvironment`):
//! `CURSOR_API_KEY`, then the stored sign-in, then the CLI's own login (cursor-agent reads it
//! itself). An instance that points `CURSOR_BACKEND_URL` at another backend does not inherit the
//! host's key, and with another backend or `CURSOR_API_ENDPOINT` not the host's `CURSOR_AUTH_TOKEN`
//! either. Cursor's own credential stores (macOS Keychain, `auth.json`) are never read here
//! (docs/design/os-side-effects.md OS-KEYCHAIN).
use std::path::{Path, PathBuf};

use goat2_engine_api::ProviderTarget;
use serde_json::Value;

/// Cursor's production backend, what an unset `CURSOR_BACKEND_URL` means.
pub const PRODUCTION_BACKEND: &str = "https://api2.cursor.sh";
pub const API_KEY_ENV: &str = "CURSOR_API_KEY";
pub const AUTH_TOKEN_ENV: &str = "CURSOR_AUTH_TOKEN";
pub const BACKEND_ENV: &str = "CURSOR_BACKEND_URL";
pub const ENDPOINT_ENV: &str = "CURSOR_API_ENDPOINT";
/// A stored sign-in larger than this is not one GOAT wrote.
const MAX_FILE_BYTES: u64 = 64 * 1024;

/// The helper's directory segment for an instance id (helper/auth.rs `encode_path_segment`).
pub fn encode_path_segment(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    if out.is_empty() {
        "default".to_owned()
    } else {
        out
    }
}

/// Where the helper kept an instance's sign-in: `<home>/cursor-auth.json` for an instance with a
/// private home, else `<data_dir>/provider-auth/<instance>/cursor.json`.
pub fn path(data_dir: Option<&Path>, target: &ProviderTarget) -> Option<PathBuf> {
    if let Some(home) = target.home.as_deref() {
        return Some(home.join("cursor-auth.json"));
    }
    Some(
        data_dir?
            .join("provider-auth")
            .join(encode_path_segment(target.instance_id.as_str()))
            .join("cursor.json"),
    )
}

/// Which backend a URL names, for deciding where a credential may go (backend.ts
/// `cursorBackendIdentity`): unset is production; scheme, host, non-default port and path without a
/// trailing slash, so case and `:443` do not matter.
pub fn backend_identity(value: Option<&str>) -> String {
    let value = value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(PRODUCTION_BACKEND);
    match reqwest::Url::parse(value) {
        Ok(url) => format!(
            "{}://{}{}{}",
            url.scheme(),
            url.host_str().unwrap_or_default(),
            url.port().map(|p| format!(":{p}")).unwrap_or_default(),
            url.path().trim_end_matches('/')
        ),
        Err(_) => value.trim_end_matches('/').to_owned(),
    }
}

/// A stored sign-in that may be used. Debug leaves the key out.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredSignIn {
    pub api_key: String,
    pub email: Option<String>,
}

impl std::fmt::Debug for StoredSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredSignIn")
            .field("email", &self.email)
            .finish_non_exhaustive()
    }
}

fn finite(value: Option<&Value>) -> Option<Option<f64>> {
    match value {
        None => Some(None),
        Some(v) => v.as_f64().filter(|n| n.is_finite()).map(Some),
    }
}

/// The helper's stored credential (credentialStore.ts `parseStoredCursorCredentials` and
/// `readValidStoredCursorCredentials`): version 1, for `backend`, not expired at `now_ms`.
pub fn parse_valid(raw: &Value, backend: Option<&str>, now_ms: i64) -> Option<StoredSignIn> {
    let object = raw.as_object()?;
    if object.get("version") != Some(&Value::from(1)) {
        return None;
    }
    let stored_backend = object.get("backendUrl")?.as_str()?;
    let api_key = object.get("apiKey")?.as_str()?.trim();
    if stored_backend.trim().is_empty() || api_key.is_empty() {
        return None;
    }
    finite(object.get("createdAtMs"))??;
    let expires = finite(object.get("apiKeyExpiresAtMs"))?;
    let email = match object.get("email") {
        None => None,
        Some(Value::String(email)) => Some(email.trim().to_owned()).filter(|e| !e.is_empty()),
        Some(_) => return None,
    };
    if backend_identity(Some(stored_backend)) != backend_identity(backend) {
        return None;
    }
    if expires.is_some_and(|at| at <= now_ms as f64) {
        return None;
    }
    // An email that repeats the key is never shown (index.ts buildProbeAuth).
    let email = email.filter(|e| !e.contains(api_key));
    Some(StoredSignIn {
        api_key: api_key.to_owned(),
        email,
    })
}

/// Read the stored sign-in at `path` for `backend`: None when it is missing, a link, too large,
/// unreadable, foreign-shaped, for another backend or expired.
pub fn read_valid(path: &Path, backend: Option<&str>) -> Option<StoredSignIn> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let raw: Value = serde_json::from_slice(&bytes).ok()?;
    parse_valid(&raw, backend, chrono::Utc::now().timestamp_millis())
}

/// Remove the stored sign-in; a missing file is already signed out.
pub fn clear(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn set(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// The credentials one instance's `cursor-agent` runs with. Debug leaves the key and token out.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Scope {
    /// The instance runs with `CURSOR_API_KEY` (its own, or the host's it may inherit).
    pub api_key: Option<String>,
    /// `CURSOR_AUTH_TOKEN` as the child sees it.
    pub auth_token: Option<String>,
    /// GOAT's stored browser sign-in, used only without an API key.
    pub stored: Option<StoredSignIn>,
    /// The backend the child talks to (`CURSOR_BACKEND_URL`), unset = production.
    pub backend: Option<String>,
    /// The instance keeps the host's backend and endpoint, so the host's logins may serve it.
    pub server_logins: bool,
    /// Inherited variables the child must not see (the host's key or token for another backend).
    pub remove: Vec<&'static str>,
}

impl std::fmt::Debug for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scope")
            .field("api_key", &self.api_key.is_some())
            .field("auth_token", &self.auth_token.is_some())
            .field("stored", &self.stored)
            .field("backend", &self.backend)
            .field("server_logins", &self.server_logins)
            .field("remove", &self.remove)
            .finish()
    }
}

impl Scope {
    /// The scope of `target` with the host's environment from `host`.
    pub fn of(
        target: &ProviderTarget,
        data_dir: Option<&Path>,
        host: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let empty = std::collections::BTreeMap::new();
        let instance = target
            .launch
            .as_ref()
            .map(|launch| &launch.env)
            .unwrap_or(&empty);
        let own = |name: &str| instance.get(name).map(String::as_str);
        let changed = |name: &str| {
            own(name).is_some_and(|value| {
                backend_identity(Some(value)) != backend_identity(host(name).as_deref())
            })
        };
        let backend_changed = changed(BACKEND_ENV);
        let endpoint_changed = changed(ENDPOINT_ENV);
        let mut remove = Vec::new();
        let api_key = match own(API_KEY_ENV) {
            Some(value) => set(Some(value)).map(str::to_owned),
            None if backend_changed => {
                remove.push(API_KEY_ENV);
                None
            }
            None => set(host(API_KEY_ENV).as_deref()).map(str::to_owned),
        };
        let auth_token = match own(AUTH_TOKEN_ENV) {
            Some(value) => set(Some(value)).map(str::to_owned),
            None if backend_changed || endpoint_changed => {
                remove.push(AUTH_TOKEN_ENV);
                None
            }
            None => set(host(AUTH_TOKEN_ENV).as_deref()).map(str::to_owned),
        };
        let backend = match own(BACKEND_ENV) {
            Some(value) => set(Some(value)).map(str::to_owned),
            None => set(host(BACKEND_ENV).as_deref()).map(str::to_owned),
        };
        let stored = if api_key.is_none() {
            path(data_dir, target).and_then(|path| read_valid(&path, backend.as_deref()))
        } else {
            None
        };
        Self {
            api_key,
            auth_token,
            stored,
            backend,
            server_logins: !backend_changed && !endpoint_changed,
            remove,
        }
    }

    /// [Self::of] with the host's own environment.
    pub fn from_env(target: &ProviderTarget, data_dir: Option<&Path>) -> Self {
        Self::of(target, data_dir, |name| std::env::var(name).ok())
    }

    /// Variables to set on top of the instance's own environment: the stored sign-in's key when it
    /// applies.
    pub fn child_env(&self) -> Option<(&'static str, &str)> {
        self.stored
            .as_ref()
            .map(|stored| (API_KEY_ENV, stored.api_key.as_str()))
    }
}

#[cfg(test)]
#[path = "stored_sign_in_tests.rs"]
mod tests;
