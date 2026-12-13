//! Pure repository-key cache and folder probe helpers (moved from
//! `goat2-host-core::core::repository_keys`, host free).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use goat2_contracts::{CardCheckout, ThreadCard};
use tokio::time::Instant;

use crate::projects::repository_identity::{
    resolve_main_checkout, resolve_repository_identity_probed,
};

/// Longest one folder's read may take (the existence check and three git calls).
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// The folder a card's repository key is read from: its workspace root, else its engine cwd.
pub fn folder_of(card: &ThreadCard) -> Option<&str> {
    card.workspace
        .as_ref()
        .map(|workspace| workspace.root.trim())
        .filter(|root| !root.is_empty())
        .or_else(|| Some(card.engine.cwd.trim()).filter(|cwd| !cwd.is_empty()))
}

struct Entry {
    key: Option<String>,
    checkout: Option<CardCheckout>,
    /// When the folder may be read again.
    due: Instant,
}

/// The known repository key of each folder this host's cards work in.
#[derive(Default)]
pub struct RepositoryKeys {
    known: Mutex<HashMap<String, Entry>>,
}

impl RepositoryKeys {
    /// The card's repository key as known now.
    pub fn key_for(&self, card: &ThreadCard) -> Option<String> {
        self.key_of(folder_of(card)?)
    }

    pub fn checkout_for(&self, card: &ThreadCard) -> Option<CardCheckout> {
        self.checkout_of(folder_of(card)?)
    }

    pub fn checkout_of(&self, folder: &str) -> Option<CardCheckout> {
        self.known
            .lock()
            .expect("repository keys")
            .get(folder)
            .and_then(|entry| entry.checkout.clone())
    }

    pub fn key_of(&self, folder: &str) -> Option<String> {
        self.known
            .lock()
            .expect("repository keys")
            .get(folder)
            .and_then(|entry| entry.key.clone())
    }

    /// Whether the folder has never been read or is due again.
    pub fn due(&self, folder: &str, now: Instant) -> bool {
        self.known
            .lock()
            .expect("repository keys")
            .get(folder)
            .is_none_or(|entry| entry.due <= now)
    }

    /// Marks a folder as being read, so cards that change meanwhile do not queue it again.
    pub fn hold(&self, folder: &str) {
        let due = Instant::now() + READ_TIMEOUT * 2;
        let mut known = self.known.lock().expect("repository keys");
        known
            .entry(folder.to_owned())
            .and_modify(|entry| entry.due = due)
            .or_insert(Entry {
                key: None,
                checkout: None,
                due,
            });
    }

    /// Records a read; true when the key served for the folder changed.
    pub fn record(
        &self,
        folder: &str,
        key: Option<String>,
        checkout: Option<CardCheckout>,
        due: Instant,
    ) -> bool {
        let mut known = self.known.lock().expect("repository keys");
        let before = known.get(folder).and_then(|entry| entry.key.clone());
        let changed =
            before != key || known.get(folder).and_then(|entry| entry.checkout.clone()) != checkout;
        known.insert(folder.to_owned(), Entry { key, checkout, due });
        changed
    }
}

/// One folder's key: None without a usable git remote; Err when the read failed or timed out.
pub async fn read_key(folder: PathBuf) -> Result<(Option<String>, Option<CardCheckout>), ()> {
    let git = goat2_host_worktree::git::Git::default();
    // The reader checks the folder on a detached thread under its own bound and bounds each git call.
    let read = async {
        let checkout = resolve_main_checkout(&git, &folder).await.map_err(|_| ())?;
        let key = if checkout.is_some() {
            resolve_repository_identity_probed(&git, &folder)
                .await
                .map_err(|_| ())?
                .map(|identity| identity.grouping_key().to_owned())
        } else {
            None
        };
        Ok((key, checkout))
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
