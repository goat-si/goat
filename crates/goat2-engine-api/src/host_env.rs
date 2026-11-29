//! An isolated, live view of the environment supplied by the desktop login shell.
//! Patches never modify the process environment. A removed shell name is represented by
//! OverlayEntry::Unset, so child processes must remove it instead of inheriting it.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::sync::RwLock;
use tokio::sync::watch;

// v1 apps/desktop/src/shell/DesktopShellEnvironment.ts:93-124, LOGIN_SHELL_ENV_NAMES.
pub const LOGIN_SHELL_ENV_NAMES: &[&str] = &[
    "PATH",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "DBUS_SESSION_BUS_ADDRESS",
    "DISPLAY",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "SSH_AUTH_SOCK",
    "HOMEBREW_PREFIX",
    "HOMEBREW_CELLAR",
    "HOMEBREW_REPOSITORY",
    "XDG_CONFIG_HOME",
    "XDG_CURRENT_DESKTOP",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_DESKTOP",
    "XDG_SESSION_TYPE",
    "WAYLAND_DISPLAY",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "GOAT_RELEASE_BASE_URL",
    "GOAT_TELEMETRY_ENABLED",
    "T3CODE_TELEMETRY_ENABLED",
    "GOAT_OTEL_SDK_DISABLED",
    "OTEL_SDK_DISABLED",
    "__MISE_DIFF",
    "JAVA_HOME",
    "PNPM_HOME",
];

pub const MAX_VALUE_BYTES: usize = 64 * 1024;
pub const MAX_ENTRIES: usize = LOGIN_SHELL_ENV_NAMES.len();

#[derive(Clone, PartialEq, Eq)]
pub enum OverlayEntry {
    Set(OsString),
    Unset,
}

#[derive(Default)]
struct State {
    entries: BTreeMap<OsString, OverlayEntry>,
    generation: u64,
    path_generation: u64,
}

/// A host-owned environment view. Values are deliberately omitted from Debug output.
///
/// The host creates exactly one and passes the same `Arc<HostEnv>` to every engine factory, so
/// every spawn sees the live login-shell values. `Default` makes an isolated, empty overlay
/// meant for tests; a factory never builds a second live one.
pub struct HostEnv {
    state: RwLock<State>,
    changed: watch::Sender<u64>,
    path_changed: watch::Sender<u64>,
}

impl std::fmt::Debug for HostEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostEnv")
            .field("generation", &self.generation())
            .finish_non_exhaustive()
    }
}

impl Default for HostEnv {
    fn default() -> Self {
        let (changed, _) = watch::channel(0);
        let (path_changed, _) = watch::channel(0);
        Self {
            state: RwLock::new(State::default()),
            changed,
            path_changed,
        }
    }
}

impl HostEnv {
    pub fn var_os(&self, name: impl AsRef<OsStr>) -> Option<OsString> {
        let name = name.as_ref();
        let state = self.state.read().expect("host environment");
        let entry = state
            .entries
            .iter()
            .find(|(key, _)| same_name(key, name))
            .map(|(_, value)| value);
        match entry {
            Some(OverlayEntry::Set(value)) => Some(value.clone()),
            Some(OverlayEntry::Unset) => None,
            None => std::env::var_os(name),
        }
    }

    pub fn vars_os(&self) -> Vec<(OsString, OsString)> {
        let mut vars: BTreeMap<_, _> = std::env::vars_os().collect();
        for (name, value) in self.overlay() {
            vars.retain(|key, _| !same_name(key, &name));
            match value {
                OverlayEntry::Set(value) => {
                    vars.insert(name, value);
                }
                OverlayEntry::Unset => {
                    vars.remove(&name);
                }
            }
        }
        vars.into_iter().collect()
    }

    /// Snapshot for applying to a child: `Set` calls `env`, `Unset` calls `env_remove`.
    pub fn overlay(&self) -> BTreeMap<OsString, OverlayEntry> {
        self.state.read().expect("host environment").entries.clone()
    }

    pub fn generation(&self) -> u64 {
        self.state.read().expect("host environment").generation
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Changes only when the effective PATH changes, including removal of an inherited PATH.
    pub fn subscribe_path(&self) -> watch::Receiver<u64> {
        self.path_changed.subscribe()
    }

    /// Apply a partial patch atomically. Invalid names and oversized values are rejected.
    ///
    /// Names the patch leaves out keep their current entry: a caller that learned a name is no
    /// longer set must send it as `None` (the `/env/shell` route does, for every name the desktop
    /// reports absent). When a patch names the same variable twice, the last one wins.
    pub fn set(
        &self,
        entries: impl IntoIterator<Item = (String, Option<String>)>,
    ) -> Result<bool, &'static str> {
        let entries: Vec<_> = entries.into_iter().collect();
        if entries.len() > MAX_ENTRIES
            || entries.iter().any(|(name, value)| {
                !LOGIN_SHELL_ENV_NAMES.contains(&name.as_str())
                    || value
                        .as_ref()
                        .is_some_and(|v| v.len() > MAX_VALUE_BYTES || v.contains('\0'))
            })
        {
            return Err("invalid shell environment patch");
        }
        let mut state = self.state.write().expect("host environment");
        let effective_path = |state: &State| match state.entries.get(OsStr::new("PATH")) {
            Some(OverlayEntry::Set(value)) => Some(value.clone()),
            Some(OverlayEntry::Unset) => None,
            None => std::env::var_os("PATH"),
        };
        let old_path = effective_path(&state);
        let mut changed = false;
        for (name, value) in entries {
            let entry = value.map_or(OverlayEntry::Unset, |v| OverlayEntry::Set(v.into()));
            let key = OsString::from(name);
            if state.entries.get(&key) != Some(&entry) {
                state.entries.insert(key, entry);
                changed = true;
            }
        }
        if changed {
            state.generation += 1;
            self.changed.send_replace(state.generation);
            if effective_path(&state) != old_path {
                state.path_generation += 1;
                self.path_changed.send_replace(state.path_generation);
            }
        }
        Ok(changed)
    }
}

fn same_name(left: &OsStr, right: &OsStr) -> bool {
    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_handles_apply_set_and_unset() {
        let env = HostEnv::default();
        let other = HostEnv::default();
        let initial = env.generation();
        env.set([(String::from("PATH"), Some(String::from("/overlay-only")))])
            .unwrap();
        assert_eq!(env.var_os("PATH"), Some("/overlay-only".into()));
        assert_eq!(other.var_os("PATH"), std::env::var_os("PATH"));
        assert_eq!(env.generation(), initial + 1);
        env.set([(String::from("PATH"), None)]).unwrap();
        assert_eq!(env.var_os("PATH"), None);
        assert!(!env.vars_os().iter().any(|(name, _)| name == "PATH"));
        assert!(matches!(
            env.overlay().get(std::ffi::OsStr::new("PATH")),
            Some(OverlayEntry::Unset)
        ));
    }

    #[test]
    fn rejects_invalid_patch_atomically() {
        let env = HostEnv::default();
        assert!(
            env.set([
                (String::from("PATH"), Some(String::from("/ok"))),
                (String::from("NOT_ALLOWED"), None)
            ])
            .is_err()
        );
        assert_eq!(env.generation(), 0);
        assert_eq!(env.var_os("PATH"), std::env::var_os("PATH"));
    }

    #[test]
    fn limits_and_sensitive_names_are_rejected_without_notification() {
        let env = HostEnv::default();
        let changes = env.subscribe();
        for name in [
            "GOAT2_HOST_TOKEN",
            "GOAT2_FOO",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
        ] {
            assert!(env.set([(name.to_owned(), Some("secret".into()))]).is_err());
        }
        assert!(
            env.set([("PATH".into(), Some("x".repeat(MAX_VALUE_BYTES + 1)))])
                .is_err()
        );
        assert!(
            env.set((0..=MAX_ENTRIES).map(|_| ("PATH".into(), None)))
                .is_err()
        );
        assert!(!changes.has_changed().unwrap());
        assert_eq!(env.generation(), 0);
    }

    #[test]
    fn path_subscription_tracks_only_effective_path_changes() {
        let env = HostEnv::default();
        let mut path_changes = env.subscribe_path();
        env.set([("LANG".into(), Some("C".into()))]).unwrap();
        assert!(!path_changes.has_changed().unwrap());
        env.set([("PATH".into(), Some("/overlay".into()))]).unwrap();
        assert!(path_changes.has_changed().unwrap());
        path_changes.borrow_and_update();
        env.set([("PATH".into(), Some("/overlay".into()))]).unwrap();
        assert!(!path_changes.has_changed().unwrap());
    }
}
