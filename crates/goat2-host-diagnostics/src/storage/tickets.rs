//! The single-use consent tickets: approval, revocation, the bound on how many wait, and their file.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{CONSENT_TICKETS_FILENAME, StorageConsentGuard, StorageConsentTicket};

pub(super) const CONSENT_TICKETS_SCHEMA_VERSION: u32 = 1;

/// Maximum number of active pending consent tickets retained in memory and on disk.
pub const MAX_PENDING_TICKETS: usize = 64;

/// Maximum persisted consent ticket file size accepted on load (2 MiB).
const MAX_TICKET_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PersistedTicketStore {
    pub(super) version: u32,
    #[serde(default)]
    pub(super) tickets: Vec<StorageConsentTicket>,
}

#[derive(Clone)]
pub(super) struct StoredTicket {
    pub(super) ticket: StorageConsentTicket,
    pub(super) created_at_dt: DateTime<Utc>,
    pub(super) expires_at_dt: DateTime<Utc>,
    pub(super) insertion_seq: u64,
}

fn is_pending_ticket(stored: &StoredTicket, now: DateTime<Utc>) -> bool {
    !stored.ticket.consumed && !stored.ticket.revoked && now <= stored.expires_at_dt
}

pub(super) fn prune_old_tickets(
    tickets: &mut HashMap<String, StoredTicket>,
    now: DateTime<Utc>,
    max_pending: usize,
) {
    // Retain recently expired/consumed/revoked tickets briefly while the table is below capacity
    // so replay/revoke/expiry calls return specific refusal codes; once at capacity, drop
    // inactive entries first before evicting any live pending ticket.
    if tickets.len() >= MAX_PENDING_TICKETS {
        tickets.retain(|_, stored| is_pending_ticket(stored, now));
    }

    let pending_count = tickets
        .values()
        .filter(|stored| is_pending_ticket(stored, now))
        .count();
    if pending_count <= max_pending {
        return;
    }

    // Evict oldest unapproved pending tickets first, then oldest approved pending tickets,
    // keeping both memory and persisted JSON strictly O(1) bounded.
    let mut pending_keys: Vec<(bool, DateTime<Utc>, u64, String)> = tickets
        .iter()
        .filter(|(_, stored)| is_pending_ticket(stored, now))
        .map(|(id, stored)| {
            (
                stored.ticket.approved,
                stored.created_at_dt,
                stored.insertion_seq,
                id.clone(),
            )
        })
        .collect();
    pending_keys.sort();

    let to_evict = pending_count - max_pending;
    for (_, _, _, id) in pending_keys.into_iter().take(to_evict) {
        tickets.remove(&id);
    }
}

pub(super) fn load_persisted_tickets(
    path: &Path,
    now: DateTime<Utc>,
) -> (HashMap<String, StoredTicket>, u64) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (HashMap::new(), 0);
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_TICKET_FILE_BYTES {
        return (HashMap::new(), 0);
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(_) => return (HashMap::new(), 0),
    };
    let Ok(fd_meta) = file.metadata() else {
        return (HashMap::new(), 0);
    };
    if !fd_meta.is_file() || fd_meta.len() > MAX_TICKET_FILE_BYTES {
        return (HashMap::new(), 0);
    }

    let mut bytes = Vec::with_capacity((fd_meta.len() as usize).min(64 * 1024));
    let mut limited = file.take(MAX_TICKET_FILE_BYTES + 1);
    if limited.read_to_end(&mut bytes).is_err() || (bytes.len() as u64) > MAX_TICKET_FILE_BYTES {
        return (HashMap::new(), 0);
    }

    let store: PersistedTicketStore = match serde_json::from_slice(&bytes) {
        Ok(store) => store,
        Err(_) => return (HashMap::new(), 0),
    };
    if store.version != CONSENT_TICKETS_SCHEMA_VERSION {
        return (HashMap::new(), 0);
    }
    let mut map = HashMap::with_capacity(store.tickets.len().min(MAX_PENDING_TICKETS));
    let mut next_seq = 0u64;
    for ticket in store.tickets {
        let Ok(parsed_exp) = DateTime::parse_from_rfc3339(&ticket.expires_at) else {
            continue;
        };
        let expires_at_dt = parsed_exp.with_timezone(&Utc);
        let created_at_dt = DateTime::parse_from_rfc3339(&ticket.created_at)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or(expires_at_dt);
        let insertion_seq = next_seq;
        next_seq = next_seq.saturating_add(1);
        map.insert(
            ticket.approval_id.clone(),
            StoredTicket {
                ticket,
                created_at_dt,
                expires_at_dt,
                insertion_seq,
            },
        );
    }
    prune_old_tickets(&mut map, now, MAX_PENDING_TICKETS);
    (map, next_seq)
}

pub(super) fn persist_tickets_atomic(
    path: &Path,
    tickets: &HashMap<String, StoredTicket>,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut list: Vec<StorageConsentTicket> = tickets.values().map(|s| s.ticket.clone()).collect();
    list.sort_by(|a, b| a.approval_id.cmp(&b.approval_id));

    let payload = PersistedTicketStore {
        version: CONSENT_TICKETS_SCHEMA_VERSION,
        tickets: list,
    };
    let body = serde_json::to_vec(&payload).map_err(std::io::Error::other)?;

    let tmp_name = format!(".{CONSENT_TICKETS_FILENAME}.tmp.{}", Uuid::new_v4());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let write_result = (|| -> std::io::Result<()> {
        let mut file = options.open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&body)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }

    Ok(())
}

impl StorageConsentGuard {
    /// Mark an open, unexpired, unconsumed, unrevoked consent ticket as person-approved and persist.
    pub fn approve_ticket(&self, approval_id: &str) -> Result<StorageConsentTicket, String> {
        let now = (self.inner.clock)();
        self.change_ticket(approval_id, "approved", |stored| {
            if stored.ticket.revoked {
                return Err("approval ticket revoked".to_owned());
            }
            if now > stored.expires_at_dt {
                return Err("approval ticket expired".to_owned());
            }
            stored.ticket.approved = true;
            Ok(())
        })
    }

    /// Revoke a consent ticket so it can never be approved or executed (even across restarts).
    pub fn revoke_ticket(&self, approval_id: &str) -> Result<StorageConsentTicket, String> {
        self.change_ticket(approval_id, "revoked", |stored| {
            stored.ticket.revoked = true;
            Ok(())
        })
    }

    /// Applies `change` to an unconsumed ticket and persists it; a ticket that could not be saved
    /// keeps what it said before.
    fn change_ticket(
        &self,
        approval_id: &str,
        what: &str,
        change: impl FnOnce(&mut StoredTicket) -> Result<(), String>,
    ) -> Result<StorageConsentTicket, String> {
        let mut tickets = self.tickets();
        let Some(stored) = tickets.get_mut(approval_id) else {
            return Err("approval ticket not found".to_owned());
        };
        if stored.ticket.consumed {
            return Err("approval ticket already consumed".to_owned());
        }
        let before = stored.ticket.clone();
        change(stored)?;
        let updated = stored.ticket.clone();
        if let Err(err) = persist_tickets_atomic(&self.tickets_path(), &tickets) {
            if let Some(entry) = tickets.get_mut(approval_id) {
                entry.ticket = before;
            }
            return Err(format!("could not persist {what} ticket: {err}"));
        }
        Ok(updated)
    }
}
