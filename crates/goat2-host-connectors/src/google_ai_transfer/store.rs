//! Durable consent and paid-key records: connector-google-ai-transfer.json in the host data folder.
//! Digests only, never a key, token or email.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::WORKSPACE_CONNECTORS;
use crate::tool_policy::{ToolPolicyError, atomic_write, read_json};

const FILE: &str = "connector-google-ai-transfer.json";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TransferStoreError {
    #[error("invalid field: {0}")]
    InvalidField(&'static str),
    #[error("the transfer records could not be read or saved")]
    Unavailable,
}

impl From<ToolPolicyError> for TransferStoreError {
    fn from(_: ToolPolicyError) -> Self {
        Self::Unavailable
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConsentRecord {
    connector_id: String,
    provider_instance_id: String,
    fingerprint: String,
    recorded_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaidKeyRecord {
    provider_instance_id: String,
    /// Keyed digest over the exact key, the instance and the account.
    key_digest: String,
    recorded_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Records {
    #[serde(default)]
    consents: Vec<ConsentRecord>,
    #[serde(default)]
    paid_keys: Vec<PaidKeyRecord>,
    /// Deleted chats, and artifacts they left, with the connectors whose data they held.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    left_behind: BTreeMap<String, BTreeSet<String>>,
}

pub struct TransferConsentStore {
    path: PathBuf,
    state: Mutex<Records>,
    changes: AtomicU64,
    /// The arrivals written to a chat's log since the host started: chat, source and connector.
    noted: Mutex<BTreeSet<(String, String, String)>>,
}

impl TransferConsentStore {
    pub fn open(data_dir: &Path) -> Result<Self, TransferStoreError> {
        let path = data_dir.join(FILE);
        let state = Mutex::new(read_json(&path)?);
        let changes = AtomicU64::new(0);
        Ok(Self {
            path,
            state,
            changes,
            noted: Mutex::default(),
        })
    }

    /// Counts saved answers and chats that got new data, for whoever checked before and has to look
    /// again.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    pub fn note_change(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
    }

    /// Whether the log of `chat` says already that data of this connector came in, from each of these
    /// chats or, without any, by its own tool.
    pub fn has_noted(&self, chat: &str, connector: &str, from: &[&str]) -> bool {
        let noted = self.noted.lock().unwrap_or_else(|e| e.into_inner());
        let has = |source: &str| {
            noted.contains(&(chat.to_owned(), source.to_owned(), connector.to_owned()))
        };
        has("") || (!from.is_empty() && from.iter().all(|source| has(source)))
    }

    /// Remembers a line that was written. What `chat` passed on before is not the same any more, so the
    /// next time it is written again.
    pub fn set_noted(&self, chat: &str, connectors: &BTreeSet<String>, from: &[&str]) {
        let mut noted = self.noted.lock().unwrap_or_else(|e| e.into_inner());
        noted.retain(|(_, source, _)| source != chat);
        for source in if from.is_empty() { &[""] } else { from } {
            let written = connectors
                .iter()
                .map(|connector| (chat.to_owned(), (*source).to_owned(), connector.clone()));
            noted.extend(written);
        }
    }

    pub fn has_consent(&self, connector_id: &str, fingerprint: &str) -> bool {
        !fingerprint.is_empty()
            && self
                .lock()
                .consents
                .iter()
                .any(|c| c.connector_id == connector_id && c.fingerprint == fingerprint)
    }

    /// Records or withdraws consent. One record is kept per connector and provider instance, so
    /// consent for another account or plan replaces the earlier one.
    pub fn set_consent(
        &self,
        connector_id: &str,
        provider_instance_id: &str,
        fingerprint: &str,
        consented: bool,
        now_ms: i64,
    ) -> Result<(), TransferStoreError> {
        if !WORKSPACE_CONNECTORS.contains(&connector_id) {
            return Err(TransferStoreError::InvalidField("connectorId"));
        }
        required(provider_instance_id, "providerInstanceId")?;
        required(fingerprint, "fingerprint")?;
        self.update(|records| {
            records.consents.retain(|c| {
                c.connector_id != connector_id || c.provider_instance_id != provider_instance_id
            });
            if consented {
                records.consents.push(ConsentRecord {
                    connector_id: connector_id.to_owned(),
                    provider_instance_id: provider_instance_id.to_owned(),
                    fingerprint: fingerprint.to_owned(),
                    recorded_at_ms: now_ms,
                });
            }
        })
    }

    /// Whether a person agreed for this connector and provider, but for another account, plan or key.
    pub fn has_stale_consent(
        &self,
        connector_id: &str,
        provider_instance_id: &str,
        fingerprint: &str,
    ) -> bool {
        self.lock().consents.iter().any(|c| {
            c.connector_id == connector_id
                && c.provider_instance_id == provider_instance_id
                && c.fingerprint != fingerprint
        })
    }

    /// Forgets every consent for these connectors, so connecting them again asks again.
    pub fn forget_consents(&self, connectors: &BTreeSet<String>) -> Result<(), TransferStoreError> {
        if !self
            .lock()
            .consents
            .iter()
            .any(|c| connectors.contains(&c.connector_id))
        {
            return Ok(());
        }
        self.update(|records| {
            records
                .consents
                .retain(|c| !connectors.contains(&c.connector_id));
        })
    }

    pub fn is_paid_key(&self, provider_instance_id: &str, key_digest: &str) -> bool {
        !key_digest.is_empty()
            && self.lock().paid_keys.iter().any(|k| {
                k.provider_instance_id == provider_instance_id && k.key_digest == key_digest
            })
    }

    /// Records or clears the paid attestation of an instance's current key. A cleared one takes the
    /// consents given under it along, so a later attestation does not bring them back.
    pub fn set_paid_key(
        &self,
        provider_instance_id: &str,
        key_digest: &str,
        attested: bool,
        now_ms: i64,
    ) -> Result<(), TransferStoreError> {
        required(provider_instance_id, "providerInstanceId")?;
        required(key_digest, "fingerprint")?;
        self.update(|records| {
            records
                .paid_keys
                .retain(|k| k.provider_instance_id != provider_instance_id);
            if attested {
                records.paid_keys.push(PaidKeyRecord {
                    provider_instance_id: provider_instance_id.to_owned(),
                    key_digest: key_digest.to_owned(),
                    recorded_at_ms: now_ms,
                });
            } else {
                records
                    .consents
                    .retain(|c| c.provider_instance_id != provider_instance_id);
            }
        })
    }

    /// Keeps what a chat held once the chat itself is gone. Its board posts and artifacts stay readable
    /// and name it, or name an artifact without a chat, by `id`.
    pub fn note_left_behind(
        &self,
        id: &str,
        connectors: &BTreeSet<String>,
    ) -> Result<(), TransferStoreError> {
        required(id, "id")?;
        if connectors.is_subset(&self.left_behind(id)) {
            return Ok(());
        }
        self.update(|records| {
            let held = records.left_behind.entry(id.to_owned()).or_default();
            held.extend(connectors.iter().cloned());
        })
    }

    /// What a deleted chat or an artifact it left holds. Empty for any other id.
    pub fn left_behind(&self, id: &str) -> BTreeSet<String> {
        self.lock().left_behind.get(id).cloned().unwrap_or_default()
    }

    /// Saves first; memory changes only when the file did.
    fn update(&self, change: impl FnOnce(&mut Records)) -> Result<(), TransferStoreError> {
        let mut state = self.lock();
        let mut next = state.clone();
        change(&mut next);
        atomic_write(&self.path, &next)?;
        *state = next;
        self.note_change();
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Records> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn required(value: &str, field: &'static str) -> Result<(), TransferStoreError> {
    if value.trim().is_empty() {
        return Err(TransferStoreError::InvalidField(field));
    }
    Ok(())
}
