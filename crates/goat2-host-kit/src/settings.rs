//! Host settings (lane C step 3h-2, docs/structure/71 I-2): <dataDir>/settings.json as contracts
//! HostSettingsFile version 1, served by subscribe_settings and changed by update_settings.
//!
//! A missing file reads as the defaults. A file without version 1 (a newer version, no version
//! at all, or one that cannot be read) reads as the defaults and is never rewritten: a build
//! must not overwrite settings it cannot fully read (update_settings is then refused). The
//! contract had `version` from its first commit, so no build ever wrote a bare object.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{HostSettings, HostSettingsFile};
use tokio::sync::watch;

const FILE: &str = "settings.json";

pub struct SettingsStore {
    path: PathBuf,
    current: watch::Sender<HostSettings>,
    /// Why the file must not be rewritten (another version, unreadable), if so.
    frozen: Option<String>,
    write: Mutex<()>,
    /// Remote live access, moved before each publish so a reader of new settings never sees an
    /// older fence ([crate::live_access]).
    live_access: crate::live_access::LiveAccessFence,
}

impl SettingsStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let (settings, frozen) = match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (HostSettings::default(), None),
            Err(e) => {
                tracing::warn!(error = %e, "host settings file unreadable; using defaults");
                (
                    unreadable_defaults(),
                    Some("the settings file cannot be read".to_owned()),
                )
            }
            Ok(bytes) => read(&bytes),
        };
        Self {
            path,
            live_access: crate::live_access::LiveAccessFence::new(settings.remote_live_access),
            current: watch::channel(settings).0,
            frozen,
            write: Mutex::new(()),
        }
    }

    pub fn get(&self) -> HostSettings {
        self.current.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<HostSettings> {
        self.current.subscribe()
    }

    /// Whether these settings are the settings file's own. False while the file cannot be read or was written by a
    /// newer GOAT: the defaults then in use list no MCP servers, so nothing may be concluded from what they lack.
    pub fn is_authoritative(&self) -> bool {
        self.frozen.is_none()
    }

    /// This host's remote live access fence (follows [HostSettings::remote_live_access]).
    pub fn live_access(&self) -> crate::live_access::LiveAccessFence {
        self.live_access.clone()
    }

    /// Apply a change: written to disk first (temp file synced, then renamed over the file),
    /// then published. A write that fails before the rename changes nothing; once the rename
    /// has run the new value is the file's, so it is published even if the folder sync after
    /// it fails (logged). A change that changes nothing writes and publishes nothing.
    pub fn update(&self, change: impl FnOnce(&mut HostSettings)) -> Result<HostSettings, String> {
        if let Some(why) = &self.frozen {
            return Err(format!("{why}; settings are not changed"));
        }
        let _guard = self.write.lock().expect("settings write");
        let current = self.get();
        let mut next = current.clone();
        change(&mut next);
        if next == current {
            return Ok(next);
        }
        let file = HostSettingsFile {
            version: goat2_contracts::HOST_SETTINGS_FILE_VERSION,
            settings: next.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        write_synced(&tmp, &bytes).map_err(|e| format!("settings not saved: {e}"))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("settings not saved: {e}"))?;
        // Unix: sync the folder, or a power loss could bring back the old file after an update
        // was answered ok. Windows cannot open a folder this way (and NTFS journals the rename).
        // The rename already replaced the file, so a failure here is logged, not refused.
        #[cfg(unix)]
        if let Some(dir) = self.path.parent()
            && let Err(error) = std::fs::File::open(dir).and_then(|d| d.sync_all())
        {
            tracing::warn!(%error, "host settings saved, but the folder sync failed");
        }
        self.live_access.set(next.remote_live_access);
        self.current.send_replace(next.clone());
        Ok(next)
    }

    /// Persist `imported` into `<dataDir>/settings.json` only if no settings file exists yet,
    /// without ever overwriting an existing file. Returns `Ok(true)` if written and published,
    /// `Ok(false)` if `<dataDir>/settings.json` already existed on disk.
    pub fn import_if_absent(&self, imported: HostSettings) -> Result<bool, String> {
        if let Some(why) = &self.frozen {
            return Err(format!("{why}; settings are not changed"));
        }
        let _guard = self.write.lock().expect("settings write");
        if std::fs::symlink_metadata(&self.path).is_ok() {
            return Ok(false);
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("settings not saved: {e}"))?;
        }
        let file = HostSettingsFile {
            version: goat2_contracts::HOST_SETTINGS_FILE_VERSION,
            settings: imported.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension(format!(
            "json.tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        if let Err(e) = write_synced_new(&tmp, &bytes) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("settings not saved: {e}"));
        }
        // Atomic no-clobber publish via hard_link (supported on Unix and Windows NTFS).
        // If the filesystem cannot publish atomically without replacing (e.g. Unsupported),
        // fail cleanly before creating the destination so we never leave a partial target file.
        match std::fs::hard_link(&tmp, &self.path) {
            Ok(()) => {
                let _ = std::fs::remove_file(&tmp);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = std::fs::remove_file(&tmp);
                return Ok(false);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("settings not saved: {e}"));
            }
        }
        #[cfg(unix)]
        if let Some(dir) = self.path.parent()
            && let Err(error) = std::fs::File::open(dir).and_then(|d| d.sync_all())
        {
            tracing::warn!(%error, "host settings imported, but the folder sync failed");
        }
        self.live_access.set(imported.remote_live_access);
        self.current.send_replace(imported);
        Ok(true)
    }
}

fn read(bytes: &[u8]) -> (HostSettings, Option<String>) {
    if let Ok(file) = serde_json::from_slice::<HostSettingsFile>(bytes) {
        return (file.settings, None);
    }
    // Only a version above 1 is "newer"; anything else that is not a readable version 1 file
    // (no version, a version that is not a number, a bad field) cannot be read.
    let newer = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v.get("version").and_then(serde_json::Value::as_u64))
        .is_some_and(|version| version > u64::from(goat2_contracts::HOST_SETTINGS_FILE_VERSION));
    let why = if newer {
        "the settings file was written by a newer GOAT"
    } else {
        "the settings file cannot be read"
    };
    tracing::warn!("{why}; using the default host settings");
    (unreadable_defaults(), Some(why.to_owned()))
}

/// The defaults used while settings.json cannot be read, closed for the browser (Track 6A-2): the file may hold blocked
/// browser hosts or agent browser access off that this build cannot read, so agents get no browser until it reads.
fn unreadable_defaults() -> HostSettings {
    HostSettings {
        enable_agent_browser_access: false,
        ..HostSettings::default()
    }
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn write_synced_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::GoatBotAlerts;

    #[test]
    fn github_account_choices_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path());
        store
            .update(|s| {
                s.github_account_choices
                    .insert("github.com".into(), "bob".into());
            })
            .unwrap();
        assert_eq!(
            SettingsStore::open(dir.path()).get().github_account_choices["github.com"],
            "bob"
        );
    }

    #[test]
    fn defaults_without_a_file_and_an_update_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path());
        assert_eq!(store.get().goat_bot_alerts, GoatBotAlerts::NeedsYou);
        store
            .update(|s| s.goat_bot_alerts = GoatBotAlerts::Off)
            .unwrap();
        let reopened = SettingsStore::open(dir.path());
        assert_eq!(reopened.get().goat_bot_alerts, GoatBotAlerts::Off);
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(text.contains("\"version\": 1"), "{text}");
    }

    #[test]
    fn a_file_without_version_1_is_never_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        for (body, why) in [
            (
                r#"{"version":2,"settings":{"goatBotAlerts":"off","later":true}}"#,
                "newer GOAT",
            ),
            // A bare object (or a hand edit that lost version) is not taken as settings.
            (
                r#"{"goatBotAlerts":"needs_you_and_results"}"#,
                "cannot be read",
            ),
            (r#"{}"#, "cannot be read"),
            (r#"{"settings":{"goatBotAlerts":"off"}}"#, "cannot be read"),
            (r#"{"version":"1","settings":{}}"#, "cannot be read"),
            (
                r#"{"version":1,"settings":{"goatBotAlerts":5}}"#,
                "cannot be read",
            ),
            ("not json", "cannot be read"),
        ] {
            std::fs::write(dir.path().join(FILE), body).unwrap();
            let store = SettingsStore::open(dir.path());
            assert_eq!(
                store.get().goat_bot_alerts,
                GoatBotAlerts::NeedsYou,
                "{body}"
            );
            let err = store
                .update(|s| s.goat_bot_alerts = GoatBotAlerts::Off)
                .unwrap_err();
            assert!(err.contains(why), "{body}: {err}");
            assert_eq!(
                std::fs::read_to_string(dir.path().join(FILE)).unwrap(),
                body
            );
        }
    }

    #[test]
    fn an_update_that_changes_nothing_writes_and_publishes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path());
        let mut rx = store.watch();
        rx.borrow_and_update();
        store.update(|_| {}).unwrap();
        assert!(!dir.path().join(FILE).exists());
        assert!(!rx.has_changed().unwrap());
        store
            .update(|s| s.goat_bot_alerts = GoatBotAlerts::Off)
            .unwrap();
        assert!(rx.has_changed().unwrap());
    }
}
