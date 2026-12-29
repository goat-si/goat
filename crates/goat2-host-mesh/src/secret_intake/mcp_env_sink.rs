//! Scoped storage sink for `Sink::McpEnvSecret` bound secret envelopes (UCP P2 PR-9).
//!
//! Connects `SecretIntake` v2 bound answers to spawn-time MCP stdio environment injection:
//! - Each bound secret gets its own unique per-offer scope (`mcp-env:<server>:<env_key>:<offer_id>`)
//!   so revoking one device never blocks unrelated secrets.
//! - `Durability::Keep` values are persisted in owner-only `SecretStore` alongside
//!   `(source_device, source_node)` so a lost burn ledger cannot resurrect revoked values after 25h.
//! - `Durability::Once` and `Durability::Run` values live strictly in memory (`Zeroizing`), never
//!   written to disk; `Once` is deleted on first spawn and calls `bound_value_removed`.
//! - Re-checks `config_revision` inside the commit lock before persisting.
//! - Wipes plaintext buffers immediately on drop and never exposes values in `Debug` or errors.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use goat2_contracts::SecretEnvelopeReceipt;
use goat2_host_secrets::mcp_env_ref::{
    McpEnvSecretError, McpEnvSecretResolver, McpEnvSpawnContext, McpSpawnCaller,
};
use goat2_host_secrets::requests::ZeroizingString;
use goat2_host_secrets::store::SecretStore;
use goat2_pen_proto::secret_seal::v2::{AllowedCallers, Binding, Durability, Sink};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::bound::{BoundSender, BoundSubmission, Commit};
use super::{Ingress, SecretIntake};

const MCP_BOUND_STORE_PREFIX: &str = "mcp_bound_env_";

/// Per-offer scope for a bound MCP environment secret.
pub fn mcp_env_scope(server_id: &str, env_key: &str, offer_id: &str) -> String {
    format!("mcp-env:{server_id}:{env_key}:{offer_id}")
}

/// Deterministic opaque `secretRef` token referencing a bound MCP environment secret.
/// Never carries secret bytes.
pub fn mcp_bound_secret_ref(offer_id: &str) -> String {
    let digest = Sha256::digest(offer_id.as_bytes());
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("mcp-bound:{hex}")
}

fn store_key_for_ref(secret_ref: &str) -> Option<String> {
    let hex = secret_ref.strip_prefix("mcp-bound:")?;
    if hex.len() != 32 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    Some(format!("{MCP_BOUND_STORE_PREFIX}{hex}"))
}

#[derive(Clone, Serialize, Deserialize)]
struct BoundRecord {
    offer_id: String,
    scope: String,
    server_id: String,
    env_key: String,
    executable_sha256: [u8; 32],
    argv_sha256: [u8; 32],
    config_revision: u64,
    durability: StoredDurability,
    allowed_callers: StoredCallers,
    source_device: String,
    source_node: Option<String>,
    run_id: Option<String>,
    value: String,
}

impl Drop for BoundRecord {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.value);
    }
}

impl std::fmt::Debug for BoundRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundRecord")
            .field("offer_id", &self.offer_id)
            .field("server_id", &self.server_id)
            .field("durability", &self.durability)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredDurability {
    Once,
    Run,
    Keep,
}

impl From<Durability> for StoredDurability {
    fn from(d: Durability) -> Self {
        match d {
            Durability::Once => Self::Once,
            Durability::Run => Self::Run,
            Durability::Keep => Self::Keep,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StoredCallers {
    PersonStarted,
    NamedBots { bot_ids: Vec<String> },
}

impl From<&AllowedCallers> for StoredCallers {
    fn from(c: &AllowedCallers) -> Self {
        match c {
            AllowedCallers::PersonStarted => Self::PersonStarted,
            AllowedCallers::NamedBots(bots) => Self::NamedBots {
                bot_ids: bots.clone(),
            },
        }
    }
}

impl StoredCallers {
    fn allows(&self, caller: &McpSpawnCaller) -> bool {
        match (self, caller) {
            (Self::PersonStarted, McpSpawnCaller::PersonStarted) => true,
            (Self::NamedBots { bot_ids }, McpSpawnCaller::Bot(bot_id)) => {
                bot_ids.iter().any(|allowed| allowed == bot_id)
            }
            _ => false,
        }
    }
}

/// Concrete sink for `Sink::McpEnvSecret` bound envelopes.
pub struct McpEnvBoundSink {
    intake: Arc<SecretIntake>,
    store: Arc<dyn SecretStore>,
    /// Serializes commits, reads, revocations, and deletions on ephemeral and kept records
    /// (`SecretIntake::bound_value_removed` runs only after deletion succeeds).
    ephemeral: Mutex<HashMap<String, BoundRecord>>,
}

impl std::fmt::Debug for McpEnvBoundSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpEnvBoundSink")
            .field("store_dir", &self.store.directory())
            .finish_non_exhaustive()
    }
}

impl McpEnvBoundSink {
    pub fn new(intake: Arc<SecretIntake>, store: Arc<dyn SecretStore>) -> Self {
        Self {
            intake,
            store,
            ephemeral: Mutex::new(HashMap::new()),
        }
    }

    /// Commits a verified v2 `Sink::McpEnvSecret` envelope through `SecretIntake::submit_bound`,
    /// re-checking `current_config_revision()` inside the store lock right before committing.
    /// Returns `(receipt, Some(secret_ref))` on `SecretEnvelopeReceipt::Accepted`.
    pub fn commit_envelope(
        &self,
        submission: &BoundSubmission<'_>,
        sender: &BoundSender<'_>,
        now_ms: i64,
        run_id: Option<String>,
        current_config_revision: impl FnOnce() -> Option<u64>,
    ) -> (SecretEnvelopeReceipt, Option<String>) {
        let (source_device, source_node) = match sender.ingress {
            Ingress::PairedDevice { id, .. } => (id.to_owned(), None),
            Ingress::Peer {
                node_id, device_id, ..
            } => (device_id.to_owned(), Some(node_id.to_owned())),
        };
        let mut committed_ref: Option<String> = None;
        let receipt = self
            .intake
            .submit_bound(submission, sender, now_ms, |bound| {
                let Binding {
                    offer_id,
                    sink,
                    config_revision,
                    durability,
                    allowed_callers,
                    ..
                } = bound.binding;
                let Sink::McpEnvSecret {
                    server_id,
                    env_key,
                    executable_sha256,
                    argv_sha256,
                } = sink
                else {
                    return Commit::Refused;
                };
                let Ok(text) = std::str::from_utf8(bound.value) else {
                    return Commit::Refused;
                };
                if text.is_empty() || text.contains('\0') {
                    return Commit::Refused;
                }
                // Durability::Run requires a concrete non-empty run_id so it can never match
                // arbitrary spawns with run_id == None.
                let bound_run_id = if *durability == Durability::Run {
                    let Some(id) = run_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    else {
                        return Commit::Refused;
                    };
                    Some(id.to_owned())
                } else {
                    None
                };
                let secret_ref = mcp_bound_secret_ref(offer_id);
                let Some(store_key) = store_key_for_ref(&secret_ref) else {
                    return Commit::Refused;
                };
                let scope = mcp_env_scope(server_id, env_key, offer_id);
                if scope != submission.scope {
                    return Commit::Refused;
                }
                let mut ephemeral = self.ephemeral.lock().unwrap_or_else(|p| p.into_inner());
                // Re-check config revision right before persisting so concurrent edits fail closed.
                if current_config_revision() != Some(*config_revision) {
                    return Commit::Refused;
                }
                let record = BoundRecord {
                    offer_id: offer_id.clone(),
                    scope,
                    server_id: server_id.clone(),
                    env_key: env_key.clone(),
                    executable_sha256: *executable_sha256,
                    argv_sha256: *argv_sha256,
                    config_revision: *config_revision,
                    durability: (*durability).into(),
                    allowed_callers: StoredCallers::from(allowed_callers),
                    source_device: source_device.clone(),
                    source_node: source_node.clone(),
                    run_id: bound_run_id,
                    value: text.to_owned(),
                };
                match record.durability {
                    StoredDurability::Keep => {
                        let Ok(mut encoded) = serde_json::to_vec(&record) else {
                            return Commit::Refused;
                        };
                        let res = self.store.set(&store_key, &encoded);
                        zeroize::Zeroize::zeroize(&mut encoded);
                        if res.is_err() {
                            return Commit::Unknown;
                        }
                        ephemeral.remove(&secret_ref);
                    }
                    StoredDurability::Once | StoredDurability::Run => {
                        let _ = self.store.remove(&store_key);
                        ephemeral.insert(secret_ref.clone(), record);
                    }
                }
                committed_ref = Some(secret_ref);
                Commit::Stored
            });
        if receipt == SecretEnvelopeReceipt::Accepted {
            (receipt, committed_ref)
        } else {
            (receipt, None)
        }
    }

    /// Deletes a stored bound secret (memory or disk) and notifies `SecretIntake::bound_value_removed`
    /// ONLY if deletion actually succeeded.
    pub fn delete_secret_ref(&self, secret_ref: &str, now_ms: i64) -> bool {
        let mut ephemeral = self.ephemeral.lock().unwrap_or_else(|p| p.into_inner());
        let removed_ephemeral = ephemeral.remove(secret_ref);
        let mut offer_id = removed_ephemeral.as_ref().map(|rec| rec.offer_id.clone());
        let mut removed_ok = removed_ephemeral.is_some();
        if let Some(store_key) = store_key_for_ref(secret_ref) {
            if offer_id.is_none()
                && let Ok(Some(mut bytes)) = self.store.get(&store_key)
            {
                if let Ok(rec) = serde_json::from_slice::<BoundRecord>(&bytes) {
                    offer_id = Some(rec.offer_id.clone());
                }
                zeroize::Zeroize::zeroize(&mut bytes);
            }
            removed_ok = self.store.remove(&store_key).is_ok();
        }
        drop(ephemeral);
        if removed_ok && let Some(offer_id) = offer_id {
            let _ = self.intake.bound_value_removed(&offer_id, now_ms);
            true
        } else {
            false
        }
    }

    /// Sweeps all ephemeral and persisted bound records whose source is confirmed revoked,
    /// deleting their stored values and unblocking their scopes only after deletion succeeds.
    pub fn purge_revoked(&self, now_ms: i64) -> usize {
        let mut unblocked_offers: Vec<String> = Vec::new();
        {
            let mut ephemeral = self.ephemeral.lock().unwrap_or_else(|p| p.into_inner());
            let revoked_ephemeral: Vec<String> = ephemeral
                .iter()
                .filter(|(_, rec)| {
                    self.intake
                        .is_source_confirmed_revoked(&rec.source_device, rec.source_node.as_deref())
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in revoked_ephemeral {
                if let Some(rec) = ephemeral.remove(&key) {
                    unblocked_offers.push(rec.offer_id.clone());
                }
            }
            if let Ok(names) = self.store.names() {
                for store_key in names {
                    if !store_key.starts_with(MCP_BOUND_STORE_PREFIX) {
                        continue;
                    }
                    let Ok(Some(mut bytes)) = self.store.get(&store_key) else {
                        continue;
                    };
                    let parsed = serde_json::from_slice::<BoundRecord>(&bytes);
                    zeroize::Zeroize::zeroize(&mut bytes);
                    let Ok(rec) = parsed else {
                        continue;
                    };
                    if self
                        .intake
                        .is_source_confirmed_revoked(&rec.source_device, rec.source_node.as_deref())
                        && self.store.remove(&store_key).is_ok()
                    {
                        unblocked_offers.push(rec.offer_id.clone());
                    }
                }
            }
        }
        let count = unblocked_offers.len();
        for offer_id in unblocked_offers {
            let _ = self.intake.bound_value_removed(&offer_id, now_ms);
        }
        count
    }

    /// Purges all `Durability::Run` secrets associated with `run_id` when that run ends.
    pub fn purge_run(&self, run_id: &str, now_ms: i64) {
        let removed_offers: Vec<String> = {
            let mut ephemeral = self.ephemeral.lock().unwrap_or_else(|p| p.into_inner());
            let keys: Vec<String> = ephemeral
                .iter()
                .filter(|(_, rec)| {
                    rec.durability == StoredDurability::Run && rec.run_id.as_deref() == Some(run_id)
                })
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter()
                .filter_map(|k| ephemeral.remove(&k).map(|rec| rec.offer_id.clone()))
                .collect()
        };
        for offer_id in removed_offers {
            let _ = self.intake.bound_value_removed(&offer_id, now_ms);
        }
    }

    fn load_record(
        &self,
        ephemeral: &HashMap<String, BoundRecord>,
        secret_ref: &str,
    ) -> Result<Option<(BoundRecord, bool)>, McpEnvSecretError> {
        if let Some(rec) = ephemeral.get(secret_ref) {
            return Ok(Some((rec.clone(), true)));
        }
        let Some(store_key) = store_key_for_ref(secret_ref) else {
            return Ok(None);
        };
        let Some(mut bytes) = self
            .store
            .get(&store_key)
            .map_err(|_| McpEnvSecretError::StoreUnavailable)?
        else {
            return Ok(None);
        };
        let parsed = serde_json::from_slice::<BoundRecord>(&bytes);
        zeroize::Zeroize::zeroize(&mut bytes);
        match parsed {
            Ok(rec) => Ok(Some((rec, false))),
            Err(_) => Err(McpEnvSecretError::StoreUnavailable),
        }
    }
}

impl McpEnvSecretResolver for McpEnvBoundSink {
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }

    fn is_secret_ref_available(&self, secret_ref: &str, now_ms: i64) -> bool {
        let ephemeral = self.ephemeral.lock().unwrap_or_else(|p| p.into_inner());
        let Ok(Some((record, _))) = self.load_record(&ephemeral, secret_ref) else {
            return false;
        };
        self.intake.check_scope(&record.scope, now_ms).is_ok()
            && self
                .intake
                .is_source_trusted(&record.source_device, record.source_node.as_deref())
    }

    fn is_secret_ref_active_for_caller(
        &self,
        secret_ref: &str,
        ctx: &McpEnvSpawnContext,
        now_ms: i64,
    ) -> Result<(), McpEnvSecretError> {
        let mut ephemeral = self.ephemeral.lock().unwrap_or_else(|p| p.into_inner());
        let Some((record, is_ephemeral)) = self.load_record(&ephemeral, secret_ref)? else {
            return Err(McpEnvSecretError::Missing);
        };
        let scope_ok = self.intake.check_scope(&record.scope, now_ms).is_ok();
        let source_ok = self
            .intake
            .is_source_trusted(&record.source_device, record.source_node.as_deref());
        if !scope_ok || !source_ok {
            if self
                .intake
                .is_source_confirmed_revoked(&record.source_device, record.source_node.as_deref())
            {
                let deleted = if is_ephemeral {
                    ephemeral.remove(secret_ref).is_some()
                } else if let Some(store_key) = store_key_for_ref(secret_ref) {
                    self.store.remove(&store_key).is_ok()
                } else {
                    false
                };
                let offer_id = record.offer_id.clone();
                drop(ephemeral);
                if deleted {
                    let _ = self.intake.bound_value_removed(&offer_id, now_ms);
                }
            }
            return Err(McpEnvSecretError::Revoked);
        }
        if record.server_id != ctx.server_id || record.env_key != ctx.env_key {
            return Err(McpEnvSecretError::SinkMismatch);
        }
        if !record.allowed_callers.allows(&ctx.caller) {
            return Err(McpEnvSecretError::CallerNotAllowed);
        }
        if record.config_revision != ctx.config_revision {
            return Err(McpEnvSecretError::ConfigRevisionMismatch);
        }
        if record.executable_sha256 != ctx.executable_sha256
            || record.argv_sha256 != ctx.argv_sha256
        {
            return Err(McpEnvSecretError::BinaryOrArgvMismatch);
        }
        if record.durability == StoredDurability::Run && record.run_id != ctx.run_id {
            return Err(McpEnvSecretError::RunMismatch);
        }
        Ok(())
    }

    fn resolve_env_secret(
        &self,
        secret_ref: &str,
        ctx: &McpEnvSpawnContext,
        now_ms: i64,
    ) -> Result<ZeroizingString, McpEnvSecretError> {
        let mut ephemeral = self.ephemeral.lock().unwrap_or_else(|p| p.into_inner());
        let Some((record, is_ephemeral)) = self.load_record(&ephemeral, secret_ref)? else {
            return Err(McpEnvSecretError::Missing);
        };

        // 1. Check SecretIntake revocation scope AND persisted source trust (closes over-25h lost ledger).
        let scope_ok = self.intake.check_scope(&record.scope, now_ms).is_ok();
        let source_ok = self
            .intake
            .is_source_trusted(&record.source_device, record.source_node.as_deref());
        if !scope_ok || !source_ok {
            // Only delete & unblock when revocation is confirmed AND deletion succeeds (never
            // delete a valid kept value merely because initial boot comparison hasn't run yet).
            if self
                .intake
                .is_source_confirmed_revoked(&record.source_device, record.source_node.as_deref())
            {
                let deleted = if is_ephemeral {
                    ephemeral.remove(secret_ref).is_some()
                } else if let Some(store_key) = store_key_for_ref(secret_ref) {
                    self.store.remove(&store_key).is_ok()
                } else {
                    false
                };
                let offer_id = record.offer_id.clone();
                drop(ephemeral);
                if deleted {
                    let _ = self.intake.bound_value_removed(&offer_id, now_ms);
                }
            }
            return Err(McpEnvSecretError::Revoked);
        }

        // 2. Verify sink identity (server_id, env_key).
        if record.server_id != ctx.server_id || record.env_key != ctx.env_key {
            return Err(McpEnvSecretError::SinkMismatch);
        }

        // 3. Verify caller authorization.
        if !record.allowed_callers.allows(&ctx.caller) {
            return Err(McpEnvSecretError::CallerNotAllowed);
        }

        // 4. Verify config revision and executable/argv SHA-256 digests.
        if record.config_revision != ctx.config_revision {
            return Err(McpEnvSecretError::ConfigRevisionMismatch);
        }
        if record.executable_sha256 != ctx.executable_sha256
            || record.argv_sha256 != ctx.argv_sha256
        {
            return Err(McpEnvSecretError::BinaryOrArgvMismatch);
        }

        // 5. Enforce durability semantics.
        if record.durability == StoredDurability::Run && record.run_id != ctx.run_id {
            return Err(McpEnvSecretError::RunMismatch);
        }
        let secret = ZeroizingString::new(record.value.clone());
        if record.durability == StoredDurability::Once {
            ephemeral.remove(secret_ref);
            let offer_id = record.offer_id.clone();
            drop(ephemeral);
            let _ = self.intake.bound_value_removed(&offer_id, now_ms);
        }
        Ok(secret)
    }

    fn on_secret_ref_removed(&self, secret_ref: &str, now_ms: i64) {
        self.delete_secret_ref(secret_ref, now_ms);
    }
}

#[cfg(test)]
#[path = "mcp_env_sink_tests.rs"]
mod tests;
