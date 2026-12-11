//! Atomic, fail-closed persistence for `<dataDir>/settings/client.json` and
//! `<dataDir>/keybindings.json` (PRD part6 appearance: the person's keybindings file sits at the top of
//! the data dir, as GOAT 1 kept `keybindings.json` at the top of its state dir, `apps/server/src/config.ts:163`
//! @ 916b5ccc1b2).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{
    APPEARANCE_CLIENT_SETTINGS_VERSION, APPEARANCE_KEYBINDINGS_VERSION, ClientAppearanceSettings,
    ClientAppearanceSettingsFile, EnvironmentThemeRecord, KeybindingEntry, KeybindingsFile,
    MachineColorRecord,
};
use tokio::sync::watch;

const SETTINGS_DIR: &str = "settings";
const CLIENT_FILE: &str = "client.json";
const CLIENT_MARKER: &str = "client.initialized";
const KEYBINDINGS_FILE: &str = "keybindings.json";

#[cfg(test)]
thread_local! {
    /// Test fault: the next client.json write on this thread fails as an I/O error would.
    pub(crate) static FAIL_NEXT_CLIENT_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn write_client_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_NEXT_CLIENT_WRITE.with(|f| f.replace(false)) {
        return Err(std::io::Error::other(
            "injected client settings write failure",
        ));
    }
    atomic_write(path, bytes)
}

/// Why [AppearanceStore::replace_keybindings] wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeybindingsSaveError {
    /// A rule is outside the bounds (count or field length); the message names no value.
    Invalid(String),
    /// The file is frozen (newer schema, unreadable) or the write failed.
    NotSaved(String),
}

struct FileSlot<T> {
    path: PathBuf,
    current: watch::Sender<T>,
    /// Reason the file must not be overwritten (newer schema version or unreadable JSON).
    frozen: Option<String>,
    write_lock: Mutex<()>,
}

/// Host-owned persistence for appearance settings (`<dataDir>/settings/`) and keybindings (`<dataDir>/`).
pub struct AppearanceStore {
    client: FileSlot<ClientAppearanceSettings>,
    keybindings: FileSlot<Vec<KeybindingEntry>>,
    client_exists: std::sync::atomic::AtomicBool,
}

impl AppearanceStore {
    /// Open (or initialize from defaults) `<dataDir>/settings/client.json` and
    /// `<dataDir>/keybindings.json`.
    pub fn open(data_dir: &Path) -> Self {
        let client_path = data_dir.join(SETTINGS_DIR).join(CLIENT_FILE);
        let keybindings_path = data_dir.join(KEYBINDINGS_FILE);

        let client_present = client_path.exists();
        let marker_path = client_path.with_file_name(CLIENT_MARKER);
        // The marker is written only after client.json was saved once, so marker without file means the saved
        // file was deleted; a first write that never completed leaves no marker and stays a fresh install.
        let client_exists = client_present || marker_path.exists();
        let (client_settings, client_frozen) = load_client_file(&client_path);
        if client_present && let Err(error) = ensure_client_marker(&client_path) {
            // The file itself is there and readable: keep serving it and mark it on the next write or start.
            tracing::warn!(%error, "client settings marker unavailable; retried on the next write");
        }
        let (bindings, keybindings_frozen) = load_keybindings_file(&keybindings_path);

        Self {
            client_exists: std::sync::atomic::AtomicBool::new(client_exists),
            client: FileSlot {
                path: client_path,
                current: watch::channel(client_settings).0,
                frozen: client_frozen,
                write_lock: Mutex::new(()),
            },
            keybindings: FileSlot {
                path: keybindings_path,
                current: watch::channel(bindings).0,
                frozen: keybindings_frozen,
                write_lock: Mutex::new(()),
            },
        }
    }

    pub fn read_client(&self) -> ClientAppearanceSettings {
        self.client.current.borrow().clone()
    }

    pub fn read_preferences(&self) -> Result<goat2_contracts::ClientPreferences, String> {
        if let Some(why) = &self.client.frozen {
            return Err(why.clone());
        }
        self.verify_client_disk()?;
        let extra = &self.read_client().extra;
        let mut value = serde_json::Map::new();
        for key in [
            "onboardingStartedAt",
            "onboardingCompletedAt",
            "defaultModelSelection",
        ] {
            if let Some(v) = extra.get(key) {
                value.insert(key.to_owned(), v.clone());
            }
        }
        if let Some(model) = value.get("defaultModelSelection")
            && !goat2_contracts::project_ops::valid_client_model_selection_value(model.clone())
        {
            return Err("invalid client preferences".into());
        }
        let preferences: goat2_contracts::ClientPreferences =
            serde_json::from_value(serde_json::Value::Object(value))
                .map_err(|_| "invalid client preferences".to_owned())?;
        if preferences
            .onboarding_started_at
            .as_deref()
            .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_err())
        {
            return Err("invalid client preferences".into());
        }
        if preferences
            .onboarding_completed_at
            .as_deref()
            .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_err())
        {
            return Err("invalid client preferences".into());
        }
        if preferences
            .default_model_selection
            .as_ref()
            .is_some_and(|v| !goat2_contracts::project_ops::valid_client_model_selection(v))
        {
            return Err("invalid client preferences".into());
        }
        Ok(preferences)
    }

    pub fn update_preferences(
        &self,
        patch: goat2_contracts::ClientPreferencesPatch,
    ) -> Result<goat2_contracts::ClientPreferences, String> {
        self.read_preferences()?;
        if patch
            .onboarding_started_at
            .as_deref()
            .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_err())
        {
            return Err("invalid onboarding timestamp".into());
        }
        if patch
            .onboarding_completed_at
            .as_deref()
            .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_err())
        {
            return Err("invalid onboarding timestamp".into());
        }
        if patch
            .default_model_selection
            .as_ref()
            .and_then(|v| v.as_ref())
            .is_some_and(|v| !goat2_contracts::project_ops::valid_client_model_selection(v))
        {
            return Err("invalid model selection".into());
        }
        let next = self.update_client_when(true, |settings| {
            if let Some(value) = patch.onboarding_started_at {
                settings
                    .extra
                    .insert("onboardingStartedAt".into(), value.into());
            }
            if let Some(value) = patch.onboarding_completed_at {
                settings
                    .extra
                    .insert("onboardingCompletedAt".into(), value.into());
            }
            if let Some(value) = patch.default_model_selection {
                match value {
                    Some(selection) => {
                        settings.extra.insert(
                            "defaultModelSelection".into(),
                            serde_json::to_value(selection).expect("selection serializes"),
                        );
                    }
                    None => {
                        settings.extra.remove("defaultModelSelection");
                    }
                }
            }
        })?;
        let mut value = serde_json::Map::new();
        for key in [
            "onboardingStartedAt",
            "onboardingCompletedAt",
            "defaultModelSelection",
        ] {
            if let Some(v) = next.extra.get(key) {
                value.insert(key.to_owned(), v.clone());
            }
        }
        serde_json::from_value(serde_json::Value::Object(value))
            .map_err(|_| "invalid client preferences".to_owned())
    }

    /// Check the file against the live state before acknowledging a settings update or replay.
    pub fn verify_client_disk(&self) -> Result<(), String> {
        if let Some(why) = &self.client.frozen {
            return Err(why.clone());
        }
        let _guard = self
            .client
            .write_lock
            .lock()
            .expect("client settings write");
        self.checked_client_disk(&self.read_client()).map(|_| ())
    }

    pub fn verify_client_disk_exists(&self) -> Result<(), String> {
        if let Some(why) = &self.client.frozen {
            return Err(why.clone());
        }
        let _guard = self
            .client
            .write_lock
            .lock()
            .expect("client settings write");
        self.checked_client_disk(&self.read_client())?;
        if !self.client.path.is_file() {
            return Err("the appearance settings file is missing".into());
        }
        Ok(())
    }

    fn checked_client_disk(
        &self,
        current: &ClientAppearanceSettings,
    ) -> Result<serde_json::Value, String> {
        match std::fs::read(&self.client.path) {
            Ok(bytes) => {
                let value: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|_| "the appearance settings file cannot be read".to_owned())?;
                let disk: ClientAppearanceSettingsFile = serde_json::from_value(value.clone())
                    .map_err(|_| "the appearance settings file cannot be read".to_owned())?;
                if disk.settings != *current {
                    return Err("the appearance settings file changed on disk".into());
                }
                Ok(value)
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && !self
                        .client_exists
                        .load(std::sync::atomic::Ordering::Relaxed) =>
            {
                Ok(serde_json::json!({}))
            }
            Err(e) => Err(format!("appearance settings file unavailable: {e}")),
        }
    }

    pub fn watch_client(&self) -> watch::Receiver<ClientAppearanceSettings> {
        self.client.current.subscribe()
    }

    pub fn update_client(
        &self,
        change: impl FnOnce(&mut ClientAppearanceSettings),
    ) -> Result<ClientAppearanceSettings, String> {
        self.update_client_when(false, change)
    }

    fn update_client_when(
        &self,
        ensure_file: bool,
        change: impl FnOnce(&mut ClientAppearanceSettings),
    ) -> Result<ClientAppearanceSettings, String> {
        if let Some(why) = &self.client.frozen {
            return Err(format!("{why}; appearance settings are not changed"));
        }
        let _guard = self
            .client
            .write_lock
            .lock()
            .expect("client settings write");
        let current = self.read_client();
        let mut value = self.checked_client_disk(&current)?;
        let mut next = current.clone();
        change(&mut next);
        if next == current && (!ensure_file || self.client.path.is_file()) {
            return Ok(next);
        }
        let envelope = ClientAppearanceSettingsFile {
            version: APPEARANCE_CLIENT_SETTINGS_VERSION,
            settings: next.clone(),
        };
        let object = value
            .as_object_mut()
            .ok_or("invalid client settings envelope")?;
        object.insert("version".into(), serde_json::json!(envelope.version));
        object.insert(
            "settings".into(),
            serde_json::to_value(envelope.settings).map_err(|e| e.to_string())?,
        );
        let bytes = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
        // client.json first, then the marker: an interrupted or failed first write leaves no marker, so it can
        // never be mistaken for a deleted file (that would refuse reads on every later start).
        write_client_file(&self.client.path, &bytes)
            .map_err(|e| format!("appearance settings not saved: {e}"))?;
        self.client_exists
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if let Err(error) = ensure_client_marker(&self.client.path) {
            tracing::warn!(%error, "client settings saved; marker retried on the next write or start");
        }
        self.client.current.send_replace(next.clone());
        Ok(next)
    }

    pub fn read_keybindings(&self) -> Vec<KeybindingEntry> {
        self.keybindings.current.borrow().clone()
    }

    pub fn watch_keybindings(&self) -> watch::Receiver<Vec<KeybindingEntry>> {
        self.keybindings.current.subscribe()
    }

    /// Where the keybindings file lives (`<dataDir>/keybindings.json`), whether or not it exists yet.
    pub fn keybindings_path(&self) -> &Path {
        &self.keybindings.path
    }

    /// Replace the custom keybindings with `rules` (Settings > Shortcuts' `keybindings_save`). Rules
    /// outside GOAT 1's bounds are refused before anything is written.
    pub fn replace_keybindings(
        &self,
        rules: Vec<KeybindingEntry>,
    ) -> Result<Vec<KeybindingEntry>, KeybindingsSaveError> {
        self.save_keybindings(rules, false)
    }

    /// [Self::replace_keybindings]; with `if_absent` it writes only when the file does not exist yet
    /// and otherwise returns the rules already saved (`keybindings_save` `ifAbsent`). A save always
    /// leaves the file in place, even of an empty list, so a later `if_absent` knows the person saved.
    pub fn save_keybindings(
        &self,
        rules: Vec<KeybindingEntry>,
        if_absent: bool,
    ) -> Result<Vec<KeybindingEntry>, KeybindingsSaveError> {
        if let Some(why) = goat2_contracts::keybindings_bounds_error(&rules) {
            return Err(KeybindingsSaveError::Invalid(why));
        }
        self.update_keybindings_when(if_absent, true, |current| *current = rules)
            .map_err(KeybindingsSaveError::NotSaved)
    }

    pub fn update_keybindings(
        &self,
        change: impl FnOnce(&mut Vec<KeybindingEntry>),
    ) -> Result<Vec<KeybindingEntry>, String> {
        self.update_keybindings_when(false, false, change)
    }

    /// [Self::update_keybindings], checked and written under one write lock: with `only_if_absent`
    /// nothing changes when the file already exists (the rules in it are returned); with
    /// `create_file` an unchanged list is still written when the file does not exist yet.
    fn update_keybindings_when(
        &self,
        only_if_absent: bool,
        create_file: bool,
        change: impl FnOnce(&mut Vec<KeybindingEntry>),
    ) -> Result<Vec<KeybindingEntry>, String> {
        if let Some(why) = &self.keybindings.frozen {
            return Err(format!("{why}; keybindings are not changed"));
        }
        let _guard = self
            .keybindings
            .write_lock
            .lock()
            .expect("keybindings write");
        let file_exists = self.keybindings.path.exists();
        if only_if_absent && file_exists {
            return Ok(self.read_keybindings());
        }
        let current = self.read_keybindings();
        let mut next = current.clone();
        change(&mut next);
        if next == current && (file_exists || !create_file) {
            return Ok(next);
        }
        let envelope = KeybindingsFile {
            version: APPEARANCE_KEYBINDINGS_VERSION,
            bindings: next.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&envelope).map_err(|e| e.to_string())?;
        atomic_write(&self.keybindings.path, &bytes)
            .map_err(|e| format!("keybindings not saved: {e}"))?;
        self.keybindings.current.send_replace(next.clone());
        Ok(next)
    }

    pub fn set_environment_theme(
        &self,
        theme: EnvironmentThemeRecord,
    ) -> Result<EnvironmentThemeRecord, String> {
        let saved_theme = theme.clone();
        self.update_client(|client| {
            client.theme_id = Some(theme.id.clone());
            client.environment_theme = Some(theme);
        })?;
        Ok(saved_theme)
    }

    pub fn clear_environment_theme(&self) -> Result<(), String> {
        self.update_client(|client| {
            if let Some(env_theme) = client.environment_theme.take()
                && client.theme_id.as_deref() == Some(env_theme.id.as_str())
            {
                client.theme_id = None;
            }
        })?;
        Ok(())
    }

    /// Applies an agent's `appearance.theme_set` change and opens (or continues) the review
    /// (`goat2_host_kit::appearance_review::apply_agent_write`), in one write. Returns what was saved
    /// and the review. The caller arms [Self::arm_review_timer].
    pub fn apply_agent_write(
        &self,
        write: goat2_host_kit::appearance_review::AgentAppearanceWrite,
    ) -> Result<
        (
            ClientAppearanceSettings,
            goat2_contracts::AppearanceThemeReview,
        ),
        String,
    > {
        let mut review = None;
        let saved = self.update_client(|client| {
            review = Some(goat2_host_kit::appearance_review::apply_agent_write(
                client,
                write,
                chrono::Utc::now(),
                || uuid::Uuid::new_v4().to_string(),
            ));
        })?;
        let review = review.ok_or("appearance review was not opened")?;
        Ok((saved, review))
    }

    /// Reverts a review whose deadline has passed (no-op otherwise). Returns the deadline of the
    /// review still open afterwards, if any.
    pub fn settle_review(&self) -> Result<Option<chrono::DateTime<chrono::Utc>>, String> {
        if self.read_client().theme_review.is_none() {
            return Ok(None);
        }
        let saved = self.update_client(|client| {
            goat2_host_kit::appearance_review::settle_expired(client, chrono::Utc::now());
        })?;
        Ok(goat2_host_kit::appearance_review::review_deadline(&saved))
    }

    /// Makes the host revert an open review at its deadline, whether or not any window is open.
    /// Safe to call many times (settling is idempotent). Outside a Tokio runtime it does nothing;
    /// [Self::settle_review] at open and before every write still covers a missed deadline.
    pub fn arm_review_timer(self: &std::sync::Arc<Self>) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let Some(mut deadline) =
            goat2_host_kit::appearance_review::review_deadline(&self.read_client())
        else {
            return;
        };
        let store = self.clone();
        runtime.spawn(async move {
            let mut failures = 0u32;
            loop {
                let wait = (deadline - chrono::Utc::now()).to_std().unwrap_or_default();
                tokio::time::sleep(wait + std::time::Duration::from_millis(20)).await;
                match store.settle_review() {
                    Ok(Some(next)) if next > chrono::Utc::now() => deadline = next,
                    Ok(Some(_)) => {
                        // Still due (a write raced the deadline): settle again shortly.
                        deadline = chrono::Utc::now() + chrono::Duration::milliseconds(200);
                    }
                    Ok(None) => return,
                    Err(error) => {
                        failures += 1;
                        tracing::warn!(%error, failures, "appearance review could not be reverted yet");
                        if failures >= 12 {
                            return;
                        }
                        deadline = chrono::Utc::now() + chrono::Duration::seconds(5);
                    }
                }
            }
        });
    }

    pub fn set_machine_color(
        &self,
        record: MachineColorRecord,
    ) -> Result<MachineColorRecord, String> {
        let saved = record.clone();
        self.update_client(|client| {
            client.machine_color = Some(record);
        })?;
        Ok(saved)
    }

    pub fn clear_machine_color(&self) -> Result<(), String> {
        self.update_client(|client| {
            client.machine_color = None;
        })?;
        Ok(())
    }
}

fn load_client_file(path: &Path) -> (ClientAppearanceSettings, Option<String>) {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (ClientAppearanceSettings::default(), None)
        }
        Err(e) => {
            tracing::warn!(error = %e, "appearance client.json unreadable; using defaults");
            (
                ClientAppearanceSettings::default(),
                Some("the appearance settings file cannot be read".to_owned()),
            )
        }
        Ok(bytes) => decode_client_file(&bytes),
    }
}

fn decode_client_file(bytes: &[u8]) -> (ClientAppearanceSettings, Option<String>) {
    if let Ok(file) = serde_json::from_slice::<ClientAppearanceSettingsFile>(bytes) {
        return (file.settings, None);
    }
    let newer = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v.get("version").and_then(serde_json::Value::as_u64))
        .is_some_and(|version| version > u64::from(APPEARANCE_CLIENT_SETTINGS_VERSION));
    let why = if newer {
        "the appearance settings file was written by a newer GOAT"
    } else {
        "the appearance settings file cannot be read"
    };
    tracing::warn!("{why}; using default appearance settings");
    (ClientAppearanceSettings::default(), Some(why.to_owned()))
}

fn load_keybindings_file(path: &Path) -> (Vec<KeybindingEntry>, Option<String>) {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), None),
        Err(e) => {
            tracing::warn!(error = %e, "keybindings.json unreadable; using defaults");
            (
                Vec::new(),
                Some("the keybindings file cannot be read".to_owned()),
            )
        }
        Ok(bytes) => decode_keybindings_file(&bytes),
    }
}

fn decode_keybindings_file(bytes: &[u8]) -> (Vec<KeybindingEntry>, Option<String>) {
    if let Ok(file) = serde_json::from_slice::<KeybindingsFile>(bytes) {
        return (file.bindings, None);
    }
    let newer = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v.get("version").and_then(serde_json::Value::as_u64))
        .is_some_and(|version| version > u64::from(APPEARANCE_KEYBINDINGS_VERSION));
    let why = if newer {
        "the keybindings file was written by a newer GOAT"
    } else {
        "the keybindings file cannot be read"
    };
    tracing::warn!("{why}; using default keybindings");
    (Vec::new(), Some(why.to_owned()))
}

// The marker is written and synced before client.json, so a missing established file remains
// distinguishable from a first install even after a crash or restart.
fn ensure_client_marker(client_path: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let dir = client_path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing settings directory"))?;
    std::fs::create_dir_all(dir)?;
    let marker = dir.join(CLIENT_MARKER);
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
    {
        Ok(mut file) => {
            file.write_all(b"1\n")?;
            file.sync_all()?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.json.tmp", crate::util::new_id("ap")));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Err(error) = std::fs::File::open(dir).and_then(|d| d.sync_all())
    {
        tracing::warn!(%error, "appearance file saved, but directory sync failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn client_and_keybindings_round_trip_and_preserve_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = AppearanceStore::open(dir.path());
        assert_eq!(store.read_client().theme_mode, "system");
        assert!(store.read_keybindings().is_empty());

        let theme = EnvironmentThemeRecord {
            id: "studio-dawn".into(),
            label: "Studio Dawn".into(),
            appearance: "light".into(),
            colors: BTreeMap::from([
                ("canvas".into(), "#ffffff".into()),
                ("text".into(), "#111111".into()),
            ]),
            variants: None,
            css: Some(".panel { color: #111111; }".into()),
            updated_at: "2026-12-01T00:00:00Z".into(),
        };
        store.set_environment_theme(theme.clone()).unwrap();
        store
            .set_machine_color(MachineColorRecord {
                color: Some("#0169cc".into()),
                label: Some("Cobalt".into()),
                updated_at: Some("2026-12-01T00:00:00Z".into()),
            })
            .unwrap();
        store
            .update_client(|c| {
                c.extra
                    .insert("futureFlag".into(), serde_json::json!("keep-me"));
            })
            .unwrap();
        store
            .update_keybindings(|k| {
                k.push(KeybindingEntry {
                    command: "palette.open".into(),
                    key: "mod+k".into(),
                    when: None,
                });
            })
            .unwrap();

        let reopened = AppearanceStore::open(dir.path());
        let client = reopened.read_client();
        assert_eq!(client.theme_id.as_deref(), Some("studio-dawn"));
        assert_eq!(client.environment_theme, Some(theme));
        assert_eq!(
            client
                .machine_color
                .as_ref()
                .and_then(|m| m.color.as_deref()),
            Some("#0169cc")
        );
        assert_eq!(
            client.extra.get("futureFlag"),
            Some(&serde_json::json!("keep-me"))
        );
        assert_eq!(reopened.read_keybindings().len(), 1);
        assert_eq!(reopened.read_keybindings()[0].command, "palette.open");

        reopened.clear_environment_theme().unwrap();
        reopened.clear_machine_color().unwrap();
        assert!(reopened.read_client().environment_theme.is_none());
        assert!(reopened.read_client().theme_id.is_none());
        assert!(reopened.read_client().machine_color.is_none());
    }

    #[test]
    fn newer_or_corrupt_files_freeze_writes_and_never_clobber_disk() {
        let dir = tempfile::tempdir().unwrap();
        let settings_dir = dir.path().join(SETTINGS_DIR);
        std::fs::create_dir_all(&settings_dir).unwrap();

        let client_path = settings_dir.join(CLIENT_FILE);
        let keybindings_path = dir.path().join(KEYBINDINGS_FILE);

        for (body, expected_why) in [
            (
                r#"{"version":2,"settings":{"themeMode":"dark"}}"#,
                "newer GOAT",
            ),
            ("not json", "cannot be read"),
            (r#"{"themeMode":"dark"}"#, "cannot be read"),
        ] {
            std::fs::write(&client_path, body).unwrap();
            let store = AppearanceStore::open(dir.path());
            assert_eq!(store.read_client().theme_mode, "system");
            let err = store
                .update_client(|c| c.theme_mode = "dark".into())
                .unwrap_err();
            assert!(err.contains(expected_why), "{body}: {err}");
            assert_eq!(std::fs::read_to_string(&client_path).unwrap(), body);
        }

        for (body, expected_why) in [
            (r#"{"version":9,"bindings":[]}"#, "newer GOAT"),
            ("{broken", "cannot be read"),
        ] {
            std::fs::write(&keybindings_path, body).unwrap();
            let store = AppearanceStore::open(dir.path());
            assert!(store.read_keybindings().is_empty());
            let err = store
                .update_keybindings(|k| {
                    k.push(KeybindingEntry {
                        command: "x".into(),
                        key: "k".into(),
                        when: None,
                    });
                })
                .unwrap_err();
            assert!(err.contains(expected_why), "{body}: {err}");
            assert_eq!(std::fs::read_to_string(&keybindings_path).unwrap(), body);
        }
    }

    #[test]
    fn replace_keybindings_writes_the_top_level_file_and_refuses_out_of_bounds_rules() {
        let dir = tempfile::tempdir().unwrap();
        let store = AppearanceStore::open(dir.path());
        assert_eq!(
            store.keybindings_path(),
            dir.path().join("keybindings.json")
        );
        let mut rx = store.watch_keybindings();
        rx.borrow_and_update();
        let rule = |key: &str, command: &str, when: Option<&str>| KeybindingEntry {
            key: key.into(),
            command: command.into(),
            when: when.map(Into::into),
        };
        let rules = vec![
            rule("mod+shift+l", "sidebar.toggle", None),
            rule("mod+k", "commandPalette.toggle", Some("!terminalFocus")),
        ];
        assert_eq!(store.replace_keybindings(rules.clone()).unwrap(), rules);
        assert!(rx.has_changed().unwrap());
        let on_disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("keybindings.json")).unwrap())
                .unwrap();
        assert_eq!(
            on_disk,
            serde_json::json!({"version": 1, "bindings": [
                {"command": "sidebar.toggle", "key": "mod+shift+l"},
                {"command": "commandPalette.toggle", "key": "mod+k", "when": "!terminalFocus"}
            ]})
        );
        assert!(
            !dir.path()
                .join(SETTINGS_DIR)
                .join(KEYBINDINGS_FILE)
                .exists()
        );
        assert_eq!(AppearanceStore::open(dir.path()).read_keybindings(), rules);

        rx.borrow_and_update();
        for bad in [
            vec![rule("", "sidebar.toggle", None)],
            vec![rule("mod+k", &"x".repeat(65), None)],
            vec![rule("mod+k", "sidebar.toggle", Some(" "))],
            vec![rule("mod+k", "sidebar.toggle", None); 257],
        ] {
            assert!(matches!(
                store.replace_keybindings(bad),
                Err(KeybindingsSaveError::Invalid(_))
            ));
        }
        assert!(!rx.has_changed().unwrap());
        assert_eq!(store.read_keybindings(), rules);

        assert_eq!(store.replace_keybindings(Vec::new()).unwrap(), Vec::new());
        assert_eq!(
            AppearanceStore::open(dir.path()).read_keybindings(),
            Vec::new()
        );
    }

    #[test]
    fn if_absent_writes_only_into_a_missing_file_and_an_empty_save_still_creates_it() {
        let rule = |key: &str| KeybindingEntry {
            key: key.into(),
            command: "sidebar.toggle".into(),
            when: None,
        };
        // A missing file takes the moved rules.
        let dir = tempfile::tempdir().unwrap();
        let store = AppearanceStore::open(dir.path());
        assert_eq!(
            store
                .save_keybindings(vec![rule("mod+shift+l")], true)
                .unwrap(),
            vec![rule("mod+shift+l")]
        );
        // Once the file exists, ifAbsent answers what is saved and writes nothing.
        let before = std::fs::read(store.keybindings_path()).unwrap();
        assert_eq!(
            store
                .save_keybindings(vec![rule("mod+shift+q")], true)
                .unwrap(),
            vec![rule("mod+shift+l")]
        );
        assert_eq!(std::fs::read(store.keybindings_path()).unwrap(), before);

        // A person who cleared every custom shortcut has a file with none: a stale profile's move is refused.
        let dir = tempfile::tempdir().unwrap();
        let store = AppearanceStore::open(dir.path());
        assert_eq!(
            store.save_keybindings(Vec::new(), false).unwrap(),
            Vec::new()
        );
        assert!(store.keybindings_path().exists());
        assert_eq!(
            store
                .save_keybindings(vec![rule("mod+shift+l")], true)
                .unwrap(),
            Vec::new()
        );
        assert_eq!(
            AppearanceStore::open(dir.path()).read_keybindings(),
            Vec::new()
        );
    }

    #[test]
    fn noop_update_writes_nothing_and_does_not_notify_watchers() {
        let dir = tempfile::tempdir().unwrap();
        let store = AppearanceStore::open(dir.path());
        let mut rx = store.watch_client();
        rx.borrow_and_update();
        store.update_client(|_| {}).unwrap();
        assert!(!dir.path().join(SETTINGS_DIR).join(CLIENT_FILE).exists());
        assert!(!rx.has_changed().unwrap());

        store
            .update_client(|c| c.theme_mode = "dark".into())
            .unwrap();
        assert!(rx.has_changed().unwrap());
    }
}

#[cfg(test)]
mod client_preferences_tests {
    use super::*;
    use goat2_contracts::ClientPreferencesPatch;
    use serde_json::json;

    #[test]
    fn fresh_legacy_and_roundtrip_keep_unrelated_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = AppearanceStore::open(dir.path());
        assert_eq!(
            serde_json::to_value(store.read_preferences().unwrap()).unwrap(),
            json!({})
        );
        let path = dir.path().join("settings/client.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"version":1,"futureEnvelope":true,"settings":{"themeMode":"dark","futureSetting":42}}"#).unwrap();
        let store = AppearanceStore::open(dir.path());
        assert_eq!(
            serde_json::to_value(store.read_preferences().unwrap()).unwrap(),
            json!({})
        );
        let patch: ClientPreferencesPatch = serde_json::from_value(json!({"onboardingStartedAt":"2026-12-05T00:00:00Z","onboardingCompletedAt":"2026-12-05T00:00:00Z","defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}})).unwrap();
        let before = std::fs::read(&path).unwrap();
        let invalid = serde_json::from_value(json!({"onboardingStartedAt":"now"})).unwrap();
        assert!(store.update_preferences(invalid).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let saved = store.update_preferences(patch).unwrap();
        assert_eq!(
            saved.onboarding_completed_at.as_deref(),
            Some("2026-12-05T00:00:00Z")
        );
        assert_eq!(
            saved.onboarding_started_at.as_deref(),
            Some("2026-12-05T00:00:00Z")
        );
        let reopened = AppearanceStore::open(dir.path());
        assert_eq!(reopened.read_preferences().unwrap(), saved);
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk["futureEnvelope"], true);
        assert_eq!(disk["settings"]["futureSetting"], 42);
        assert_eq!(disk["settings"]["themeMode"], "dark");
        let patch = serde_json::from_value(json!({"defaultModelSelection":null})).unwrap();
        assert!(
            reopened
                .update_preferences(patch)
                .unwrap()
                .default_model_selection
                .is_none()
        );
        assert!(
            AppearanceStore::open(dir.path())
                .read_preferences()
                .unwrap()
                .default_model_selection
                .is_none()
        );
    }

    #[test]
    fn interrupted_first_write_recovers_after_restart_but_a_deleted_saved_file_stays_refused() {
        let dir = tempfile::tempdir().unwrap();
        let started: ClientPreferencesPatch = serde_json::from_value(
            serde_json::json!({"onboardingStartedAt":"2026-12-05T00:00:00Z"}),
        )
        .unwrap();
        let first = AppearanceStore::open(dir.path());
        FAIL_NEXT_CLIENT_WRITE.with(|f| f.set(true));
        assert!(first.update_preferences(started.clone()).is_err());
        // The same process keeps working after the failed first write.
        assert!(first.read_preferences().is_ok());
        drop(first);
        // Restart: nothing was saved, so this is still a fresh install, not a deleted file.
        let restarted = AppearanceStore::open(dir.path());
        assert_eq!(restarted.read_preferences().unwrap(), Default::default());
        let saved = restarted.update_preferences(started).unwrap();
        assert_eq!(
            saved.onboarding_started_at.as_deref(),
            Some("2026-12-05T00:00:00Z")
        );
        drop(restarted);
        // A file that was saved and then deleted is still refused, before and after a restart.
        std::fs::remove_file(dir.path().join("settings/client.json")).unwrap();
        assert!(
            AppearanceStore::open(dir.path())
                .read_preferences()
                .is_err()
        );
    }

    #[test]
    fn empty_update_creates_file_for_safe_replay() {
        let dir = tempfile::tempdir().unwrap();
        let store = AppearanceStore::open(dir.path());
        assert_eq!(
            store
                .update_preferences(ClientPreferencesPatch::default())
                .unwrap(),
            Default::default()
        );
        let path = dir.path().join("settings/client.json");
        assert!(path.is_file());
        std::fs::remove_file(path).unwrap();
        assert!(
            store
                .update_preferences(ClientPreferencesPatch::default())
                .is_err()
        );
    }

    #[test]
    fn legacy_file_is_marked_and_missing_file_after_restart_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings/client.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"version":1,"settings":{"themeMode":"dark"}}"#).unwrap();
        let legacy = AppearanceStore::open(dir.path());
        assert!(legacy.read_preferences().is_ok());
        assert!(dir.path().join("settings/client.initialized").exists());
        std::fs::remove_file(path).unwrap();
        assert!(legacy.read_preferences().is_err());
        assert!(
            AppearanceStore::open(dir.path())
                .read_preferences()
                .is_err()
        );
        let pristine = tempfile::tempdir().unwrap();
        assert!(
            AppearanceStore::open(pristine.path())
                .read_preferences()
                .is_ok()
        );
    }

    #[test]
    fn corrupt_or_invalid_preferences_refuse_reads_and_writes() {
        for body in [
            "broken",
            r#"{"version":1,"settings":{"onboardingCompletedAt":7}}"#,
            r#"{"version":1,"settings":{"onboardingCompletedAt":"now"}}"#,
            r#"{"version":1,"settings":{"defaultModelSelection":{"instanceId":"codex","model":""}}}"#,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings/client.json");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, body).unwrap();
            let store = AppearanceStore::open(dir.path());
            assert!(store.read_preferences().is_err());
            assert!(
                store
                    .update_preferences(ClientPreferencesPatch::default())
                    .is_err()
            );
            assert_eq!(std::fs::read_to_string(path).unwrap(), body);
        }
    }
}
