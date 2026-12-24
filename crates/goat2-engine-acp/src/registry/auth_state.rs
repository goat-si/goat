//! v1 `packages/provider-acp-registry/src/server/authenticationState.ts` (goat-si/goat 916b5ccc1b2):
//! a registry agent's probe session cannot prove sign-in (its auth stays `unknown`), so a sign-in
//! GOAT ran is remembered per instance, bound to what the account depends on (the agent settings,
//! the instance environment and the host environment). A changed binding reads as not signed in
//! and is saved so; an `unauthenticated` probe or a sign-out clears it. The file
//! (`<cacheDir>/acp-auth-<sha256(instanceId)>.json`, v1's name) holds only a digest and a flag.
//!
//! The host environment is hashed as agents receive it: without GOAT's own identity (an agent
//! never gets it, and the desktop app gives the host a new `GOAT2_HOST_TOKEN` on every launch) and
//! without an AppImage mount's runtime variables (v1 hashes `mergeProviderInstanceEnvironment`'s
//! output, which `stripAppImageRuntimeEnv` scrubbed, provider-core instanceEnvironment.ts:13).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::settings::RegistrySettings;
use crate::probe::support::is_host_identity;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    binding: String,
    authenticated: bool,
}

/// One instance's sign-in confirmation (v1 `makeAcpRegistryAuthenticationState`).
#[derive(Debug)]
pub struct ConfirmedSignIn {
    path: PathBuf,
    saved: Mutex<Option<Saved>>,
}

/// v1 `hash` (authenticationState.ts:18-25): SHA-256 of the JSON value, hex.
fn hash(value: &serde_json::Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

/// v1 `APPIMAGE_RUNTIME_ENV_KEYS` (shared appImageRuntimeEnv.ts:1).
const APPIMAGE_RUNTIME_KEYS: [&str; 4] = ["APPIMAGE", "APPDIR", "ARGV0", "OWD"];

/// v1 `stripAppImageRuntimeEnv` (shared appImageRuntimeEnv.ts:15-41): an AppImage mount's
/// variables, and path entries under its mount, are left out.
fn strip_appimage_runtime(env: &mut BTreeMap<String, String>) {
    if !env.contains_key("APPIMAGE") && !env.contains_key("APPDIR") {
        return;
    }
    let app_dir = env
        .get("APPDIR")
        .map(|d| d.trim_end_matches('/').to_owned());
    for key in APPIMAGE_RUNTIME_KEYS {
        env.remove(key);
    }
    let Some(app_dir) = app_dir.filter(|d| !d.is_empty()) else {
        return;
    };
    let under = |segment: &str| {
        segment == app_dir
            || segment
                .strip_prefix(app_dir.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    };
    for (key, separators) in [
        ("PATH", &[':'][..]),
        ("LD_LIBRARY_PATH", &[':', ';'][..]),
        ("XDG_DATA_DIRS", &[':'][..]),
        ("GSETTINGS_SCHEMA_DIR", &[':'][..]),
    ] {
        let Some(value) = env.get(key) else { continue };
        let segments: Vec<&str> = value.split(separators).collect();
        let kept: Vec<&str> = segments.iter().copied().filter(|s| !under(s)).collect();
        if kept.len() == segments.len() {
            continue;
        }
        if kept.is_empty() {
            env.remove(key);
        } else {
            // v1: a lone empty entry (the current directory) stays ":", since "" means none.
            let next = if kept == [""] {
                ":".to_owned()
            } else {
                kept.join(":")
            };
            env.insert(key.to_owned(), next);
        }
    }
}

/// The host environment as the binding sees it: what an agent of the host can receive.
pub fn binding_environment(
    process_environment: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = process_environment
        .iter()
        .filter(|(name, _)| !is_host_identity(name))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    strip_appimage_runtime(&mut env);
    // Folders and variables the host added to itself since the sign-in was confirmed say nothing about it.
    goat2_engine_api::cli_dirs::without_added(&mut env);
    env
}

/// v1 `bindingFor` (authenticationState.ts:41-54). Cosmetic settings and models are left out.
pub fn binding(
    settings: &RegistrySettings,
    instance_environment: &BTreeMap<String, String>,
    process_environment: &BTreeMap<String, String>,
) -> String {
    let local = settings.source == super::settings::Source::Local;
    let mut value = serde_json::json!({
        "agentId": settings.agent_id,
        "commandPath": settings.command_path,
        "distribution": settings.distribution,
        "authMethodId": settings.auth_method_id,
        "environment": instance_environment,
        "processEnvironment": binding_environment(process_environment),
    });
    if local {
        value["source"] = "local".into();
        value["commandArgs"] = serde_json::json!(settings.command_args);
    }
    hash(&value)
}

impl ConfirmedSignIn {
    /// Read the instance's saved confirmation; a missing or unreadable file is none.
    pub fn open(cache_dir: &Path, instance_id: &str) -> Self {
        let name = format!("acp-auth-{}.json", hash(&serde_json::json!(instance_id)));
        let path = cache_dir.join(name);
        let saved = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self {
            path,
            saved: Mutex::new(saved),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Saved>> {
        self.saved.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// v1 `get` (:73-82): signed in only under the same binding; another binding is saved as
    /// not signed in.
    pub fn get(&self, binding: &str) -> bool {
        let mut saved = self.lock();
        if let Some(state) = saved.as_ref().filter(|s| s.binding == binding) {
            return state.authenticated;
        }
        let existed = saved.is_some();
        let next = Saved {
            binding: binding.to_owned(),
            authenticated: false,
        };
        if existed {
            self.persist(&next);
        }
        *saved = Some(next);
        false
    }

    /// v1 `set` (:83-93).
    pub fn set(&self, binding: &str, authenticated: bool) {
        let next = Saved {
            binding: binding.to_owned(),
            authenticated,
        };
        let mut saved = self.lock();
        self.persist(&next);
        *saved = Some(next);
    }

    /// Atomic and private; a failed save only loses the confirmation on the next start (v1
    /// ignores it after a warning; this crate does not log).
    fn persist(&self, state: &Saved) {
        let _ = (|| -> std::io::Result<()> {
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            {
                use std::io::Write;
                let mut file = options.open(&tmp)?;
                file.write_all(serde_json::to_string(state)?.as_bytes())?;
                file.sync_all()?;
            }
            std::fs::rename(&tmp, &self.path)
        })();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_follows_its_binding_across_opens() {
        let dir = tempfile::tempdir().unwrap();
        let settings = RegistrySettings {
            agent_id: "a".into(),
            ..RegistrySettings::default()
        };
        let env = BTreeMap::from([("K".to_owned(), "1".to_owned())]);
        let first = binding(&settings, &env, &BTreeMap::new());
        let state = ConfirmedSignIn::open(dir.path(), "acp-a");
        assert!(!state.get(&first));
        state.set(&first, true);
        assert!(ConfirmedSignIn::open(dir.path(), "acp-a").get(&first));
        let other = binding(&settings, &BTreeMap::new(), &BTreeMap::new());
        assert_ne!(first, other);
        let reopened = ConfirmedSignIn::open(dir.path(), "acp-a");
        assert!(!reopened.get(&other));
        // The changed binding was saved as signed out: the first one does not come back.
        assert!(!ConfirmedSignIn::open(dir.path(), "acp-a").get(&first));
    }

    /// Final review of c36434a8a6, finding 1: the desktop app starts the host with a new
    /// `GOAT2_HOST_TOKEN` each launch; a confirmed sign-in survives it (agents never get it).
    #[test]
    fn a_confirmed_sign_in_survives_a_new_host_token() {
        let dir = tempfile::tempdir().unwrap();
        let settings = RegistrySettings {
            agent_id: "a".into(),
            ..RegistrySettings::default()
        };
        let host = |token: &str| {
            BTreeMap::from([
                ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
                ("GOAT2_HOST_TOKEN".to_owned(), token.to_owned()),
                ("GOAT_AGENT_THREAD".to_owned(), token.to_owned()),
                ("CODEX_THREAD_ID".to_owned(), token.to_owned()),
            ])
        };
        let env = BTreeMap::from([("K".to_owned(), "1".to_owned())]);
        ConfirmedSignIn::open(dir.path(), "acp-a")
            .set(&binding(&settings, &env, &host("first")), true);
        let relaunched = ConfirmedSignIn::open(dir.path(), "acp-a");
        assert!(relaunched.get(&binding(&settings, &env, &host("second"))));
        // What an agent does get still binds the sign-in.
        let mut moved = host("second");
        moved.insert("PATH".into(), "/opt/bin".into());
        assert!(!relaunched.get(&binding(&settings, &env, &moved)));
    }

    /// v1 stripAppImageRuntimeEnv: an AppImage mount (a new path per launch) is not part of the
    /// binding; the rest of PATH is.
    #[test]
    fn appimage_runtime_variables_are_left_out() {
        let env = |mount: &str| {
            BTreeMap::from([
                ("APPIMAGE".to_owned(), "/home/u/GOAT.AppImage".to_owned()),
                ("APPDIR".to_owned(), format!("{mount}/")),
                ("ARGV0".to_owned(), "GOAT".to_owned()),
                ("OWD".to_owned(), mount.to_owned()),
                (
                    "PATH".to_owned(),
                    format!("{mount}/usr/bin:/usr/bin:{mount}"),
                ),
                (
                    "LD_LIBRARY_PATH".to_owned(),
                    format!("{mount}/lib;{mount}/lib64"),
                ),
            ])
        };
        let seen = binding_environment(&env("/tmp/.mount_a1"));
        assert_eq!(seen, binding_environment(&env("/tmp/.mount_b2")));
        assert_eq!(
            seen,
            BTreeMap::from([("PATH".to_owned(), "/usr/bin".to_owned())])
        );
        let plain = BTreeMap::from([("PATH".to_owned(), "/a:/b".to_owned())]);
        assert_eq!(binding_environment(&plain), plain);
    }
}
