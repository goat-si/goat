//! This machine's paired phones (R-D phones slice 3b, docs/design/mesh-phones.md, owner-approved 2026-11-30): a phone
//! is a goat2 service client of this machine, never a mesh member. The list lives in "<data dir>/mesh/phones.json" and
//! is sent to the Pen node with service.clients on every registration of the goat2 service and on every change, so
//! the node admits exactly these phones' Noise keys.
//!
//! The file follows the S16 bindings rules: a file that does not parse is moved aside ("phones.json.unreadable-<unix
//! seconds>") and never overwritten; one that exists but cannot be read or moved aside leaves the store refusing new
//! phones. Adding a phone needs a durable write first (a phone that would vanish at a restart is not added). Removing
//! fails toward revoking (lane E): the phone leaves memory and the node's list at once, and a failed save is reported
//! after. The list's gen (service.clients needs a larger one each time) is kept in "phones.gen" and never below the
//! current time in milliseconds, so a moved-aside phones.json can never send a gen below one the node saw.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{MAX_PHONES, PhoneRow};
use goat2_mesh::pen::Registration;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// One paired phone as kept on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredPhone {
    /// The Pen client list id (26 lowercase base32 characters, made by this host).
    pub id: String,
    /// The phone's Noise key, as Pen admits it (43 base64url characters).
    pub noise_pub: String,
    pub name: String,
    pub platform: String,
    pub paired_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PhonesFile {
    phones: Vec<StoredPhone>,
}

enum Store {
    /// Tests: memory only, every write succeeds.
    Memory,
    File {
        phones: PathBuf,
        gen_path: PathBuf,
    },
    /// The file exists but could not be read or moved aside: never overwritten, no phone added.
    Broken,
}

/// Why remove_phones reports a failure after revoking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RemoveError {
    #[error("the phones were removed, but the list could not be saved")]
    NotSaved,
}

/// This machine's phones: the store, the feed the local UI subscribes to, and the current Pen registration.
pub struct Phones {
    store: Store,
    list: Mutex<Vec<StoredPhone>>,
    last_gen: Mutex<u64>,
    feed: watch::Sender<Vec<PhoneRow>>,
    registration: Mutex<Option<Arc<Registration>>>,
    /// One list change (memory, node, disk) at a time.
    change: tokio::sync::Mutex<()>,
}

fn rows(list: &[StoredPhone]) -> Vec<PhoneRow> {
    let mut rows: Vec<PhoneRow> = list
        .iter()
        .map(|p| PhoneRow {
            id: p.id.clone(),
            name: p.name.clone(),
            platform: p.platform.clone(),
            paired_at: p.paired_at.clone(),
            last_seen_at: p.last_seen_at.clone(),
            // slice 4 (the phone router) knows which phones have a stream open
            connected: false,
        })
        .collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    rows
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Phones {
    /// Reads "<data dir>/mesh/phones.json" (see the module doc for an unreadable file).
    pub fn load(data_dir: &Path) -> Self {
        let dir = data_dir.join("mesh");
        let path = dir.join("phones.json");
        let gen_path = dir.join("phones.gen");
        let (list, store) = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<PhonesFile>(&bytes) {
                Ok(file) if file.phones.len() <= MAX_PHONES => (
                    file.phones,
                    Store::File {
                        phones: path,
                        gen_path,
                    },
                ),
                _ => {
                    let secs = now_ms() / 1000;
                    let aside = path.with_file_name(format!("phones.json.unreadable-{secs}"));
                    match std::fs::rename(&path, &aside) {
                        Ok(()) => {
                            tracing::warn!(aside = %aside.display(), "the phone list did not parse; moved aside, starting with no phones");
                            (
                                Vec::new(),
                                Store::File {
                                    phones: path,
                                    gen_path,
                                },
                            )
                        }
                        Err(e) => {
                            tracing::warn!(%e, "the phone list did not parse and could not be moved aside; no phone is added until it can be");
                            (Vec::new(), Store::Broken)
                        }
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
                Vec::new(),
                Store::File {
                    phones: path,
                    gen_path,
                },
            ),
            Err(e) => {
                tracing::warn!(%e, "the phone list could not be read; no phone is added until it can be");
                (Vec::new(), Store::Broken)
            }
        };
        let last_gen = match &store {
            Store::File { gen_path, .. } => std::fs::read_to_string(gen_path)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0),
            _ => 0,
        };
        Self::with(store, list, last_gen)
    }

    /// A list kept in memory only (tests).
    pub fn in_memory() -> Self {
        Self::with(Store::Memory, Vec::new(), 0)
    }

    fn with(store: Store, list: Vec<StoredPhone>, last_gen: u64) -> Self {
        let (feed, _) = watch::channel(rows(&list));
        Self {
            store,
            list: Mutex::new(list),
            last_gen: Mutex::new(last_gen),
            feed,
            registration: Mutex::new(None),
            change: tokio::sync::Mutex::new(()),
        }
    }

    /// The phone list as the local UI sees it (subscribe_phones), now and on every change.
    pub fn subscribe(&self) -> watch::Receiver<Vec<PhoneRow>> {
        self.feed.subscribe()
    }

    pub fn rows(&self) -> Vec<PhoneRow> {
        rows(&self.list.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// The next gen: above every gen sent before and never below the time in milliseconds; kept on disk.
    fn next_gen(&self) -> u64 {
        let mut last = self.last_gen.lock().unwrap_or_else(|p| p.into_inner());
        let next = (*last + 1).max(now_ms()).min((1 << 53) - 1);
        *last = next;
        if let Store::File { gen_path, .. } = &self.store
            && let Err(e) = write_atomic(gen_path, next.to_string().as_bytes())
        {
            tracing::warn!(%e, "the phone list gen could not be saved (the time floor keeps it rising)");
        }
        next
    }

    fn client_pairs(&self) -> Vec<(String, String)> {
        self.list
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|p| (p.id.clone(), p.noise_pub.clone()))
            .collect()
    }

    /// Sends the current list to the node, when a registration is attached. A failure is logged: the next
    /// registration sends the list again.
    async fn send(&self) {
        let registration = self
            .registration
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(registration) = registration {
            let generation = self.next_gen();
            if let Err(e) = registration
                .set_clients(generation, &self.client_pairs())
                .await
            {
                tracing::warn!(%e, "the phone list did not reach the Pen node");
            }
        }
    }

    /// A new registration of the goat2 service: it starts with an empty list, so the current one goes out at once.
    pub async fn attach(&self, registration: Arc<Registration>) {
        let _change = self.change.lock().await;
        *self.registration.lock().unwrap_or_else(|p| p.into_inner()) = Some(registration);
        self.send().await;
    }

    /// The registration ended (its run returned or was aborted).
    pub fn detach(&self) {
        *self.registration.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// remove_phones: the listed phones leave memory and the node's list at once (its sessions close), then the list
    /// is saved; ids not listed are ignored. Fails toward revoking: a save failure is reported only after.
    pub async fn remove(&self, ids: &[String]) -> Result<(), RemoveError> {
        let _change = self.change.lock().await;
        let removed = {
            let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let before = list.len();
            list.retain(|p| !ids.contains(&p.id));
            before != list.len()
        };
        if !removed {
            return Ok(());
        }
        self.feed.send_replace(self.rows());
        self.send().await;
        self.save().map_err(|e| {
            tracing::warn!(%e, "removed phones could not be saved; they stay removed until a restart reads the old list");
            RemoveError::NotSaved
        })
    }

    fn save(&self) -> std::io::Result<()> {
        let path = match &self.store {
            Store::Memory => return Ok(()),
            Store::Broken => {
                return Err(std::io::Error::other("the phone list file is unreadable"));
            }
            Store::File { phones, .. } => phones,
        };
        let file = PhonesFile {
            phones: self.list.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
#[path = "phones_tests.rs"]
mod tests;
