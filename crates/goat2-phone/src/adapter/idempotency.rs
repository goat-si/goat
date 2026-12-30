//! Bounded ledger rejects changed payloads (`operation_id_conflict`) and leaves
//! `ActionEffect::NotSent` IDs reusable.

use std::collections::{HashMap, VecDeque};

use serde_json::json;

use crate::protocol::{ActionEffect, CommandReceipt, CommandVerdict, PhoneCommand, sha256_hex};

/// Maximum idempotency entries retained in memory per adapter instance.
const MAX_IDEMPOTENCY_ENTRIES: usize = 1024;

/// Prefix the caller length in `"{caller.len()}:{caller}|{op_id}"` so embedded separators cannot
/// change the split.
pub fn idempotency_key(caller: &str, op_id: &str) -> String {
    format!("{}:{caller}|{op_id}", caller.len())
}

/// Computes a deterministic SHA-256 payload fingerprint for `(device_id, command)`.
pub fn command_payload_fingerprint(device_id: &str, command: &PhoneCommand) -> String {
    let payload = serde_json::to_vec(&json!({
        "deviceId": device_id,
        "command": command,
    }))
    .unwrap_or_default();
    sha256_hex(&payload)
}

#[derive(Debug, Clone)]
struct LedgerEntry {
    fingerprint: String,
    receipt: CommandReceipt,
}

#[derive(Debug, Clone)]
pub(crate) enum IdempotencyLookup {
    Miss,
    Replay(CommandReceipt),
    Conflict,
}

/// Bounded FIFO idempotency ledger for mutating phone commands.
#[derive(Debug, Default)]
pub(crate) struct IdempotencyLedger {
    entries: HashMap<String, LedgerEntry>,
    order: VecDeque<String>,
}

impl IdempotencyLedger {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn lookup(&self, caller: &str, op_id: &str, fingerprint: &str) -> IdempotencyLookup {
        let key = idempotency_key(caller, op_id);
        match self.entries.get(&key) {
            None => IdempotencyLookup::Miss,
            Some(entry) if entry.fingerprint == fingerprint => {
                let mut replayed = entry.receipt.clone();
                if let Some(obj) = replayed.detail.as_object_mut() {
                    obj.insert("idempotentReplay".to_owned(), json!(true));
                }
                IdempotencyLookup::Replay(replayed)
            }
            Some(_) => IdempotencyLookup::Conflict,
        }
    }

    /// Record only started or completed actions. `NotSent` keeps the operation ID reusable.
    pub(crate) fn record_if_consumed(
        &mut self,
        caller: &str,
        op_id: &str,
        fingerprint: String,
        receipt: &CommandReceipt,
    ) {
        if receipt.effect == ActionEffect::NotSent {
            return;
        }
        let key = idempotency_key(caller, op_id);
        if !self.entries.contains_key(&key) {
            while self.order.len() >= MAX_IDEMPOTENCY_ENTRIES {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                }
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(
            key,
            LedgerEntry {
                fingerprint,
                receipt: receipt.clone(),
            },
        );
    }
}

/// Builds the canonical `operation_id_conflict` refusal receipt (`Effect::NotSent`).
pub(crate) fn operation_id_conflict_receipt(method: &str) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some("operation_id_conflict".to_owned()),
        nothing_sent: true,
        detail: json!({
            "method": method,
            "reason": "operationId was already used with a different command payload",
        }),
    }
}
