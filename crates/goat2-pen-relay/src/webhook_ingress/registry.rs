//! The relay's public webhook registration table: one [`Registration`] per opaque token, fenced by a monotonic
//! `hub_epoch`, the account's hosted-webhook entitlement and the Hub nodes' Ed25519 keys.
//!
//! - A registration replaces the one held for its webhook only with a strictly higher epoch, for the same account
//!   and the same Hub node, and never while the binding is in the ingress hold (a token rotation is a new
//!   registration at a higher epoch: the old token stops resolving at once). Moving a webhook to another node only
//!   goes through the signed lease-revoke and bind-update path below.
//! - An Auto-Hub move goes `Active` -> `Migrating` (the old Hub's signed lease-revoked proof, or the relay's own
//!   expired-epoch fence when the old Hub is gone) -> `Active` at `old + 1` on the new node (a bind update signed by
//!   the new node). The edge answers `503` + `Retry-After` while `Migrating`.
//! - [`RegistrationTable::binding`] is what a new Hub's boot recovery asks before it promotes or rolls back a
//!   quarantined transfer.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};

use super::wire::{BindUpdate, LeaseRevoked, Registration};

/// Whether an account may host webhooks on this relay (the entitlement check P3-C's policy answers).
pub trait WebhookEntitlements: Send + Sync {
    fn hosted_webhooks_allowed(&self, account_id: &str) -> bool;
}

/// The Ed25519 public key of a Hub node, by node id (from the node's verified identity).
pub trait NodeKeys: Send + Sync {
    fn ed25519_public(&self, node_id: &str) -> Option<[u8; 32]>;
}

/// Ingress state of one binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingState {
    Active,
    /// Ingress hold during an Auto-Hub move.
    Migrating,
}

/// What [`RegistrationTable::binding`] reports for one webhook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingView {
    pub hub_epoch: u64,
    pub hub_node_id: String,
    pub state: BindingState,
}

/// Why a registration change was refused. Value-free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterError {
    Invalid(&'static str),
    NotEntitled,
    StaleEpoch,
    TokenInUse,
    UnknownWebhook,
    BadSignature,
    NotMigrating,
    WrongNode,
    WrongAccount,
    Migrating,
}

#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub(super) registration: Registration,
    pub(super) state: BindingState,
}

#[derive(Default)]
struct Table {
    by_token: HashMap<String, Arc<Entry>>,
    token_of: HashMap<String, String>,
}

/// The registration table. Cheap to clone; every clone sees the same table.
#[derive(Clone, Default)]
pub struct RegistrationTable {
    inner: Arc<RwLock<Table>>,
}

fn verify(keys: &dyn NodeKeys, node_id: &str, msg: &[u8], sig: &str) -> Result<(), RegisterError> {
    let key = keys
        .ed25519_public(node_id)
        .ok_or(RegisterError::BadSignature)?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| RegisterError::BadSignature)?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(sig)
        .map_err(|_| RegisterError::BadSignature)?;
    let sig = Signature::from_slice(&raw).map_err(|_| RegisterError::BadSignature)?;
    key.verify_strict(msg, &sig)
        .map_err(|_| RegisterError::BadSignature)
}

impl RegistrationTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add or replace the registration of `registration.webhook_id`. The new epoch must be higher than the one
    /// held for that webhook, the account entitled, and the token not used by another webhook.
    pub fn register(
        &self,
        registration: Registration,
        entitlements: &dyn WebhookEntitlements,
    ) -> Result<(), RegisterError> {
        registration.validate().map_err(RegisterError::Invalid)?;
        if !entitlements.hosted_webhooks_allowed(&registration.account_id) {
            return Err(RegisterError::NotEntitled);
        }
        let mut table = self.inner.write().unwrap_or_else(|p| p.into_inner());
        if let Some(other) = table.by_token.get(&registration.opaque_token)
            && other.registration.webhook_id != registration.webhook_id
        {
            return Err(RegisterError::TokenInUse);
        }
        if let Some(old_token) = table.token_of.get(&registration.webhook_id).cloned() {
            if let Some(held) = table.by_token.get(&old_token) {
                if held.registration.account_id != registration.account_id {
                    return Err(RegisterError::WrongAccount);
                }
                if held.registration.hub_node_id != registration.hub_node_id {
                    return Err(RegisterError::WrongNode);
                }
                if held.state == BindingState::Migrating {
                    return Err(RegisterError::Migrating);
                }
                if registration.hub_epoch <= held.registration.hub_epoch {
                    return Err(RegisterError::StaleEpoch);
                }
            }
            table.by_token.remove(&old_token);
        }
        table.token_of.insert(
            registration.webhook_id.clone(),
            registration.opaque_token.clone(),
        );
        table.by_token.insert(
            registration.opaque_token.clone(),
            Arc::new(Entry {
                registration,
                state: BindingState::Active,
            }),
        );
        Ok(())
    }

    /// Drop a webhook's registration (its token stops resolving).
    pub fn remove(&self, webhook_id: &str) -> bool {
        let mut table = self.inner.write().unwrap_or_else(|p| p.into_inner());
        match table.token_of.remove(webhook_id) {
            Some(token) => table.by_token.remove(&token).is_some(),
            None => false,
        }
    }

    pub(super) fn lookup(&self, token: &str) -> Option<Arc<Entry>> {
        let table = self.inner.read().unwrap_or_else(|p| p.into_inner());
        table.by_token.get(token).cloned()
    }

    /// The binding a webhook has now: what boot recovery of a quarantined transfer asks first.
    pub fn binding(&self, webhook_id: &str) -> Option<BindingView> {
        let table = self.inner.read().unwrap_or_else(|p| p.into_inner());
        let entry = table.by_token.get(table.token_of.get(webhook_id)?)?;
        Some(BindingView {
            hub_epoch: entry.registration.hub_epoch,
            hub_node_id: entry.registration.hub_node_id.clone(),
            state: entry.state,
        })
    }

    fn update(
        &self,
        webhook_id: &str,
        f: impl FnOnce(&Entry) -> Result<Entry, RegisterError>,
    ) -> Result<(), RegisterError> {
        let mut table = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let token = table
            .token_of
            .get(webhook_id)
            .cloned()
            .ok_or(RegisterError::UnknownWebhook)?;
        let entry = table
            .by_token
            .get(&token)
            .cloned()
            .ok_or(RegisterError::UnknownWebhook)?;
        let next = f(&entry)?;
        table.by_token.insert(token, Arc::new(next));
        Ok(())
    }

    /// Step 1 of a move: the old Hub's signed lease-revoked proof for the epoch it holds puts the binding into
    /// the ingress hold.
    pub fn revoke_lease(
        &self,
        webhook_id: &str,
        proof: &LeaseRevoked,
        keys: &dyn NodeKeys,
    ) -> Result<(), RegisterError> {
        self.update(webhook_id, |entry| {
            let reg = &entry.registration;
            if proof.node_id != reg.hub_node_id {
                return Err(RegisterError::WrongNode);
            }
            if proof.hub_epoch != reg.hub_epoch {
                return Err(RegisterError::StaleEpoch);
            }
            verify(keys, &proof.node_id, &proof.signing_bytes(), &proof.sig)?;
            Ok(Entry {
                registration: reg.clone(),
                state: BindingState::Migrating,
            })
        })
    }

    /// The relay's own fence when the old Hub is gone and cannot sign: the epoch it held is expired and the
    /// binding holds ingress until a new Hub binds at a higher epoch. Who may call this (lease TTL, owner
    /// action) is the relay policy's decision.
    pub fn fence_expired_epoch(&self, webhook_id: &str, epoch: u64) -> Result<(), RegisterError> {
        self.update(webhook_id, |entry| {
            if entry.registration.hub_epoch != epoch {
                return Err(RegisterError::StaleEpoch);
            }
            Ok(Entry {
                registration: entry.registration.clone(),
                state: BindingState::Migrating,
            })
        })
    }

    /// Step 3 of a move: a bind update signed by the new Hub at exactly `held + 1` re-activates the binding on
    /// that node. Only a binding in the ingress hold may move; a portable flag is required to move to another
    /// node (a pinned webhook only ever re-binds on its own node).
    pub fn apply_bind_update(
        &self,
        update: &BindUpdate,
        keys: &dyn NodeKeys,
    ) -> Result<(), RegisterError> {
        self.update(&update.webhook_id, |entry| {
            let reg = &entry.registration;
            if entry.state != BindingState::Migrating {
                return Err(RegisterError::NotMigrating);
            }
            if update.hub_epoch != reg.hub_epoch.saturating_add(1) {
                return Err(RegisterError::StaleEpoch);
            }
            if update.hub_node_id != reg.hub_node_id && !reg.portable {
                return Err(RegisterError::WrongNode);
            }
            verify(
                keys,
                &update.hub_node_id,
                &update.signing_bytes(),
                &update.sig,
            )?;
            let mut next = reg.clone();
            next.hub_epoch = update.hub_epoch;
            next.hub_node_id = update.hub_node_id.clone();
            Ok(Entry {
                registration: next,
                state: BindingState::Active,
            })
        })
    }
}
