//! Sign-out and durable RFC 7009 token revocation queue with exponential backoff.

use goat2_contracts::McpOAuthErrorCode;
use goat2_host_secrets::mcp_oauth_store::{McpOAuthRecord, PendingMcpRevocation};

use super::super::fetch::{self, Body, FetchError};
use super::super::net_guard::{EndpointPolicy, GuardRefusal};
use super::super::{McpOAuthBroker, UnsavedRevocation, now_ms};
use super::NoteOnDrop;
use super::token::map_store_error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RevokeOutcome {
    Done,
    Transient,
}

impl McpOAuthBroker {
    /// Maximum retention for an undeliverable pending RFC 7009 revocation (7 days).
    pub(in crate::oauth) const PENDING_REVOCATION_MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

    fn pending_revocation_backoff_ms(attempts: u32) -> i64 {
        let base: i64 = 5_000;
        let shift = attempts.min(8);
        base.saturating_mul(1_i64 << shift).min(15 * 60 * 1_000)
    }

    /// Removes `storage_key` from the store after durably enqueueing RFC 7009 revocation, then
    /// immediately attempts upstream revocation. Caller must hold the record lock for `storage_key`.
    async fn remove_and_revoke_locked(
        &self,
        storage_key: &str,
        rec: McpOAuthRecord,
    ) -> Result<(), McpOAuthErrorCode> {
        self.clear_issuer_backoff(&rec.issuer);
        let pending = self.enqueue_pending_revocation(&rec)?;
        self.store.remove(storage_key).map_err(map_store_error)?;
        if let Some(mut pending) = pending {
            self.attempt_pending_revocation(&mut pending).await;
        }
        Ok(())
    }

    /// Signs out: deletes the local record and any sign-in still waiting, then revokes at the
    /// server when it offers RFC 7009 (best effort). Holds the record's lock throughout,
    /// so a refresh in flight cannot write the tokens back after the record is gone.
    pub async fn revoke(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        // Fence in-flight refreshes immediately before waiting on the record lock so a concurrent
        // token refresh never commits stale credentials after sign-out starts.
        self.refresh_flights.bump_target_epoch(server);
        let _flight = self.lock_record(server).await?;
        let _changed = NoteOnDrop(self);
        let rec = self.store.load(server).map_err(map_store_error)?;
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain(|p| p.server != server);
            self.bump_sign_in_epoch(server);
            self.bump_server_revoke_generation(server);
        }
        self.drop_server_grants(server);
        self.clear_challenges_for_server(server);
        self.clear_discovery_cooldown(server);
        if let Some(rec) = rec {
            self.remove_and_revoke_locked(server, rec).await?;
        }
        // P1-5: Strictly propagate index, load, pending-revocation, and removal errors for ALL
        // multi-account records belonging to `server` so uninstall/revoke never silently succeeds
        // while live account tokens remain stored.
        let acct_prefix = format!("{server}#account-");
        let keys = self.store.indexed_servers().map_err(map_store_error)?;
        for key in keys {
            if !key.starts_with(&acct_prefix) {
                continue;
            }
            let _acct_flight = self.lock_record(&key).await?;
            {
                let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                pending.retain(|p| p.storage_key != key);
                self.bump_sign_in_epoch(&key);
            }
            if let Some(acct_rec) = self.store.load(&key).map_err(map_store_error)? {
                self.remove_and_revoke_locked(&key, acct_rec).await?;
            }
        }
        self.clear_live_secrets_for_server_all(server);
        if let Some(svc) = self.connectors_service() {
            svc.mark_oauth_signed_out(server, None)
                .map_err(|_| McpOAuthErrorCode::Store)?;
        }
        Ok(())
    }

    /// Signs out of ONE named account (`Some(id)`) or all accounts (`None`) for `server`.
    pub async fn revoke_account(
        &self,
        server: &str,
        account_id: Option<&str>,
    ) -> Result<(), McpOAuthErrorCode> {
        let acct = match account_id {
            None => return self.revoke(server).await,
            Some(raw) => {
                if !goat2_contracts::is_valid_connector_account_id(raw) {
                    return Err(McpOAuthErrorCode::InvalidRequest);
                }
                raw
            }
        };
        let storage_key = goat2_contracts::oauth_storage_key(server, Some(acct));
        self.refresh_flights
            .bump_account_epoch(&Self::flight_key_for_storage_key(&storage_key));
        let _server_flight = self.lock_record(server).await?;
        let _acct_flight = match storage_key != server {
            true => Some(self.lock_record(&storage_key).await?),
            false => None,
        };
        let _changed = NoteOnDrop(self);
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain(|p| p.storage_key != storage_key);
            self.bump_sign_in_epoch(&storage_key);
        }
        if let Some(rec) = self.store.load(&storage_key).map_err(map_store_error)? {
            self.remove_and_revoke_locked(&storage_key, rec).await?;
        }
        self.clear_live_secrets_for_storage_key(&storage_key);
        self.clear_challenge(&storage_key);
        self.clear_discovery_cooldown(server);
        if let Some(svc) = self.connectors_service() {
            svc.mark_oauth_signed_out(server, Some(acct))
                .map_err(|_| McpOAuthErrorCode::Store)?;
        }
        Ok(())
    }

    /// Persists a sealed non-authenticating [`PendingMcpRevocation`] *before* deleting the live
    /// record so upstream revocation survives network loss and host restarts (#5822).
    pub(in crate::oauth) fn enqueue_pending_revocation(
        &self,
        rec: &McpOAuthRecord,
    ) -> Result<Option<PendingMcpRevocation>, McpOAuthErrorCode> {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let Some(pending) = PendingMcpRevocation::from_record(rec, id, now_ms()) else {
            return Ok(None);
        };
        self.store
            .save_pending_revocation(&pending)
            .map_err(|_| McpOAuthErrorCode::Store)?;
        Ok(Some(pending))
    }

    /// Durable revocation wrapper for unsaved/superseded records (e.g. a login callback that
    /// outlived a sign-out): persists a pending revocation and immediately attempts it, falling
    /// back to an immediate best-effort upstream attempt if persisting the queue entry fails.
    pub(in crate::oauth) async fn revoke_upstream(&self, rec: &McpOAuthRecord) {
        match self.enqueue_pending_revocation(rec) {
            Ok(Some(mut pending)) => {
                self.attempt_pending_revocation(&mut pending).await;
            }
            Ok(None) => {}
            Err(_) => {
                let id = uuid::Uuid::new_v4().simple().to_string();
                if let Some(mut pending) = PendingMcpRevocation::from_record(rec, id, now_ms()) {
                    self.attempt_pending_revocation(&mut pending).await;
                    // No file asks for it again.
                    self.release_revocation(&pending.id);
                }
            }
        }
    }

    /// Attempts RFC 7009 revocation for each remaining token in `pending`.
    ///
    /// Returns `true` when `pending` is finished and removed from disk (all tokens accepted by
    /// upstream, permanently rejected, or expired), and `false` when at least one token hit a
    /// transient error and remains persisted with backoff for retry.
    pub(in crate::oauth) async fn attempt_pending_revocation(
        &self,
        pending: &mut PendingMcpRevocation,
    ) -> bool {
        let now = now_ms();
        if now.saturating_sub(pending.created_at_ms) >= Self::PENDING_REVOCATION_MAX_AGE_MS {
            tracing::warn!(
                server = %pending.server,
                attempts = pending.attempts,
                "MCP OAuth pending revocation expired after retention window; dropping"
            );
            self.finish_pending_revocation(&pending.id);
            return true;
        }
        let policy = EndpointPolicy {
            allow_private: pending.allow_private_endpoints,
            allow_loopback: pending.allow_loopback_endpoints,
        };
        let mut any_transient = false;

        if let Some(token) = pending.refresh_token.clone() {
            match self
                .send_single_revocation(pending, policy, &token, "refresh_token")
                .await
            {
                RevokeOutcome::Done => pending.refresh_token = None,
                RevokeOutcome::Transient => any_transient = true,
            }
        }
        if let Some(token) = pending.access_token.clone() {
            match self
                .send_single_revocation(pending, policy, &token, "access_token")
                .await
            {
                RevokeOutcome::Done => pending.access_token = None,
                RevokeOutcome::Transient => any_transient = true,
            }
        }

        if !pending.has_remaining_tokens() {
            self.finish_pending_revocation(&pending.id);
            return true;
        }
        if any_transient {
            let unsaved = self.unsaved_revocation(&pending.id);
            pending.attempts = unsaved
                .map_or(0, |unsaved| unsaved.attempts)
                .max(pending.attempts)
                .saturating_add(1);
            pending.next_retry_at_ms =
                now_ms().saturating_add(Self::pending_revocation_backoff_ms(pending.attempts));
            if let Err(err) = self.store.save_pending_revocation(pending) {
                tracing::warn!(
                    server = %pending.server,
                    kind = err.kind(),
                    "failed to update pending MCP OAuth revocation backoff"
                );
                self.hold_revocation(
                    &pending.id,
                    UnsavedRevocation {
                        until_ms: pending.next_retry_at_ms,
                        attempts: pending.attempts,
                        done: false,
                    },
                );
            } else {
                self.release_revocation(&pending.id);
            }
            self.revoke_wake.notify_one();
        }
        false
    }

    pub(in crate::oauth) fn unsaved_revocation(&self, id: &str) -> Option<UnsavedRevocation> {
        self.unsaved_revocations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .copied()
    }

    fn hold_revocation(&self, id: &str, unsaved: UnsavedRevocation) {
        self.unsaved_revocations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), unsaved);
    }

    fn release_revocation(&self, id: &str) {
        self.unsaved_revocations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
    }

    /// Removes the file of a revocation with nothing left to do. When that fails, the removal alone is
    /// tried again later: the entry is never sent again.
    pub(in crate::oauth) fn finish_pending_revocation(&self, id: &str) {
        let Err(err) = self.store.remove_pending_revocation(id) else {
            self.release_revocation(id);
            return;
        };
        tracing::warn!(
            kind = err.kind(),
            "finished pending MCP OAuth revocation could not be removed"
        );
        let attempts = self
            .unsaved_revocation(id)
            .map_or(0, |unsaved| unsaved.attempts)
            .saturating_add(1);
        self.hold_revocation(
            id,
            UnsavedRevocation {
                until_ms: now_ms().saturating_add(Self::pending_revocation_backoff_ms(attempts)),
                attempts,
                done: true,
            },
        );
    }

    async fn send_single_revocation(
        &self,
        pending: &PendingMcpRevocation,
        policy: EndpointPolicy,
        token: &str,
        hint: &str,
    ) -> RevokeOutcome {
        let mut form = vec![("token", token), ("token_type_hint", hint)];
        let basic = Self::client_auth(
            &pending.client_id,
            pending.client_secret.as_deref(),
            pending.token_endpoint_auth,
            &mut form,
        );
        match fetch::send(
            &self.guard,
            policy,
            reqwest::Method::POST,
            &pending.revocation_endpoint,
            Body::Form(&form),
            basic,
            &self.server_headers(&pending.server),
        )
        .await
        {
            Ok(resp) if resp.ok() => RevokeOutcome::Done,
            Ok(resp) if (400..500).contains(&resp.status) && !matches!(resp.status, 408 | 429) => {
                tracing::warn!(
                    server = %pending.server,
                    status = resp.status,
                    "MCP OAuth revocation permanently rejected by upstream"
                );
                RevokeOutcome::Done
            }
            Ok(resp) => {
                tracing::debug!(
                    server = %pending.server,
                    status = resp.status,
                    "MCP OAuth revocation transient upstream error; will retry"
                );
                RevokeOutcome::Transient
            }
            Err(FetchError::Guard(GuardRefusal::Resolve)) => {
                tracing::debug!(
                    server = %pending.server,
                    "MCP OAuth revocation DNS lookup failed; queued for retry"
                );
                RevokeOutcome::Transient
            }
            Err(FetchError::Guard(_) | FetchError::ForbiddenHeader) => {
                tracing::warn!(
                    server = %pending.server,
                    "MCP OAuth revocation refused by endpoint policy; dropping"
                );
                RevokeOutcome::Done
            }
            Err(FetchError::Network | FetchError::TooLarge) => {
                tracing::debug!(
                    server = %pending.server,
                    "MCP OAuth revocation request failed; queued for retry"
                );
                RevokeOutcome::Transient
            }
        }
    }
}
