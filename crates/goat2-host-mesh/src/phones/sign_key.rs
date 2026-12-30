//! LocalUiOnly Desktop confirmation for first-time approval `sign_pub` pinning on paired phones.

use std::sync::Arc;

use goat2_contracts::PhoneTrustLevel;

use super::Phones;
use super::types::{PendingSignKeyBind, SignKeyBindError, now_ms, random_id};

pub(super) const SIGN_KEY_BIND_TTL_MS: u64 = 5 * 60 * 1000;
pub(super) const MAX_PENDING_SIGN_KEY_BINDS: usize = 8;

impl Phones {
    /// Queues a LocalUiOnly Desktop confirmation to pin `sign_pub` on an existing owner phone
    /// (eliminating silent TOFU first-bind substitution). Never auto-binds silently.
    pub fn request_sign_key_bind(
        &self,
        phone_id: &str,
        noise_pub: &str,
        sign_pub: String,
    ) -> Result<PendingSignKeyBind, SignKeyBindError> {
        if goat2_mesh::pen::decode_key32(&sign_pub).is_none() {
            return Err(SignKeyBindError::InvalidKey);
        }
        let now = now_ms();
        let phone_name = {
            let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let phone = list
                .iter()
                .find(|p| {
                    p.id == phone_id
                        && p.noise_pub == noise_pub
                        && p.trust_level.known() == Some(PhoneTrustLevel::Owner)
                })
                .ok_or(SignKeyBindError::NotListed)?;
            if let Some(existing) = &phone.sign_pub {
                if existing != &sign_pub {
                    return Err(SignKeyBindError::AlreadyBound);
                }
                return Ok(PendingSignKeyBind {
                    bind_id: String::new(),
                    phone_id: phone.id.clone(),
                    phone_name: phone.name.clone(),
                    noise_pub: phone.noise_pub.clone(),
                    sign_pub,
                    pairing_gen: self.current_pairing_gen(),
                    created_at_ms: now,
                    expires_at_ms: now,
                });
            }
            phone.name.clone()
        };
        let pairing_gen = self.current_pairing_gen();
        let mut binds = self
            .sign_key_binds
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        binds.retain(|_, b| b.expires_at_ms > now);
        // Replace any prior pending bind for this same phone_id.
        binds.retain(|_, b| b.phone_id != phone_id);
        if binds.len() >= MAX_PENDING_SIGN_KEY_BINDS {
            let oldest = binds
                .iter()
                .min_by_key(|(_, b)| b.created_at_ms)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                binds.remove(&k);
            }
        }
        let entry = PendingSignKeyBind {
            bind_id: random_id(),
            phone_id: phone_id.to_owned(),
            phone_name,
            noise_pub: noise_pub.to_owned(),
            sign_pub,
            pairing_gen,
            created_at_ms: now,
            expires_at_ms: now.saturating_add(SIGN_KEY_BIND_TTL_MS),
        };
        binds.insert(entry.bind_id.clone(), entry.clone());
        drop(binds);
        self.notify_sign_key_binds_changed();
        Ok(entry)
    }

    /// Subscribe to changes in pending LocalUiOnly sign-key bind confirmations (`host_status` WS push).
    pub fn watch_sign_key_binds(&self) -> tokio::sync::watch::Receiver<u64> {
        self.sign_key_binds_watch.subscribe()
    }

    pub(super) fn notify_sign_key_binds_changed(&self) {
        self.sign_key_binds_watch
            .send_modify(|seq| *seq = seq.saturating_add(1));
    }

    /// Lists non-expired pending LocalUiOnly sign-key bind confirmations.
    pub fn pending_sign_key_binds(&self) -> Vec<PendingSignKeyBind> {
        let now = now_ms();
        let mut binds = self
            .sign_key_binds
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        binds.retain(|_, b| b.expires_at_ms > now);
        let mut out: Vec<_> = binds.values().cloned().collect();
        out.sort_by_key(|b| b.created_at_ms);
        out
    }

    /// LocalUiOnly Desktop approve/deny of a pending approval sign-key pin.
    /// Serialized under `self.change` against `remove` / re-pair, checks exact `(phone_id,
    /// noise_pub, pairing_gen)` and immutability, saves durably, and pushes `service.clients`.
    pub async fn answer_sign_key_bind(
        self: &Arc<Self>,
        bind_id: &str,
        accept: bool,
    ) -> Result<PendingSignKeyBind, SignKeyBindError> {
        let _change = self.change.lock().await;
        let now = now_ms();
        let pending = {
            let mut binds = self
                .sign_key_binds
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            binds.retain(|_, b| b.expires_at_ms > now);
            binds.remove(bind_id).ok_or(SignKeyBindError::NotFound)?
        };
        self.notify_sign_key_binds_changed();
        if !accept {
            return Ok(pending);
        }
        if self.current_pairing_gen() != pending.pairing_gen {
            return Err(SignKeyBindError::ExpiredOrChanged);
        }
        let previous = self.list.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut next = previous.clone();
        let Some(phone) = next.iter_mut().find(|p| {
            p.id == pending.phone_id
                && p.noise_pub == pending.noise_pub
                && p.trust_level.known() == Some(PhoneTrustLevel::Owner)
        }) else {
            return Err(SignKeyBindError::ExpiredOrChanged);
        };
        if let Some(existing) = &phone.sign_pub {
            if existing != &pending.sign_pub {
                return Err(SignKeyBindError::AlreadyBound);
            }
            return Ok(pending);
        }
        phone.sign_pub = Some(pending.sign_pub.clone());
        *self.list.lock().unwrap_or_else(|p| p.into_inner()) = next;
        if let Err(e) = self.save() {
            *self.list.lock().unwrap_or_else(|p| p.into_inner()) = previous;
            tracing::warn!(%e, "phone approval sign_pub could not be saved; rolled back");
            return Err(SignKeyBindError::NotSaved);
        }
        if !self.send().await {
            self.resend_later();
        }
        Ok(pending)
    }
}
