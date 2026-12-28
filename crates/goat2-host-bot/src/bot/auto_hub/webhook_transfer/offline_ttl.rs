//! How long a relay may keep each webhook's deliveries while this Hub is offline (`<dataDir>/auto_hub/offline-ttl.json`).
//! A webhook that is not in the file has the default, on a relay whose operator turned the feature on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_pen_proto::webhook::{MAX_OFFLINE_TTL_SECS, valid_id};
use serde::{Deserialize, Serialize};

use super::TransferError;
use super::journal::{journal_dir, read_journal_file, write_journal_file};

/// One day.
pub const DEFAULT_OFFLINE_TTL_SECS: u32 = 86_400;
/// Entries the file holds at most: as many routes as one account may have on a relay.
const MAX_ENTRIES: usize = 256;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct File {
    version: u32,
    seconds: BTreeMap<String, u32>,
}

pub(super) struct OfflineTtls {
    path: PathBuf,
    /// None when the file can not be read. Nothing is kept then, since the owner may have turned it off.
    seconds: Mutex<Option<BTreeMap<String, u32>>>,
}

impl OfflineTtls {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = journal_dir(data_dir).join("offline-ttl.json");
        let seconds = if path.exists() {
            let file = read_journal_file::<File>(&path).ok();
            let file = file.filter(|f| f.version == 1).map(|f| f.seconds);
            if file.is_none() {
                tracing::warn!(
                    "the webhook offline settings can not be read, so relays keep nothing"
                );
            }
            file
        } else {
            Some(BTreeMap::new())
        };
        OfflineTtls {
            path,
            seconds: Mutex::new(seconds),
        }
    }

    pub(super) fn get(&self, webhook_id: &str) -> u32 {
        let seconds = self.seconds.lock().unwrap_or_else(|p| p.into_inner());
        seconds.as_ref().map_or(0, |all| {
            let own = all.get(webhook_id).copied();
            own.unwrap_or(DEFAULT_OFFLINE_TTL_SECS)
                .min(MAX_OFFLINE_TTL_SECS)
        })
    }

    pub(super) fn set(&self, webhook_id: &str, ttl_secs: u32) -> Result<(), TransferError> {
        if !valid_id(webhook_id) || ttl_secs > MAX_OFFLINE_TTL_SECS {
            return Err(TransferError::InvalidState);
        }
        let mut seconds = self.seconds.lock().unwrap_or_else(|p| p.into_inner());
        let mut next = seconds.clone().unwrap_or_default();
        if ttl_secs == DEFAULT_OFFLINE_TTL_SECS {
            next.remove(webhook_id);
        } else {
            next.insert(webhook_id.to_owned(), ttl_secs);
        }
        if next.len() > MAX_ENTRIES {
            return Err(TransferError::InvalidState);
        }
        let file = File {
            version: 1,
            seconds: next.clone(),
        };
        write_journal_file(&self.path, &file)?;
        *seconds = Some(next);
        Ok(())
    }
}
