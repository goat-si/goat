//! Host settings (lane C step 3h-2, docs/structure/71 I-2): <dataDir>/settings.json as contracts
//! HostSettingsFile version 1, served by subscribe_settings and changed by update_settings.
//!
//! A missing file reads as the defaults. A file without version 1 (a newer version, no version
//! at all, or one that cannot be read) reads as the defaults and is never rewritten: a build
//! must not overwrite settings it cannot fully read (update_settings is then refused). The
//! contract had `version` from its first commit, so no build ever wrote a bare object.
//!
//! #5720: a version 1 file whose only fault is MCP server entries this build cannot read (a field of the wrong type,
//! a transport a newer GOAT added) keeps every other setting and server; the entries it cannot read are named in
//! [SettingsStore::read_issue], and the file is still never rewritten.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use goat2_contracts::{
    HostSettings, HostSettingsFile, HostSettingsReadIssue, HostSettingsReadIssueKind,
    McpServerConfig,
};
use tokio::sync::watch;

mod no_duplicate_keys;

const FILE: &str = "settings.json";

pub struct SettingsStore {
    path: PathBuf,
    current: watch::Sender<HostSettings>,
    /// What of the file was not read (#5720), if anything: the file is then never rewritten.
    read_issue: Option<HostSettingsReadIssue>,
    write: Mutex<()>,
    /// Remote live access, moved before each publish so a reader of new settings never sees an
    /// older fence ([crate::live_access]).
    live_access: crate::live_access::LiveAccessFence,
}

impl SettingsStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let (settings, read_issue) = match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (HostSettings::default(), None),
            Err(e) => {
                tracing::warn!(error = %e, "host settings file unreadable; using defaults");
                (
                    unreadable_defaults(),
                    Some(issue(HostSettingsReadIssueKind::Unreadable, Vec::new())),
                )
            }
            Ok(bytes) => read(&bytes),
        };
        Self {
            path,
            live_access: crate::live_access::LiveAccessFence::new(settings.remote_live_access),
            current: watch::channel(settings).0,
            read_issue,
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
    /// newer GOAT (the defaults then in use list no MCP servers, so nothing may be concluded from what they lack), and
    /// while some MCP server entries cannot be read ([Self::unknown_mcp_servers] then names them).
    pub fn is_authoritative(&self) -> bool {
        self.read_issue.is_none()
    }

    /// What of the settings file was not read (#5720), for the settings feed. None when it read whole (or is missing).
    pub fn read_issue(&self) -> Option<HostSettingsReadIssue> {
        self.read_issue.clone()
    }

    /// The MCP server names these settings cannot speak for: None while the whole file cannot be read (no name is
    /// known, the defaults list none), else the entries this build could not read (empty when the file read whole).
    /// Any other name is known: configured as the settings say, or not configured at all.
    pub fn unknown_mcp_servers(&self) -> Option<&[String]> {
        match &self.read_issue {
            None => Some(&[]),
            Some(issue) if issue.kind == HostSettingsReadIssueKind::McpServers => {
                Some(&issue.mcp_servers)
            }
            Some(_) => None,
        }
    }

    /// Whether these settings speak for the MCP server `name` ([Self::unknown_mcp_servers]).
    pub fn knows_mcp_server(&self, name: &str) -> bool {
        self.unknown_mcp_servers()
            .is_some_and(|unknown| !unknown.iter().any(|n| n == name))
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
        if let Some(why) = self.read_issue.as_ref().map(refusal) {
            return Err(why);
        }
        let _guard = self.write.lock().unwrap_or_else(PoisonError::into_inner);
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
        if let Some(why) = self.read_issue.as_ref().map(refusal) {
            return Err(why);
        }
        let _guard = self.write.lock().unwrap_or_else(PoisonError::into_inner);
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

fn issue(kind: HostSettingsReadIssueKind, mcp_servers: Vec<String>) -> HostSettingsReadIssue {
    HostSettingsReadIssue { kind, mcp_servers }
}

/// Why a change is refused while `issue` stands.
fn refusal(issue: &HostSettingsReadIssue) -> String {
    let why = match issue.kind {
        HostSettingsReadIssueKind::Newer => {
            "the settings file was written by a newer GOAT".to_owned()
        }
        HostSettingsReadIssueKind::McpServers => format!(
            "the settings file has MCP servers that cannot be read ({}); fix or remove them in settings.json, then restart GOAT",
            issue.mcp_servers.join(", ")
        ),
        _ => "the settings file cannot be read".to_owned(),
    };
    format!("{why}; settings are not changed")
}

fn read(bytes: &[u8]) -> (HostSettings, Option<HostSettingsReadIssue>) {
    if let Ok(file) = serde_json::from_slice::<HostSettingsFile>(bytes) {
        return (file.settings, None);
    }
    if let Some(partial) = read_without_unreadable_mcp_servers(bytes) {
        return partial;
    }
    // Only a version above 1 is "newer"; anything else that is not a readable version 1 file
    // (no version, a version that is not a number, a bad field) cannot be read.
    let newer = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v.get("version").and_then(serde_json::Value::as_u64))
        .is_some_and(|version| version > u64::from(goat2_contracts::HOST_SETTINGS_FILE_VERSION));
    let kind = if newer {
        HostSettingsReadIssueKind::Newer
    } else {
        HostSettingsReadIssueKind::Unreadable
    };
    let issue = issue(kind, Vec::new());
    tracing::warn!("{}; using the default host settings", refusal(&issue));
    (unreadable_defaults(), Some(issue))
}

/// #5720: a version 1 file whose only fault is MCP server entries this build cannot read is read without them, so one
/// bad entry does not hide every server and setting. Never for a file with a duplicate key anywhere: the strict reader
/// refuses those, and a JSON value would quietly keep only the last one.
fn read_without_unreadable_mcp_servers(
    bytes: &[u8],
) -> Option<(HostSettings, Option<HostSettingsReadIssue>)> {
    serde_json::from_slice::<no_duplicate_keys::NoDuplicateKeys>(bytes).ok()?;
    let mut file = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    if file.get("version").and_then(serde_json::Value::as_u64)
        != Some(u64::from(goat2_contracts::HOST_SETTINGS_FILE_VERSION))
    {
        return None;
    }
    let servers = file
        .get_mut("settings")?
        .get_mut("mcpServers")?
        .as_object_mut()?;
    let mut unreadable: Vec<String> = servers
        .iter()
        .filter(|(_, entry)| serde_json::from_value::<McpServerConfig>((*entry).clone()).is_err())
        .map(|(name, _)| name.clone())
        .collect();
    if unreadable.is_empty() {
        return None;
    }
    for name in &unreadable {
        servers.remove(name);
    }
    let read = serde_json::from_value::<HostSettingsFile>(file).ok()?;
    unreadable.sort();
    tracing::warn!(
        count = unreadable.len(),
        "MCP server entries in the settings file cannot be read; every other setting is used"
    );
    Some((
        read.settings,
        Some(issue(HostSettingsReadIssueKind::McpServers, unreadable)),
    ))
}

/// The defaults used while settings.json cannot be read, closed for the browser (Track 6A-2): the file may hold blocked
/// browser hosts or agent browser access off that this build cannot read, so agents get no browser until it reads.
fn unreadable_defaults() -> HostSettings {
    HostSettings {
        enable_agent_browser_access: false,
        browser_capture_redaction:
            goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction::All,
        memory_sync_enabled: false,
        // The file may hold a person's "off" that this build cannot read.
        proactive_bot: goat2_contracts::ProactiveBotSettings {
            enabled: false,
            ..Default::default()
        },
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

    const GOOD: &str = r#""good":{"transport":"stdio","enabled":true,"command":"npx","args":["-y","pkg"],"env":{}}"#;
    const BAD: &str = r#""bad":{"transport":"stdio","enabled":true,"command":5}"#;

    /// #5720: one MCP server entry this build cannot read no longer hides every server and setting: the rest of the
    /// file is used, the entry is named, and the file is still never rewritten.
    #[test]
    fn an_unreadable_mcp_server_entry_keeps_every_other_server_and_setting() {
        let dir = tempfile::tempdir().unwrap();
        for bad in [
            BAD.to_owned(),
            // A transport a newer GOAT added.
            r#""bad":{"transport":"websocket","url":"wss://example.test"}"#.to_owned(),
        ] {
            let body = format!(
                r#"{{"version":1,"settings":{{"goatBotAlerts":"off","mcpEagerServers":["bad"],"mcpServers":{{{GOOD},{bad}}}}}}}"#
            );
            std::fs::write(dir.path().join(FILE), &body).unwrap();
            let store = SettingsStore::open(dir.path());
            let settings = store.get();
            assert_eq!(settings.goat_bot_alerts, GoatBotAlerts::Off, "{body}");
            assert_eq!(
                settings.mcp_servers.keys().collect::<Vec<_>>(),
                ["good"],
                "{body}"
            );
            assert_eq!(settings.mcp_eager_servers, ["bad"], "{body}");
            assert_eq!(
                store.read_issue(),
                Some(HostSettingsReadIssue {
                    kind: HostSettingsReadIssueKind::McpServers,
                    mcp_servers: vec!["bad".into()],
                })
            );
            assert!(!store.is_authoritative());
            assert_eq!(store.unknown_mcp_servers(), Some(&["bad".to_owned()][..]));
            assert!(store.knows_mcp_server("good"));
            assert!(store.knows_mcp_server("never-configured"));
            assert!(!store.knows_mcp_server("bad"));
            let err = store
                .update(|s| s.goat_bot_alerts = GoatBotAlerts::NeedsYou)
                .unwrap_err();
            assert!(
                err.contains("MCP servers that cannot be read (bad)"),
                "{err}"
            );
            assert!(store.import_if_absent(HostSettings::default()).is_err());
            assert_eq!(
                std::fs::read_to_string(dir.path().join(FILE)).unwrap(),
                body
            );
        }
    }

    /// A bad MCP entry in a file that has another fault reads as before: the defaults, and no server is known.
    #[test]
    fn an_unreadable_mcp_server_entry_beside_another_fault_still_reads_as_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        for (body, kind) in [
            // A duplicate key anywhere (here inside a server) is refused, never collapsed to the last one.
            (
                format!(
                    r#"{{"version":1,"settings":{{"mcpServers":{{"good":{{"transport":"stdio","command":"a","command":"b"}},{BAD}}}}}}}"#
                ),
                HostSettingsReadIssueKind::Unreadable,
            ),
            (
                format!(
                    r#"{{"version":1,"settings":{{"goatBotAlerts":"off","goatBotAlerts":"off","mcpServers":{{{GOOD},{BAD}}}}}}}"#
                ),
                HostSettingsReadIssueKind::Unreadable,
            ),
            (
                format!(
                    r#"{{"version":1,"settings":{{"goatBotAlerts":5,"mcpServers":{{{GOOD},{BAD}}}}}}}"#
                ),
                HostSettingsReadIssueKind::Unreadable,
            ),
            (
                format!(r#"{{"version":"1","settings":{{"mcpServers":{{{GOOD},{BAD}}}}}}}"#),
                HostSettingsReadIssueKind::Unreadable,
            ),
            (
                format!(r#"{{"version":2,"settings":{{"mcpServers":{{{GOOD},{BAD}}}}}}}"#),
                HostSettingsReadIssueKind::Newer,
            ),
        ] {
            std::fs::write(dir.path().join(FILE), &body).unwrap();
            let store = SettingsStore::open(dir.path());
            assert!(store.get().mcp_servers.is_empty(), "{body}");
            assert!(!store.get().enable_agent_browser_access, "{body}");
            assert!(!store.get().proactive_bot.enabled, "{body}");
            assert_eq!(store.read_issue().map(|i| i.kind), Some(kind), "{body}");
            assert_eq!(store.unknown_mcp_servers(), None, "{body}");
            assert!(!store.knows_mcp_server("good"), "{body}");
        }
    }

    #[test]
    fn a_file_that_reads_whole_has_no_read_issue_and_knows_every_server() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            format!(r#"{{"version":1,"settings":{{"mcpServers":{{{GOOD}}}}}}}"#),
        )
        .unwrap();
        let store = SettingsStore::open(dir.path());
        assert_eq!(store.read_issue(), None);
        assert!(store.is_authoritative());
        assert_eq!(store.unknown_mcp_servers(), Some(&[][..]));
        assert!(store.knows_mcp_server("good") && store.knows_mcp_server("other"));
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

    #[test]
    fn memory_sync_defaults_on_and_preserves_explicit_false() {
        // Missing settings.json -> default ON.
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path());
        assert!(store.get().memory_sync_enabled);

        // Existing settings.json omitting memorySyncEnabled -> default ON.
        std::fs::write(
            dir.path().join(FILE),
            r#"{"version":1,"settings":{"memoryEnabled":true}}"#,
        )
        .unwrap();
        let omitted = SettingsStore::open(dir.path());
        assert!(omitted.get().memory_sync_enabled);

        // Explicit memorySyncEnabled: false -> stays false across reopen.
        std::fs::write(
            dir.path().join(FILE),
            r#"{"version":1,"settings":{"memoryEnabled":true,"memorySyncEnabled":false}}"#,
        )
        .unwrap();
        let explicit_off = SettingsStore::open(dir.path());
        assert!(!explicit_off.get().memory_sync_enabled);

        // Unreadable settings.json -> fail closed (false).
        std::fs::write(dir.path().join(FILE), r#"{"version":999,"settings":{}}"#).unwrap();
        let unreadable = SettingsStore::open(dir.path());
        assert!(!unreadable.get().memory_sync_enabled);
    }
}
