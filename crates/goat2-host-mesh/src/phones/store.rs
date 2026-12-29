//! Owner-only persistence, load/validation, and monotonic list generation for [`super::Phones`].

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use goat2_contracts::{MAX_PHONE_SCOPES, MAX_PHONES, valid_scope};
use tokio::sync::{broadcast, watch};

use super::Phones;
use super::connection::LastSeenPersist;
use super::pairing::PairingState;
use super::types::{PhonesFile, Store, StoredPhone, now_ms, qr_direct_from_env, rows};

impl Phones {
    /// Reads "<data dir>/mesh/phones.json" (see the module doc for an unreadable file).
    pub fn load(data_dir: &Path) -> Self {
        let dir = data_dir.join("mesh");
        let path = dir.join("phones.json");
        let gen_path = dir.join("phones.gen");
        // a list written by an older build may be 0644: the phones' keys are owner-only from here on
        owner_only(&path);
        owner_only(&gen_path);
        let mut offline_unrevoked = Vec::new();
        let (list, store) = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<PhonesFile>(&bytes) {
                Ok(file)
                    if file.phones.len() <= MAX_PHONES && file.phones.iter().all(valid_stored) =>
                {
                    offline_unrevoked = file.offline_unrevoked;
                    (
                        file.phones,
                        Store::File {
                            phones: path,
                            gen_path,
                        },
                    )
                }
                _ => {
                    let aside = path.with_file_name(format!("phones.json.unreadable-{}", now_ms()));
                    match std::fs::rename(&path, &aside) {
                        Ok(()) => {
                            owner_only(&aside);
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
        // A moved-aside list stays the reason for an empty one across restarts until this host saves phones.json.
        let own_list = match &store {
            Store::File { phones, .. } => phones.exists() || !moved_aside_in(&dir),
            Store::Memory | Store::Broken => false,
        };
        let last_gen = match &store {
            Store::File { gen_path, .. } => std::fs::read_to_string(gen_path)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0),
            _ => 0,
        };
        let phones = Self::with(store, list, last_gen);
        phones
            .own_list
            .store(own_list, std::sync::atomic::Ordering::SeqCst);
        for id in phones.offline_marker_ids() {
            if !offline_unrevoked.contains(&id) {
                offline_unrevoked.push(id);
            }
        }
        if !offline_unrevoked.is_empty() {
            *phones
                .offline_unrevoked
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = offline_unrevoked;
            if phones.tombstone_offline_trust_with_retry(Vec::new(), now_ms())
                && let Err(e) = phones.save()
            {
                tracing::warn!(%e, "phones.json still names offline revocations that have landed; they are applied again harmlessly");
            }
        }
        phones
    }

    /// A list kept in memory only (tests).
    pub fn in_memory() -> Self {
        let phones = Self::with(Store::Memory, Vec::new(), 0);
        phones
            .own_list
            .store(true, std::sync::atomic::Ordering::SeqCst);
        phones
    }

    fn with(store: Store, list: Vec<StoredPhone>, last_gen: u64) -> Self {
        let connected = BTreeMap::new();
        let (feed, _) = watch::channel(rows(&list, &connected));
        let (list_rev, _) = watch::channel(0u64);
        Self {
            store,
            list: Mutex::new(list),
            connected: Mutex::new(connected),
            last_gen: Mutex::new(last_gen),
            feed,
            list_rev,
            list_change: std::sync::OnceLock::new(),
            registration: Mutex::new(None),
            change: tokio::sync::Mutex::new(()),
            node: Mutex::new(None),
            pairing: Mutex::new(PairingState::default()),
            events: broadcast::channel(64).0,
            resending: std::sync::atomic::AtomicBool::new(false),
            rejoin: tokio::sync::Notify::new(),
            qr_direct: std::sync::atomic::AtomicBool::new(qr_direct_from_env()),
            own_list: std::sync::atomic::AtomicBool::new(false),
            room_revocations: Mutex::new(()),
            room_unjournaled: Mutex::new(Default::default()),
            room_flush: tokio::sync::Mutex::new(()),
            room_rotating: std::sync::atomic::AtomicBool::new(false),
            sign_key_binds: Mutex::new(BTreeMap::new()),
            sign_key_binds_watch: watch::channel(0).0,
            machine_checks: std::sync::OnceLock::new(),
            offline_unrevoked: Mutex::new(Vec::new()),
            last_seen_persist: Mutex::new(LastSeenPersist::default()),
            last_seen_wake: tokio::sync::Notify::new(),
            #[cfg(test)]
            last_seen_flushed: tokio::sync::Notify::new(),
        }
    }

    /// The next gen: above every gen sent before and never below the time in milliseconds; kept on disk.
    pub(super) fn next_gen(&self) -> u64 {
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

    pub(super) fn save(&self) -> std::io::Result<()> {
        let path = match &self.store {
            Store::Memory => return Ok(()),
            Store::Broken => {
                return Err(std::io::Error::other("the phone list file is unreadable"));
            }
            Store::File { phones, .. } => phones,
        };
        self.secure_offline_marker()?;
        let phones = self.list.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let offline_unrevoked = self
            .offline_unrevoked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let file = PhonesFile {
            phones,
            offline_unrevoked,
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)?;
        // saved by this host: its own list from now on, also after a restart (phones.json exists again)
        if !self
            .own_list
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            self.tell_list_change();
        }
        Ok(())
    }
}

/// Whether a phones.json that did not parse was moved aside in dir (phones.json.unreadable-<ms>).
pub(super) fn moved_aside_in(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("phones.json.unreadable-")
        })
    })
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use crate::secrets::store::{replace_file, set_mode, write_exclusive};
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    set_mode(dir, 0o700)?;
    // owner-only like the secret store (secrets/store.rs set): the temp is created exclusively with mode 0600 (never
    // following or reusing a path), synced, then renamed over the name and the folder synced; an add relies on the
    // write being durable. One temp name per file (phones.json.tmp, phones.gen.tmp); one left by a crash goes first
    // (removing a link removes the link, not what it points at), or every later write would fail.
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    match std::fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    // replace_file waits out a reader that holds the file without delete sharing on Windows
    // (docs/design/windows-landmine-audit.md atomic-rename-loses-to-scanner).
    if let Err(e) = write_exclusive(&tmp, bytes, true).and_then(|()| replace_file(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // Windows cannot open a folder as a file (ERROR_ACCESS_DENIED), and NTFS journals the rename
    // (docs/design/windows-landmine-audit.md WA-1).
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// An existing file of the phone store made owner-only (0600); a missing one is fine.
pub(super) fn owner_only(path: &Path) {
    match crate::secrets::store::set_mode(path, 0o600) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(%e, path = %path.display(), "a phone store file could not be made owner-only");
        }
        _ => {}
    }
}

/// A stored phone the node would take (service.clients' rules): a refused entry would stop every list send.
pub(super) fn valid_stored(p: &StoredPhone) -> bool {
    let mut seen_scopes = std::collections::BTreeSet::new();
    p.id.len() == 26
        && p.id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
        && goat2_mesh::pen::decode_key32(&p.noise_pub).is_some()
        && p.sign_pub
            .as_deref()
            .is_none_or(|s| goat2_mesh::pen::decode_key32(s).is_some())
        && p.scopes.len() <= MAX_PHONE_SCOPES
        && p.scopes
            .iter()
            .all(|scope| valid_scope(scope) && seen_scopes.insert(scope.as_str()))
}
