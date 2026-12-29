//! Pure repository-key cache and folder probe helpers (moved from
//! `goat2-host-core::core::repository_keys`, host free).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use goat2_contracts::{CardCheckout, ThreadCard, WorkspaceStrategy};
use tokio::time::Instant;

use crate::projects::repository_identity::{
    FolderIdentity, repository_key_from_remote, resolve_folder_identity,
};

/// Longest one folder's read may take (the existence check and git calls).
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// The folder a card's repository key is read from: its workspace root, else its engine cwd.
pub fn folder_of(card: &ThreadCard) -> Option<&str> {
    card.workspace
        .as_ref()
        .map(|workspace| workspace.root.trim())
        .filter(|root| !root.is_empty())
        .or_else(|| Some(card.engine.cwd.trim()).filter(|cwd| !cwd.is_empty()))
}

/// Outcome of probing a folder on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderProbe {
    /// Folder does not exist on disk (e.g. deleted worktree): retain persisted card identity.
    Missing,
    /// Folder exists on disk and its identity was confirmed as one atomic generation.
    Resolved(FolderIdentity),
}

struct Entry {
    /// Confirmed or seeded atomic identity generation (`None` while pending or missing on disk).
    identity: Option<FolderIdentity>,
    /// True when pre-seeded from a `WorkspaceStrategy` repo source before the bare cache exists.
    seeded: bool,
    /// When the folder may be read again.
    due: Instant,
}

/// The known repository identity of each folder this host's cards work in.
#[derive(Default)]
pub struct RepositoryKeys {
    known: Mutex<HashMap<String, Entry>>,
}

impl RepositoryKeys {
    /// The card's live repository key as known now.
    pub fn key_for(&self, card: &ThreadCard) -> Option<String> {
        self.key_of(folder_of(card)?)
    }

    pub fn root_commit_for(&self, card: &ThreadCard) -> Option<String> {
        self.root_commit_of(folder_of(card)?)
    }

    pub fn checkout_for(&self, card: &ThreadCard) -> Option<CardCheckout> {
        self.checkout_of(folder_of(card)?)
    }

    pub fn checkout_of(&self, folder: &str) -> Option<CardCheckout> {
        self.known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(folder)
            .and_then(|entry| entry.identity.as_ref().map(|id| id.checkout.clone()))
    }

    pub fn key_of(&self, folder: &str) -> Option<String> {
        self.known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(folder)
            .and_then(|entry| entry.identity.as_ref().and_then(|id| id.key.clone()))
    }

    pub fn root_commit_of(&self, folder: &str) -> Option<String> {
        self.known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(folder)
            .and_then(|entry| {
                entry
                    .identity
                    .as_ref()
                    .and_then(|id| id.root_commit_sha.clone())
            })
    }

    /// Overlays live confirmed/seeded identity onto `card` as one atomic generation. When the
    /// folder has not been probed yet or is missing on disk, preserves the card's persisted
    /// `(repository_key, root_commit_sha, checkout)` so deleted worktrees never lose identity.
    pub fn overlay_card(&self, card: &mut ThreadCard) {
        let Some(folder) = folder_of(card) else {
            return;
        };
        let live = self
            .known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(folder)
            .and_then(|entry| entry.identity.clone());
        if let Some(identity) = live {
            card.repository_key = identity.key;
            card.root_commit_sha = identity.root_commit_sha;
            card.checkout = Some(identity.checkout);
        }
    }

    /// Pre-seeds a folder's canonical repository key and checkout from a `WorkspaceStrategy`
    /// carrying `githubRepo` / `repoUrl`, so the card joins its repository group immediately
    /// while the managed bare repository is still cloning. Returns the seeded `(key, checkout)`.
    pub fn seed_from_workspace_strategy(
        &self,
        folder: &str,
        strategy: &WorkspaceStrategy,
        ttl: Duration,
    ) -> Option<(String, CardCheckout)> {
        let Ok(Some(https_url)) = strategy.repo_source_url() else {
            return None;
        };
        let key = repository_key_from_remote(https_url.as_str());
        if key.is_empty() {
            return None;
        }
        let checkout = CardCheckout {
            main_root: Some(folder.to_owned()),
        };
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if known
            .get(folder)
            .is_none_or(|entry| entry.identity.as_ref().is_none_or(|id| id.key.is_none()))
        {
            known.insert(
                folder.to_owned(),
                Entry {
                    identity: Some(FolderIdentity {
                        key: Some(key.clone()),
                        root_commit_sha: None,
                        checkout: checkout.clone(),
                    }),
                    seeded: true,
                    due: Instant::now() + ttl,
                },
            );
        }
        Some((key, checkout))
    }

    /// Whether the folder has never been read or is due again.
    pub fn due(&self, folder: &str, now: Instant) -> bool {
        self.known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(folder)
            .is_none_or(|entry| entry.due <= now)
    }

    /// Marks a folder as being read, so cards that change meanwhile do not queue it again.
    pub fn hold(&self, folder: &str) {
        let due = Instant::now() + READ_TIMEOUT * 2;
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        known
            .entry(folder.to_owned())
            .and_modify(|entry| entry.due = due)
            .or_insert(Entry {
                identity: None,
                seeded: false,
                due,
            });
    }

    /// Records a folder probe result; returns `true` when the live served identity changed.
    ///
    /// - `FolderProbe::Missing` preserves any pre-seeded entry while a bare cache clones, and
    ///   otherwise records `identity: None` so `overlay_card` falls back to persisted card metadata.
    /// - `FolderProbe::Resolved` replaces the entry atomically as one generation.
    pub fn record_probe(&self, folder: &str, probe: FolderProbe, due: Instant) -> bool {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        match probe {
            FolderProbe::Missing => {
                if let Some(existing) = known.get_mut(folder) {
                    if existing.seeded
                        && existing
                            .identity
                            .as_ref()
                            .is_some_and(|id| id.key.is_some())
                    {
                        existing.due = due;
                        return false;
                    }
                    let changed = existing.identity.is_some();
                    existing.identity = None;
                    existing.seeded = false;
                    existing.due = due;
                    changed
                } else {
                    known.insert(
                        folder.to_owned(),
                        Entry {
                            identity: None,
                            seeded: false,
                            due,
                        },
                    );
                    false
                }
            }
            FolderProbe::Resolved(identity) => {
                let before = known.get(folder).and_then(|entry| entry.identity.clone());
                let changed = before.as_ref() != Some(&identity);
                known.insert(
                    folder.to_owned(),
                    Entry {
                        identity: Some(identity),
                        seeded: false,
                        due,
                    },
                );
                changed
            }
        }
    }

    /// Backwards-compatible wrapper for recording a probe without a root commit SHA.
    pub fn record(
        &self,
        folder: &str,
        key: Option<String>,
        checkout: Option<CardCheckout>,
        due: Instant,
    ) -> bool {
        match checkout {
            Some(checkout) => self.record_probe(
                folder,
                FolderProbe::Resolved(FolderIdentity {
                    key,
                    root_commit_sha: None,
                    checkout,
                }),
                due,
            ),
            None => self.record_probe(folder, FolderProbe::Missing, due),
        }
    }

    /// Keeps the current live entry intact after a transient probe error, retrying after `due`.
    pub fn defer_after_error(&self, folder: &str, due: Instant) {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        known
            .entry(folder.to_owned())
            .and_modify(|entry| entry.due = due)
            .or_insert(Entry {
                identity: None,
                seeded: false,
                due,
            });
    }
}

/// Zero-polling persistence retry queue retaining each folder's latest confirmed `FolderIdentity`.
#[derive(Default)]
pub struct PersistRetryQueue {
    entries: Vec<(Instant, String, FolderIdentity)>,
}

impl PersistRetryQueue {
    pub fn clear(&mut self, folder: &str) {
        self.entries.retain(|(_, existing, _)| existing != folder);
    }

    pub fn schedule(&mut self, retry_at: Instant, folder: String, identity: FolderIdentity) {
        self.clear(&folder);
        self.entries.push((retry_at, folder, identity));
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.entries.iter().map(|(at, _, _)| *at).min()
    }

    pub fn take_due(&mut self, now: Instant) -> Vec<(String, FolderIdentity)> {
        let mut due = Vec::new();
        let mut waiting = Vec::new();
        for entry in std::mem::take(&mut self.entries) {
            if entry.0 <= now {
                due.push((entry.1, entry.2));
            } else {
                waiting.push(entry);
            }
        }
        self.entries = waiting;
        due
    }
}

/// Classifies a completed folder probe into `(ttl, resolved_identity)`.
pub fn probe_ttl(probe: &FolderProbe, positive: Duration, negative: Duration) -> Duration {
    match probe {
        FolderProbe::Resolved(id) if id.key.is_some() || id.root_commit_sha.is_some() => positive,
        _ => negative,
    }
}

/// Probes a folder's checkout, remote grouping key, and shallow-safe root commit SHA.
/// Returns `Ok(FolderProbe::Missing)` when absent on disk, `Err(())` on timeout/git error.
pub async fn read_key(folder: PathBuf) -> Result<FolderProbe, ()> {
    read_key_in(None, folder).await
}

/// Like [`read_key`], authorizing explicit `GIT_DIR` only for verified managed bare repositories
/// beneath `<data_dir>/repos` so bare-repo bootstrapped threads recover their key and checkout
/// from disk as well as after host restarts.
///
/// Only the host's own sync asks, so a folder on an external volume that macOS has not allowed is a failed read, tried
/// again later.
pub async fn read_key_in(data_dir: Option<&Path>, folder: PathBuf) -> Result<FolderProbe, ()> {
    if !goat2_engine_api::external_volume::background_may_read(&folder) {
        return Err(());
    }
    let base_git = goat2_host_worktree::git::Git::default();
    let git = match data_dir {
        Some(dir) => {
            goat2_host_worktree::managed_repo::git_for_verified_root(&base_git, dir, &folder)
        }
        None => base_git,
    };
    let read = async {
        match resolve_folder_identity(&git, &folder)
            .await
            .map_err(|_| ())?
        {
            Some(identity) => Ok(FolderProbe::Resolved(identity)),
            None => Ok(FolderProbe::Missing),
        }
    };
    tokio::time::timeout(READ_TIMEOUT, read)
        .await
        .map_err(|_| ())?
}

/// The due folders of these cards, each held for its read.
pub fn take_due<'a>(
    keys: &RepositoryKeys,
    cards: impl IntoIterator<Item = &'a ThreadCard>,
) -> Vec<String> {
    let now = Instant::now();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for card in cards {
        if card.machine.is_some() {
            continue;
        }
        let Some(folder) = folder_of(card) else {
            continue;
        };
        if seen.insert(folder) && keys.due(folder, now) {
            keys.hold(folder);
            out.push(folder.to_owned());
        }
    }
    out
}
