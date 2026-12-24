//! What each session last reported about its commands and skills, kept on disk
//! (`<dataDir>/session-catalog-cache.json`) so a chat whose session sleeps through a host restart
//! still lists them.
//!
//! A saved list belongs to one account and one set of instance settings. It stays hidden after a
//! restart until a check reports the same account, then it is shown as the folder's workspace
//! inventory: a session or a workspace check that reports a list of its own replaces it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use goat2_contracts::{
    ProviderProbeResult, ServerProviderAuthStatus, ServerProviderSkill, ServerProviderSlashCommand,
    ServerProviderWorkspaceSnapshot,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ProviderInstance, Providers, State, WorkspaceInventory, catalog_cache, refresh};
use crate::ProvidersHost;

const FILE: &str = "session-catalog-cache.json";
const VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Folders kept per instance, as many as its row shows.
pub(super) const FOLDERS_PER_INSTANCE: usize = 16;

/// One folder's list as a session reported it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedCatalog {
    cwd: String,
    checked_at: String,
    account_digest: String,
    commands: Vec<ServerProviderSlashCommand>,
    skills: Vec<ServerProviderSkill>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedInstance {
    settings_digest: String,
    /// Oldest first.
    catalogs: Vec<SavedCatalog>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedFile {
    version: u32,
    instances: BTreeMap<String, SavedInstance>,
}

/// The account a check found signed in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Account {
    digest: String,
    /// Who it is, when the driver says; the digest also covers how they signed in.
    identity: Option<String>,
}

impl Account {
    fn of(probe: &ProviderProbeResult) -> Option<Self> {
        if probe.auth.status != ServerProviderAuthStatus::Authenticated {
            return None;
        }
        let auth = &probe.auth;
        let identity = [&auth.email, &auth.profile_id, &auth.workspace_id]
            .map(|field| field.as_deref().unwrap_or_default().trim().to_lowercase());
        Some(Self {
            digest: catalog_cache::account_digest(probe)?,
            identity: identity
                .iter()
                .any(|field| !field.is_empty())
                .then(|| identity.join("\0")),
        })
    }

    /// Whether a check that found `next` after `self` proves another account. One that only lost or
    /// gained the identity (a driver that answered in part) proves nothing.
    fn replaced_by(&self, next: &Self) -> bool {
        match (&self.identity, &next.identity) {
            (Some(before), Some(now)) => before != now,
            (None, None) => self.digest != next.digest,
            _ => false,
        }
    }
}

pub(super) struct SessionCatalogs {
    path: PathBuf,
    /// Per instance, oldest first: what the file holds.
    saved: BTreeMap<String, Vec<SavedCatalog>>,
    /// Instances whose saved lists wait for a check to name their account.
    unconfirmed: HashSet<String>,
    accounts: HashMap<String, Account>,
    /// Counts the changes to `saved`; the file is behind while [Disk::revision] is lower.
    revision: u64,
    save_scheduled: AtomicBool,
    disk: Arc<Disk>,
}

#[derive(Default)]
struct Disk {
    /// The newest revision the file holds.
    revision: AtomicU64,
    /// One write at a time.
    writing: Mutex<()>,
}

impl SessionCatalogs {
    /// Reads the saved lists of the instances that still exist with the same settings. A missing,
    /// oversized, damaged or other-version file gives none.
    pub(super) fn open(data_dir: &Path, instances: &[ProviderInstance]) -> Self {
        let path = data_dir.join(FILE);
        let mut file = read(&path).unwrap_or_default();
        let saved: BTreeMap<_, _> = instances
            .iter()
            .filter_map(|instance| {
                let mut saved = file.instances.remove(&instance.instance_id)?;
                if saved.settings_digest != settings_digest(instance) {
                    return None;
                }
                saved.catalogs.retain(|catalog| !catalog.cwd.is_empty());
                keep_newest(&mut saved.catalogs);
                Some((instance.instance_id.clone(), saved.catalogs))
            })
            .collect();
        Self {
            path,
            unconfirmed: saved.keys().cloned().collect(),
            saved,
            accounts: HashMap::new(),
            revision: 0,
            save_scheduled: AtomicBool::new(false),
            disk: Arc::default(),
        }
    }

    /// A session reported its catalog. Not saved while its account is unknown: a list saved
    /// earlier for the folder then stays.
    pub(super) fn record(
        &mut self,
        instance_id: &str,
        cwd: &str,
        checked_at: &str,
        commands: &[ServerProviderSlashCommand],
        skills: &[ServerProviderSkill],
    ) {
        let Some(account) = self.accounts.get(instance_id) else {
            return;
        };
        let catalogs = self.saved.entry(instance_id.to_owned()).or_default();
        catalogs.retain(|catalog| catalog.cwd != cwd);
        catalogs.push(SavedCatalog {
            cwd: cwd.to_owned(),
            checked_at: checked_at.to_owned(),
            account_digest: account.digest.clone(),
            commands: commands.to_vec(),
            skills: skills.to_vec(),
        });
        keep_newest(catalogs);
        self.revision += 1;
    }

    /// The instance's settings or sign-in changed: nothing saved for it holds any more.
    pub(super) fn forget(&mut self, instance_id: &str) {
        self.accounts.remove(instance_id);
        self.unconfirmed.remove(instance_id);
        if self.saved.remove(instance_id).is_some() {
            self.revision += 1;
        }
    }

    /// The lists shown or ready to show for an instance, for its catalog digest.
    pub(super) fn confirmed(&self, instance_id: &str) -> &[SavedCatalog] {
        if self.unconfirmed.contains(instance_id) {
            return &[];
        }
        self.saved.get(instance_id).map_or(&[], Vec::as_slice)
    }

    fn behind(&self) -> bool {
        self.disk.revision.load(Ordering::SeqCst) < self.revision
    }

    /// The current lists as a file, when the one on disk is behind.
    fn pending(&self, instances: &[ProviderInstance]) -> Option<Payload> {
        self.save_scheduled.store(false, Ordering::SeqCst);
        if !self.behind() {
            return None;
        }
        let instances = instances
            .iter()
            .filter_map(|instance| {
                let catalogs = self.saved.get(&instance.instance_id)?.clone();
                let settings_digest = settings_digest(instance);
                Some((
                    instance.instance_id.clone(),
                    SavedInstance {
                        settings_digest,
                        catalogs,
                    },
                ))
            })
            .collect();
        Some(Payload {
            path: self.path.clone(),
            file: SavedFile {
                version: VERSION,
                instances,
            },
            revision: self.revision,
            disk: Arc::clone(&self.disk),
        })
    }
}

impl SavedCatalog {
    pub(super) fn cwd(&self) -> &str {
        &self.cwd
    }
    pub(super) fn lists(&self) -> (&[ServerProviderSlashCommand], &[ServerProviderSkill]) {
        (&self.commands, &self.skills)
    }
}

struct Payload {
    path: PathBuf,
    file: SavedFile,
    revision: u64,
    disk: Arc<Disk>,
}

impl Payload {
    /// Skipped when the file already holds this revision or a newer one.
    fn write(self) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(&self.file).map_err(std::io::Error::other)?;
        let _writing = (self.disk.writing.lock()).unwrap_or_else(PoisonError::into_inner);
        if self.disk.revision.load(Ordering::SeqCst) >= self.revision {
            return Ok(());
        }
        catalog_cache::write_atomic(&self.path, &bytes)?;
        self.disk.revision.store(self.revision, Ordering::SeqCst);
        Ok(())
    }
}

fn read(path: &Path) -> Option<SavedFile> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE_BYTES {
        return None;
    }
    let file: SavedFile = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (file.version == VERSION).then_some(file)
}

fn keep_newest<T>(oldest_first: &mut Vec<T>) {
    let extra = oldest_first.len().saturating_sub(FOLDERS_PER_INSTANCE);
    oldest_first.drain(..extra);
}

/// The settings a session's catalog depends on. Secrets and environment values count by name only.
fn settings_digest(instance: &ProviderInstance) -> String {
    let settings = serde_json::json!([
        instance.driver,
        instance.acp_agent_id,
        instance.config,
        instance.secret_config,
        instance.environment,
        instance.sign_in_environment,
        instance.own_data_home,
    ]);
    format!("{:x}", Sha256::digest(settings.to_string()))
}

/// A check's result is in the instance's row: drops the lists of an account it proves gone, or
/// shows the saved lists of the account it found.
pub(super) fn probe_landed(state: &mut State, instance_id: &str) {
    let Some(probe) = state.probes.get(instance_id) else {
        return;
    };
    if refresh::holds_no_result(probe) {
        return;
    }
    let signed_out = probe.auth.status == ServerProviderAuthStatus::Unauthenticated;
    let account = Account::of(probe);
    let catalogs = &state.session_catalogs;
    let gone = catalogs.accounts.get(instance_id).is_some_and(|before| {
        signed_out || account.as_ref().is_some_and(|now| before.replaced_by(now))
    });
    if gone {
        drop_account(state, instance_id);
    }
    let Some(account) = account else {
        return;
    };
    let digest = account.digest.clone();
    state
        .session_catalogs
        .accounts
        .insert(instance_id.to_owned(), account);
    show_saved(state, instance_id, &digest);
}

/// The account the lists came from is gone: they go, and so does whatever its sessions still
/// report (they started in the epoch that ends here).
fn drop_account(state: &mut State, instance_id: &str) {
    let epoch = state
        .workspace_epochs
        .entry(instance_id.to_owned())
        .or_default();
    let before = *epoch;
    *epoch += 1;
    // This check already speaks for the new account.
    if let Some(probed) = state.probe_catalog_epochs.get_mut(instance_id)
        && *probed == before
    {
        *probed += 1;
    }
    state.live_catalogs.retain(|(id, _), _| id != instance_id);
    state.workspaces.remove(instance_id);
    state
        .workspace_generations
        .retain(|(id, _), _| id != instance_id);
    state.session_catalogs.forget(instance_id);
}

/// Shows what was saved for this account; lists of another one are dropped. A folder that
/// already has a row keeps it: that row is newer.
fn show_saved(state: &mut State, instance_id: &str, account_digest: &str) {
    let catalogs = &mut state.session_catalogs;
    if !catalogs.unconfirmed.remove(instance_id) {
        return;
    }
    let Some(saved) = catalogs.saved.get_mut(instance_id) else {
        return;
    };
    let before = saved.len();
    saved.retain(|catalog| catalog.account_digest == account_digest);
    if saved.len() != before {
        catalogs.revision += 1;
    }
    if saved.is_empty() {
        catalogs.saved.remove(instance_id);
        return;
    }
    let host_skills = state
        .host_skills
        .get(instance_id)
        .cloned()
        .unwrap_or_default();
    let rows = state.workspaces.entry(instance_id.to_owned()).or_default();
    let mut shown: Vec<_> = saved
        .iter()
        .filter(|catalog| !rows.iter().any(|row| row.snapshot.cwd == catalog.cwd))
        .map(|catalog| WorkspaceInventory {
            snapshot: ServerProviderWorkspaceSnapshot {
                cwd: catalog.cwd.clone(),
                checked_at: catalog.checked_at.clone(),
                slash_commands: catalog.commands.clone(),
                slash_commands_pending: None,
                skills: catalog.skills.clone(),
            },
            commands_inherited: false,
            skills_inherited: false,
            host_skills: host_skills.clone(),
        })
        .collect();
    shown.append(rows);
    keep_newest(&mut shown);
    *rows = shown;
}

impl Providers {
    /// Saves changed lists in the background. Several changes share one write.
    pub(super) fn save_session_catalogs_soon(&self, host: &dyn ProvidersHost, state: &State) {
        let catalogs = &state.session_catalogs;
        if !catalogs.behind() {
            return;
        }
        // Without a runtime the lists go out with a later save.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if catalogs.save_scheduled.swap(true, Ordering::SeqCst) {
            return;
        }
        let saver = host.clone_host();
        let task = runtime.spawn(async move { saver.providers().save_session_catalogs().await });
        host.track(&task);
    }

    /// Writes changed lists now; the host calls it last at shutdown.
    pub async fn save_session_catalogs(&self) {
        let payload = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.session_catalogs.pending(&state.instances)
        };
        let Some(payload) = payload else {
            return;
        };
        let failed = match tokio::task::spawn_blocking(move || payload.write()).await {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error.to_string(),
            Err(error) => error.to_string(),
        };
        tracing::warn!(error = %failed, "session catalogs not saved; the next list update tries again");
    }
}

#[cfg(test)]
#[path = "session_catalogs_tests.rs"]
mod tests;
