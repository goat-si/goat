//! Secrets a person typed into a message. The message carries only the ref, and the value waits in memory for one use in
//! that thread.

use super::*;

/// Before the thread in the scope of such a value.
pub(super) const MESSAGE_SCOPE: &str = "message:";
/// Scope prefix for one-use origin-bound refs minted from host Vault login fields (e.g.
/// `password`, `previous-password`, or custom labeled secondary secrets like PINs).
pub(super) const VAULT_FILL_SCOPE: &str = "vault-fill:";

/// What the message carries, and when it ends.
#[derive(Debug)]
pub struct HeldForMessage {
    pub secret_ref: SecretRef,
    pub expires_at: i64,
}

/// Why a secret of a message is not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HoldError {
    #[error("The secret is empty or too long.")]
    Value,
    #[error("That address is not a site a secret can be used on.")]
    Site,
    #[error("A sign-in password needs at least 4 characters.")]
    TooShort,
    #[error("This thread cannot take a secret on this host.")]
    Thread,
    #[error("Another secret was sent under the same clientRequestId.")]
    Conflict,
    #[error(
        "This thread already has four secrets waiting in messages. Send them first, or wait until they end."
    )]
    TooMany,
    #[error("Could not store the secret.")]
    Store,
}

/// This thread alone. A plain answer can be used in the whole project.
pub(super) fn message_scope(thread_id: &ThreadId) -> String {
    format!("{MESSAGE_SCOPE}{}", thread_id.as_str())
}

/// Thread-scoped, origin-bound fill scope for host Vault login fields.
pub(super) fn vault_fill_scope(thread_id: &ThreadId) -> String {
    format!("{VAULT_FILL_SCOPE}{}", thread_id.as_str())
}

impl SecretRequests {
    /// Keeps `value` for one use in `thread_id`: on the pages of `site_origin`, or without one in a desktop or phone app.
    /// The same `client_request_id` gives the same ref again while the value waits. With another value or site it is refused.
    pub async fn hold_for_message(
        &self,
        thread_id: &ThreadId,
        client_request_id: &str,
        value: &str,
        site_origin: Option<&str>,
    ) -> Result<HeldForMessage, HoldError> {
        if value.len() > goat2_contracts::MAX_MANAGED_SECRET_VALUE_BYTES
            || value.trim_matches(is_js_space).is_empty()
        {
            return Err(HoldError::Value);
        }
        let origin = site_origin
            .map(|origin| normalize_secret_origin(origin).ok_or(HoldError::Site))
            .transpose()?;
        if origin.is_some() && utf16_len(value) < SIGN_IN_SECRET_MIN_LENGTH {
            return Err(HoldError::TooShort);
        }
        // Only for a thread that this host has.
        let known = self.ledger.scope(thread_id).await;
        known.map_err(|_| HoldError::Thread)?;
        let request_id = RequestId::new(format!("{MESSAGE_SCOPE}{client_request_id}"));
        let request_key = self.request_key(thread_id, &request_id);
        let scope = message_scope(thread_id);

        // After the computer slept, values can still be there past their time. They must not take the places.
        self.sweep();
        let _guard = self.lock();
        let earlier = self.answers_to(&request_key);
        if earlier.unread {
            return Err(HoldError::Store);
        }
        let earlier = earlier.found.first();
        if let Some(earlier) = earlier {
            let stored = self.stored(&earlier.name).map_err(|_| HoldError::Store)?;
            if let Some(stored) = stored {
                if stored.value != value || stored.origin != origin {
                    return Err(HoldError::Conflict);
                }
                let secret_ref = SecretRef::of_store_name(&earlier.name).ok_or(HoldError::Store)?;
                return Ok(HeldForMessage {
                    secret_ref,
                    expires_at: stored.ends_at(),
                });
            }
            self.remove_logged(&earlier.name);
        }
        let secret_ref = SecretRef::random();
        let name = secret_ref.store_name().ok_or(HoldError::Store)?;
        let stored = StoredSecret {
            // Counted apart from the answers of the thread, so that neither takes the other's places.
            scope: scope.clone(),
            value: value.to_owned(),
            saved_at: (self.now)(),
            origin,
            login_thread_id: None,
            card_thread_id: None,
            security_code: None,
            login_in_flight: None,
            login_consumed: None,
            is_code: None,
            code_setup: None,
            code_fills: None,
            code_expires_at: None,
            password_expires_at: None,
            unconfirmed: None,
            request_key,
        };
        let encoded = to_wiped_json(&stored).map_err(|_| HoldError::Store)?;
        let life = stored.life_left(stored.saved_at);
        let kept = self
            .store
            .create_held(&name, &encoded, &ThreadId::new(scope), life);
        kept.map_err(|error| match error {
            StoreError::Persist(error) if error.kind() == std::io::ErrorKind::QuotaExceeded => {
                HoldError::TooMany
            }
            _ => HoldError::Store,
        })?;
        Ok(HeldForMessage {
            secret_ref,
            expires_at: stored.ends_at(),
        })
    }

    /// Mints a one-use, thread-bound, origin-bound `secretRef` for a host-resolved Vault login
    /// field (`password`, `previous-password`, or a custom labeled secondary secret such as a PIN).
    /// Can only be consumed through page fill operations (`fill_scope_of`), never read back.
    pub async fn hold_for_vault_fill(
        &self,
        thread_id: &ThreadId,
        client_request_id: &str,
        value: &str,
        site_origin: &str,
    ) -> Result<HeldForMessage, HoldError> {
        if value.len() > goat2_contracts::MAX_MANAGED_SECRET_VALUE_BYTES
            || value.trim_matches(is_js_space).is_empty()
        {
            return Err(HoldError::Value);
        }
        let origin = normalize_secret_origin(site_origin).ok_or(HoldError::Site)?;
        let known = self.ledger.scope(thread_id).await;
        known.map_err(|_| HoldError::Thread)?;
        let request_id = RequestId::new(format!("{VAULT_FILL_SCOPE}{client_request_id}"));
        let request_key = self.request_key(thread_id, &request_id);
        let scope = vault_fill_scope(thread_id);

        self.sweep();
        let _guard = self.lock();
        let earlier = self.answers_to(&request_key);
        if earlier.unread {
            return Err(HoldError::Store);
        }
        if let Some(earlier) = earlier.found.first() {
            let stored = self.stored(&earlier.name).map_err(|_| HoldError::Store)?;
            if let Some(stored) = stored {
                if stored.value != value || stored.origin.as_deref() != Some(origin.as_str()) {
                    return Err(HoldError::Conflict);
                }
                let secret_ref = SecretRef::of_store_name(&earlier.name).ok_or(HoldError::Store)?;
                return Ok(HeldForMessage {
                    secret_ref,
                    expires_at: stored.ends_at(),
                });
            }
            self.remove_logged(&earlier.name);
        }
        let secret_ref = SecretRef::random();
        let name = secret_ref.store_name().ok_or(HoldError::Store)?;
        let stored = StoredSecret {
            scope: scope.clone(),
            value: value.to_owned(),
            saved_at: (self.now)(),
            origin: Some(origin),
            login_thread_id: None,
            card_thread_id: None,
            security_code: None,
            login_in_flight: None,
            login_consumed: None,
            is_code: None,
            code_setup: None,
            code_fills: None,
            code_expires_at: None,
            password_expires_at: None,
            unconfirmed: None,
            request_key,
        };
        let encoded = to_wiped_json(&stored).map_err(|_| HoldError::Store)?;
        let life = stored.life_left(stored.saved_at);
        let kept = self
            .store
            .create_held(&name, &encoded, &ThreadId::new(scope), life);
        kept.map_err(|error| match error {
            StoreError::Persist(error) if error.kind() == std::io::ErrorKind::QuotaExceeded => {
                HoldError::TooMany
            }
            _ => HoldError::Store,
        })?;
        Ok(HeldForMessage {
            secret_ref,
            expires_at: stored.ends_at(),
        })
    }
}
