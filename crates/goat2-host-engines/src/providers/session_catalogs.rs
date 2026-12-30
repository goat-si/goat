//! What each session last reported about its commands and skills, kept on disk
//! (`<dataDir>/session-catalog-cache.json`) so a chat whose session sleeps through a host restart
//! still lists them.
//!
//! The saved lists of an instance belong to one account and one set of settings. After a restart
//! they stay hidden until a check reports that account, then each is shown as its folder's
//! workspace inventory: a session or a workspace check that reports a list of its own replaces it.
//! A check that answers too little to tell the account hides them and stops saving, without
//! forgetting whose they are.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use goat2_contracts::{
    ProviderProbeResult, ServerProviderAuthStatus, ServerProviderSkill, ServerProviderSlashCommand,
    ServerProviderWorkspaceSnapshot,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    ProviderInstance, Providers, State, WorkspaceInventory, account_select, catalog_cache,
    live_skills, refresh, registry_agents, settings,
};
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
    commands: Vec<ServerProviderSlashCommand>,
    skills: Vec<ServerProviderSkill>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedInstance {
    settings_digest: String,
    account: Account,
    /// Oldest first.
    catalogs: Vec<SavedCatalog>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedFile {
    version: u32,
    instances: BTreeMap<String, SavedInstance>,
}

/// Who a check found signed in, as digests: the file names no account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    /// How they signed in, and to which endpoint.
    sign_in: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace: Option<String>,
}

/// What a check says about the account known before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Finding {
    Same,
    /// The known account has an email and the check gives none.
    Unclear,
    Other,
}

impl Account {
    /// None when the check says nothing that tells one account from another.
    fn of(probe: &ProviderProbeResult) -> Option<Self> {
        catalog_cache::account_digest(probe)?;
        let auth = &probe.auth;
        let digest = |field: &Option<String>| {
            let value = field.as_deref()?.trim().to_lowercase();
            (!value.is_empty()).then(|| format!("{:x}", Sha256::digest(value)))
        };
        let sign_in = [&auth.auth_type, &auth.endpoint]
            .map(|field| field.as_deref().unwrap_or_default().trim())
            .join("\0");
        Some(Self {
            sign_in: format!("{:x}", Sha256::digest(sign_in)),
            email: digest(&auth.email),
            profile: digest(&auth.profile_id),
            workspace: digest(&auth.workspace_id),
        })
    }

    /// Only an equal email proves the same person: a profile can be the name of a sign-in slot. Fields
    /// are compared one by one, as a driver may leave one out.
    fn compare(&self, next: &Self) -> Finding {
        let differ = |a: &Option<String>, b: &Option<String>| a.is_some() && b.is_some() && a != b;
        if differ(&self.email, &next.email)
            || differ(&self.profile, &next.profile)
            || differ(&self.workspace, &next.workspace)
        {
            return Finding::Other;
        }
        match (&self.email, &next.email) {
            (Some(_), Some(_)) => Finding::Same,
            (Some(_), None) => Finding::Unclear,
            (None, None) if self.sign_in == next.sign_in => Finding::Same,
            (None, _) => Finding::Other,
        }
    }

    /// The same account with what a newer check adds to it.
    fn updated(&self, next: &Self) -> Self {
        let newer =
            |now: &Option<String>, before: &Option<String>| now.clone().or_else(|| before.clone());
        Self {
            sign_in: next.sign_in.clone(),
            email: newer(&next.email, &self.email),
            profile: newer(&next.profile, &self.profile),
            workspace: newer(&next.workspace, &self.workspace),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// No check has said anything about the account since the lists were read.
    Waiting,
    /// The last check found this account: its lists show and reports are saved.
    Confirmed,
    /// The last check could not tell, or found nobody signed in: hidden, and nothing is saved.
    Unclear,
}

/// The lists of one instance and whose they are.
struct Kept {
    /// None until a check names one.
    account: Option<Account>,
    standing: Standing,
    /// Oldest first: what the file holds.
    catalogs: Vec<SavedCatalog>,
}

pub(super) struct SessionCatalogs {
    path: PathBuf,
    kept: BTreeMap<String, Kept>,
    /// Counts the changes to what the file holds, which is behind while [Disk::revision] is lower.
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
        let kept = instances
            .iter()
            .filter_map(|instance| {
                let mut saved = file.instances.remove(&instance.instance_id)?;
                if saved.settings_digest != settings_digest(instance) {
                    return None;
                }
                saved.catalogs.retain(|catalog| !catalog.cwd.is_empty());
                keep_newest(&mut saved.catalogs);
                let kept = Kept {
                    account: Some(saved.account),
                    standing: Standing::Waiting,
                    catalogs: saved.catalogs,
                };
                Some((instance.instance_id.clone(), kept))
            })
            .collect();
        Self {
            path,
            kept,
            revision: 0,
            save_scheduled: AtomicBool::new(false),
            disk: Arc::default(),
        }
    }

    /// A session reported its catalog. Not saved while its account is not confirmed: a list saved
    /// earlier for the folder then stays.
    pub(super) fn record(
        &mut self,
        instance_id: &str,
        cwd: &str,
        checked_at: &str,
        commands: &[ServerProviderSlashCommand],
        skills: &[ServerProviderSkill],
    ) {
        let Some(kept) =
            (self.kept.get_mut(instance_id)).filter(|kept| kept.standing == Standing::Confirmed)
        else {
            return;
        };
        let catalogs = &mut kept.catalogs;
        catalogs.retain(|catalog| catalog.cwd != cwd);
        catalogs.push(SavedCatalog {
            cwd: cwd.to_owned(),
            checked_at: checked_at.to_owned(),
            commands: commands.to_vec(),
            skills: skills.to_vec(),
        });
        keep_newest(catalogs);
        self.revision += 1;
    }

    /// The instance's settings or sign-in changed: nothing saved for it holds any more.
    pub(super) fn forget(&mut self, instance_id: &str) {
        if (self.kept.remove(instance_id)).is_some_and(|kept| !kept.catalogs.is_empty()) {
            self.revision += 1;
        }
    }

    /// The lists shown or ready to show for an instance, for its catalog digest.
    pub(super) fn confirmed(&self, instance_id: &str) -> &[SavedCatalog] {
        self.kept
            .get(instance_id)
            .filter(|kept| kept.standing == Standing::Confirmed)
            .map_or(&[], |kept| kept.catalogs.as_slice())
    }

    /// Takes the account a check found; from here on reports are saved for it.
    fn confirm(&mut self, instance_id: &str, account: Account) {
        let kept = self.kept.entry(instance_id.to_owned()).or_insert(Kept {
            account: None,
            standing: Standing::Confirmed,
            catalogs: Vec::new(),
        });
        kept.standing = Standing::Confirmed;
        if kept.account.as_ref() != Some(&account) {
            kept.account = Some(account);
            self.revision += 1;
        }
    }

    /// The last check could not tell the account: hidden and unsaved until one can.
    fn doubt(&mut self, instance_id: &str) {
        let kept = self.kept.entry(instance_id.to_owned()).or_insert(Kept {
            account: None,
            standing: Standing::Unclear,
            catalogs: Vec::new(),
        });
        kept.standing = Standing::Unclear;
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
                let kept = self.kept.get(&instance.instance_id)?;
                if kept.catalogs.is_empty() {
                    return None;
                }
                Some((
                    instance.instance_id.clone(),
                    SavedInstance {
                        settings_digest: settings_digest(instance),
                        account: kept.account.clone()?,
                        catalogs: kept.catalogs.clone(),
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
    fn write(mut self) -> std::io::Result<()> {
        let bytes = self.file.bytes_within(MAX_FILE_BYTES as usize)?;
        let _writing = (self.disk.writing.lock()).unwrap_or_else(PoisonError::into_inner);
        if self.disk.revision.load(Ordering::SeqCst) >= self.revision {
            return Ok(());
        }
        goat2_host_kit::durable_fs::write_file_atomic_private_create_dirs(&self.path, &bytes)?;
        self.disk.revision.store(self.revision, Ordering::SeqCst);
        Ok(())
    }
}

impl SavedFile {
    /// The file's bytes, without the oldest lists of any instance when all of them exceed the
    /// limit: a file over it would not be read back at all.
    fn bytes_within(&mut self, limit: usize) -> std::io::Result<Vec<u8>> {
        loop {
            let bytes = serde_json::to_vec(self)?;
            let mut excess = bytes.len().saturating_sub(limit);
            if excess == 0 {
                return Ok(bytes);
            }
            while excess > 0 {
                let Some(oldest) = (self.instances.values_mut())
                    .filter(|instance| !instance.catalogs.is_empty())
                    .min_by(|a, b| a.catalogs[0].checked_at.cmp(&b.catalogs[0].checked_at))
                else {
                    return Err(std::io::Error::other("no list left to leave out"));
                };
                let dropped = oldest.catalogs.remove(0);
                excess = excess.saturating_sub(serde_json::to_vec(&dropped)?.len());
            }
        }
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
/// The compact window is left out: a change to it keeps the instance's lists while the host runs.
fn settings_digest(instance: &ProviderInstance) -> String {
    let config: BTreeMap<_, _> = (instance.config.iter())
        .filter(|(key, _)| key.as_str() != settings::AUTO_COMPACT_WINDOW)
        .collect();
    let settings = serde_json::json!([
        instance.driver,
        instance.acp_agent_id,
        config,
        instance.secret_config,
        instance.environment,
        instance.sign_in_environment,
        instance.own_data_home,
    ]);
    format!("{:x}", Sha256::digest(settings.to_string()))
}

/// A check's result is in the instance's row: shows the saved lists of the account it found, hides
/// them when it cannot tell, or drops them when it proves the account gone.
///
/// A session's reports count for the account confirmed while it runs. Whenever that account may
/// have changed the epoch ends, so nothing a session started before says is taken for the next one.
pub(super) fn probe_landed(state: &mut State, instance_id: &str) {
    let Some(probe) = state.probes.get(instance_id) else {
        return;
    };
    if refresh::holds_no_result(probe) {
        return;
    }
    let (known, standing) = (state.session_catalogs.kept.get(instance_id))
        .map_or((None, Standing::Waiting), |kept| {
            (kept.account.clone(), kept.standing)
        });
    let found = match probe.auth.status {
        ServerProviderAuthStatus::Authenticated => Account::of(probe),
        ServerProviderAuthStatus::Unauthenticated if standing == Standing::Confirmed => {
            end_epoch(state, instance_id);
            return state.session_catalogs.forget(instance_id);
        }
        ServerProviderAuthStatus::Unauthenticated => None,
        _ => return,
    };
    let finding = match (&known, &found) {
        (_, None) => Finding::Unclear,
        (None, Some(_)) => Finding::Same,
        (Some(known), Some(found)) => known.compare(found),
    };
    let (Some(found), Finding::Same | Finding::Other) = (found, finding) else {
        if standing == Standing::Confirmed {
            end_epoch(state, instance_id);
        }
        return state.session_catalogs.doubt(instance_id);
    };
    if standing == Standing::Unclear
        || (standing == Standing::Confirmed && finding == Finding::Other)
    {
        end_epoch(state, instance_id);
    }
    let account = match known {
        Some(known) if finding == Finding::Same => known.updated(&found),
        _ => found,
    };
    if finding == Finding::Other {
        state.session_catalogs.forget(instance_id);
    }
    state.session_catalogs.confirm(instance_id, account);
    match standing {
        Standing::Waiting => {
            show_saved(state, instance_id);
            save_early_reports(state, instance_id);
        }
        Standing::Unclear => show_saved(state, instance_id),
        Standing::Confirmed => {}
    }
}

/// Ends what the sessions running now may report, and takes their lists and the shown ones away.
fn end_epoch(state: &mut State, instance_id: &str) {
    let epoch = state
        .workspace_epochs
        .entry(instance_id.to_owned())
        .or_default();
    let before = *epoch;
    *epoch += 1;
    // This check already speaks for the epoch that starts.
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
}

/// Sessions that reported before the first check could name their account.
fn save_early_reports(state: &mut State, instance_id: &str) {
    let mut early: Vec<_> = (state.live_catalogs.iter())
        .filter(|((id, _), _)| id == instance_id)
        .map(|((_, cwd), catalog)| (cwd, catalog))
        .collect();
    early.sort_by(|a, b| a.1.checked_at.cmp(&b.1.checked_at));
    for (cwd, live) in early {
        state.session_catalogs.record(
            instance_id,
            cwd,
            &live.checked_at,
            &live.commands,
            &live.skills,
        );
    }
}

/// Shows the confirmed account's saved lists. A folder that already has a row keeps it: that row
/// is newer. The person can have stopped trusting a folder since its list was saved.
fn show_saved(state: &mut State, instance_id: &str) {
    let driver = account_select::driver_of(state, instance_id);
    let harness = registry_agents::harness_driver_of(state, instance_id);
    let outside = live_skills::names_outside(state.probes.get(instance_id));
    let saved = state.session_catalogs.confirmed(instance_id);
    if saved.is_empty() {
        return;
    }
    let host_lists = state
        .host_lists
        .get(instance_id)
        .cloned()
        .unwrap_or_default();
    let rows = state.workspaces.entry(instance_id.to_owned()).or_default();
    let mut shown: Vec<_> = saved
        .iter()
        .filter(|catalog| !rows.iter().any(|row| row.snapshot.cwd == catalog.cwd))
        .map(|catalog| {
            let mut skills = catalog.skills.clone();
            live_skills::drop_distrusted(&mut skills, driver.as_deref(), &catalog.cwd);
            let mut commands = catalog.commands.clone();
            live_skills::drop_distrusted_commands(
                &mut commands,
                harness.as_deref(),
                &catalog.cwd,
                &outside,
            );
            WorkspaceInventory {
                commands_inherited: false,
                skills_inherited: live_skills::says_nothing(&skills),
                skills_from_session: true,
                host_lists: host_lists.clone(),
                snapshot: ServerProviderWorkspaceSnapshot {
                    cwd: catalog.cwd.clone(),
                    checked_at: catalog.checked_at.clone(),
                    slash_commands: commands,
                    slash_commands_pending: None,
                    skills,
                },
            }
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
