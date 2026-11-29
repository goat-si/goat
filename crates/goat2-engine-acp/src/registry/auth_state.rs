//! v1 `packages/provider-acp-registry/src/server/authenticationState.ts` (goat-si/goat 916b5ccc1b2):
//! a registry agent's probe session cannot prove sign-in (its auth stays `unknown`), so a sign-in
//! GOAT ran is remembered per instance, bound to what the account depends on (the agent settings,
//! the instance environment and the host environment). A changed binding reads as not signed in
//! and is saved so; an `unauthenticated` probe or a sign-out clears it. The file
//! (`<cacheDir>/acp-auth-<sha256(instanceId)>.json`, v1's name) holds only a digest and a flag.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::settings::RegistrySettings;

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
        "processEnvironment": process_environment,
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
}
