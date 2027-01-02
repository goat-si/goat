//! The life of a stored record beyond sign-out (#5560). A record whose server was removed from the settings, is no
//! longer an HTTP server, or now has another URL is signed out as a sign-out would: deleted here, and its tokens revoked
//! at the authorization server when it offers RFC 7009. [McpOAuthBroker::spawn_record_reconcile] checks every record at
//! host start and after each settings change; a sign-in also retires such a record before it starts and before it saves,
//! so a new sign-in never replaces an old record unrevoked.

use std::collections::BTreeSet;
use std::sync::Arc;

use goat2_contracts::{HostSettings, McpOAuthErrorCode};
use goat2_host_secrets::mcp_oauth_store::McpOAuthRecord;
use goat2_host_secrets::store::StoreError;

use super::McpOAuthBroker;

/// Wait before a reconcile that could not check every record runs again.
const RECONCILE_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// Why a record that could not be read may still hold a sign-in, so it is neither replaced nor deleted: another process
/// is using the store, or its key cannot be had now. None for a damaged record.
pub(super) fn unread_for_now(error: &StoreError) -> Option<McpOAuthErrorCode> {
    if error.is_busy() {
        Some(McpOAuthErrorCode::Store)
    } else if error.kind() == "locked" {
        Some(McpOAuthErrorCode::StoreLocked)
    } else {
        None
    }
}

impl McpOAuthBroker {
    /// Runs the reconcile again soon when the store was only busy.
    fn reconcile_again_if_busy(&self, error: &StoreError) {
        if error.is_busy() {
            self.reconcile_again
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Whether `rec` belongs to a server the settings no longer have as an HTTP server at the record's URL.
    fn record_is_stale(settings: &HostSettings, rec: &McpOAuthRecord) -> bool {
        Self::http_url(settings, &rec.server).as_deref() != Some(rec.server_url.as_str())
    }

    /// Signs out `server`'s record when it is stale; true when it did. The caller holds the record's lock, so
    /// the record and the settings read here are the ones a refresh or a sign-in would write against. Does nothing
    /// while the settings cannot speak for `server`: the whole file cannot be read (its defaults list no servers), or
    /// `server`'s own entry cannot be read (#5720; every other server is still checked).
    /// Extracts the real MCP server name from an indexed storage key (`server` or `server#account-<id>`).
    fn server_of_storage_key(storage_key: &str) -> &str {
        storage_key
            .split_once("#account-")
            .map(|(server, _)| server)
            .unwrap_or(storage_key)
    }

    pub(super) async fn retire_stale_locked(
        &self,
        storage_key: &str,
    ) -> Result<bool, McpOAuthErrorCode> {
        let server = Self::server_of_storage_key(storage_key);
        if !self.settings.knows_mcp_server(server) {
            return Ok(false);
        }
        let settings = self.settings.get();
        let rec = match self.store.load(storage_key) {
            Ok(Some(rec)) => rec,
            Ok(None) => return Ok(false),
            // A record that cannot be opened (another seal key, a damaged file) holds nothing usable or revocable. A
            // configured HTTP server's is left for its next sign-in to replace, as before; any other is deleted here.
            Err(error) => {
                if let Some(code) = unread_for_now(&error) {
                    return Err(code);
                }
                if Self::http_url(&settings, server).is_some() {
                    tracing::warn!(
                        server,
                        kind = error.kind(),
                        "MCP OAuth record unreadable; a new sign-in replaces it"
                    );
                    return Ok(false);
                }
                self.store
                    .remove(storage_key)
                    .map_err(|_| McpOAuthErrorCode::Store)?;
                self.note_change();
                tracing::info!(
                    server,
                    kind = error.kind(),
                    "unreadable MCP OAuth record of a removed server deleted"
                );
                return Ok(true);
            }
        };
        if !Self::record_is_stale(&settings, &rec) {
            return Ok(false);
        }
        // A sign-in started for another URL ends with the record; one started at the current URL goes on.
        self.drop_pending_not_at(
            &rec.server,
            Self::http_url(&settings, &rec.server).as_deref(),
        );
        self.clear_challenge(storage_key);
        self.drop_server_grants(&rec.server);
        // A confirmed disconnect has its own record while it removes the server.
        if !self.disconnect_unfinished(&rec.server) {
            self.note_unpurged(&rec.server)
                .map_err(|_| McpOAuthErrorCode::Store)?;
        }
        let pending = self.enqueue_pending_revocation(&rec)?;
        self.store
            .remove(storage_key)
            .map_err(|_| McpOAuthErrorCode::Store)?;
        tracing::info!(
            server = %rec.server,
            "MCP OAuth record of a removed or retargeted server signed out"
        );
        if let Some(mut pending) = pending {
            self.attempt_pending_revocation(&mut pending).await;
        }
        // Announced once the revocation was sent, as a sign-out announces once it is done.
        self.note_change();
        Ok(true)
    }

    /// [Self::retire_stale_locked] under the record's lock.
    pub(super) async fn retire_if_stale(&self, server: &str) -> Result<bool, McpOAuthErrorCode> {
        let _flight = self.lock_record(server).await?;
        self.retire_stale_locked(server).await
    }

    /// Signs out the record of every server that was removed or retargeted, puts older records of configured servers
    /// in the index, and deletes the records neither the index nor the settings name (saved before the index existed;
    /// they cannot be opened, so not revoked either). Returns how many records it signed out or deleted. Does nothing
    /// while the settings file cannot be read, keeps the records of MCP server entries it cannot read (#5720), and
    /// deletes nothing unindexed while the index cannot be read.
    pub async fn reconcile_records(&self) -> usize {
        let Some(unknown) = self.settings.unknown_mcp_servers() else {
            tracing::warn!("MCP OAuth records not reconciled: the settings file cannot be read");
            return self.drain_pending_revocations(false).await;
        };
        let settings = self.settings.get();
        // An entry the settings cannot read counts as configured: its record is neither signed out nor swept.
        let configured: BTreeSet<String> = settings
            .mcp_servers
            .keys()
            .chain(unknown)
            .cloned()
            .collect();
        let indexed = match self.store.indexed_servers() {
            Ok(servers) => Some(servers),
            Err(error) => {
                self.reconcile_again_if_busy(&error);
                tracing::warn!(
                    kind = error.kind(),
                    "MCP OAuth index unreadable; removed servers keep their records"
                );
                None
            }
        };
        let mut servers = configured.clone();
        servers.extend(indexed.iter().flatten().cloned());
        let mut done = 0;
        for server in &servers {
            match self.retire_if_stale(server).await {
                Ok(true) => done += 1,
                Ok(false) => {}
                Err(code) => {
                    self.reconcile_again
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    tracing::warn!(server = %server, ?code, "MCP OAuth record could not be checked")
                }
            }
        }
        let Some(indexed) = indexed else {
            return done;
        };
        for server in &configured {
            if let Err(error) = self.store.ensure_indexed(server) {
                self.reconcile_again_if_busy(&error);
                tracing::warn!(server = %server, kind = error.kind(), "MCP OAuth record not indexed");
            }
        }
        for server in &indexed {
            if let Err(error) = self.store.unindex_if_absent(server) {
                self.reconcile_again_if_busy(&error);
                tracing::warn!(server = %server, kind = error.kind(), "MCP OAuth index entry not dropped");
            }
        }
        match self.store.remove_unindexed_records(&configured) {
            Ok(removed) => done += removed,
            Err(error) => {
                self.reconcile_again_if_busy(&error);
                tracing::warn!(kind = error.kind(), "unindexed MCP OAuth records not swept")
            }
        }
        done += self.drain_pending_revocations(false).await;
        done
    }

    /// Retries due sealed pending revocations (#5822). When `force_all` is true, retries all
    /// pending entries immediately regardless of `next_retry_at_ms` (used on host startup after
    /// restart and in tests).
    pub async fn drain_pending_revocations(&self, force_all: bool) -> usize {
        let entries = match self.store.list_pending_revocations() {
            Ok(list) => list,
            Err(error) => {
                tracing::warn!(
                    kind = error.kind(),
                    "pending MCP OAuth revocations could not be listed"
                );
                return 0;
            }
        };
        let now = super::now_ms();
        let mut completed = 0;
        for mut pending in entries {
            // Ensure any crash-leftover matching live record is purged under the server lock.
            let Ok(_flight) = self.lock_record(&pending.server).await else {
                self.reconcile_again
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                continue;
            };
            let _ = self.store.load(&pending.server);
            if !force_all && pending.next_retry_at_ms > now {
                continue;
            }
            if let Some(unsaved) = self.unsaved_revocation(&pending.id) {
                if unsaved.until_ms > now && (unsaved.done || !force_all) {
                    continue;
                }
                if unsaved.done {
                    self.finish_pending_revocation(&pending.id);
                    continue;
                }
            }
            if self.attempt_pending_revocation(&mut pending).await {
                completed += 1;
            }
        }
        if completed > 0 {
            self.note_change();
        }
        completed
    }

    fn next_pending_revocation_delay(&self) -> Option<std::time::Duration> {
        let entries = self.store.list_pending_revocations().ok()?;
        let due = |e: &goat2_host_secrets::mcp_oauth_store::PendingMcpRevocation| {
            let unsaved = self.unsaved_revocation(&e.id);
            unsaved.map_or(e.next_retry_at_ms, |unsaved| {
                unsaved.until_ms.max(e.next_retry_at_ms)
            })
        };
        let earliest = entries.iter().map(due).min()?;
        let wait_ms = earliest.saturating_sub(super::now_ms()).max(100) as u64;
        Some(std::time::Duration::from_millis(wait_ms))
    }

    /// Reconciles the records now and after every settings change, pending-revocation retry
    /// deadline, or idle early-renewal window, until this broker or the settings store is gone.
    /// The host tracks the task ([Self::reconcile_records]).
    pub fn spawn_record_reconcile(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let _ = self.shared.set(Arc::downgrade(self));
        let broker = Arc::downgrade(self);
        let mut settings = self.settings.watch();
        let wake = Arc::clone(&self.revoke_wake);
        tokio::spawn(async move {
            let mut first_pass = true;
            loop {
                // Marked seen before the pass, so a change made during it starts another one.
                settings.borrow_and_update();
                let Some(live) = broker.upgrade() else { return };
                live.reconcile_records().await;
                if first_pass {
                    // On host startup, retry any pending revocations immediately even if a prior
                    // backoff timestamp had not elapsed before restart.
                    live.drain_pending_revocations(true).await;
                    first_pass = false;
                }
                live.renew_expiring_records().await;
                // A record that could not be locked may belong to an overdue revocation, so its time does not count.
                let revoke_delay = match live
                    .reconcile_again
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    true => Some(RECONCILE_RETRY),
                    false => live.next_pending_revocation_delay(),
                };
                let renewal_delay = live.next_early_renewal_delay();
                let next_delay = match (revoke_delay, renewal_delay) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                drop(live);
                match next_delay {
                    Some(delay) => {
                        tokio::select! {
                            res = settings.changed() => {
                                if res.is_err() {
                                    return;
                                }
                            }
                            _ = wake.notified() => {}
                            _ = tokio::time::sleep(delay) => {}
                        }
                    }
                    None => {
                        tokio::select! {
                            res = settings.changed() => {
                                if res.is_err() {
                                    return;
                                }
                            }
                            _ = wake.notified() => {}
                        }
                    }
                }
            }
        })
    }
}
