//! Pending OAuth login tracking, constant-time state lookup, and sign-in epoch / revocation
//! generation fencing.

use goat2_contracts::McpOAuthClientKind;
use goat2_host_secrets::mcp_oauth_store::TokenEndpointAuth;

use super::super::discovery::Discovered;
use super::super::{McpOAuthBroker, now_ms};
use super::NoteOnDrop;

/// Most sign-ins waiting for their callback at once.
pub(super) const MAX_PENDING: usize = 16;

/// One started sign-in. Holds the PKCE verifier and the client secret, so it is never printed.
pub(crate) struct PendingLogin {
    pub(super) state: String,
    pub(super) server: String,
    pub(super) account_id: Option<String>,
    pub(super) account_label: Option<String>,
    pub(super) storage_key: String,
    pub(super) server_url: String,
    pub(super) verifier: String,
    pub(super) discovered: Discovered,
    pub(super) client_id: String,
    pub(super) client_secret: Option<String>,
    pub(super) auth: TokenEndpointAuth,
    pub(super) client_kind: McpOAuthClientKind,
    pub(super) redirect_uri: String,
    pub(super) scopes: Vec<String>,
    pub(super) expires_at_ms: i64,
    /// The storage key's sign-in epoch this login started under; it may only store its tokens while
    /// the epoch is unchanged (no sign-out and no newer sign-in started since).
    pub(super) epoch: u64,
    /// Server-wide revocation generation captured when this login started; prevents a late first
    /// named-account code exchange from committing after a server-wide `revoke(server)`.
    pub(super) server_revoke_gen: u64,
}

impl McpOAuthBroker {
    pub(crate) fn pending_for(&self, server: &str) -> bool {
        let now = now_ms();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|p| p.server == server && p.expires_at_ms > now)
    }

    /// Drops `server`'s waiting sign-ins started for a URL other than `url` (all of them when `url` is None).
    pub(in crate::oauth) fn drop_pending_not_at(&self, server: &str, url: Option<&str>) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|p| p.server != server || url == Some(p.server_url.as_str()));
    }

    pub(super) fn take_pending(&self, state: &str) -> Option<PendingLogin> {
        let now = now_ms();
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.retain(|p| p.expires_at_ms > now);
        let mut found = None;
        // Compare every entry so the match position does not leak through timing.
        for (idx, p) in pending.iter().enumerate() {
            if goat2_host_kit::util::token_eq(&p.state, state) {
                found = Some(idx);
            }
        }
        found.map(|idx| pending.remove(idx))
    }

    pub(in crate::oauth) fn sign_in_epoch(&self, server: &str) -> u64 {
        self.sign_in_epochs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(server)
            .copied()
            .unwrap_or(0)
    }

    /// Maps an OAuth storage key (`server` or `server#account-<id>`) to its canonical
    /// `(server, account)` flight isolation key.
    pub(in crate::oauth) fn flight_key_for_storage_key(
        storage_key: &str,
    ) -> goat2_host_ports::connectors::token_flight::TokenFlightKey {
        match storage_key.split_once("#account-") {
            Some((server, acct)) => {
                goat2_host_ports::connectors::token_flight::TokenFlightKey::new(server, Some(acct))
            }
            None => {
                goat2_host_ports::connectors::token_flight::TokenFlightKey::new(storage_key, None)
            }
        }
    }

    /// Starts a new sign-in epoch for `server` (a login started or a sign-out) and returns it.
    pub(super) fn bump_sign_in_epoch(&self, server: &str) -> u64 {
        let epoch = {
            let mut epochs = self
                .sign_in_epochs
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let epoch = epochs.entry(server.to_owned()).or_default();
            *epoch = epoch.wrapping_add(1);
            *epoch
        };
        if let Some(target) = server.strip_prefix("\0revoke:") {
            self.refresh_flights.bump_target_epoch(target);
        } else {
            self.refresh_flights
                .bump_account_epoch(&Self::flight_key_for_storage_key(server));
        }
        // After the bump: a failure recorded for the older epoch is always removed here.
        self.sign_in_failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(server);
        epoch
    }

    fn server_revoke_gen_key(server: &str) -> String {
        format!("\0revoke:{server}")
    }

    pub(in crate::oauth) fn server_revoke_generation(&self, server: &str) -> u64 {
        self.sign_in_epoch(&Self::server_revoke_gen_key(server))
    }

    pub(super) fn bump_server_revoke_generation(&self, server: &str) -> u64 {
        self.bump_sign_in_epoch(&Self::server_revoke_gen_key(server))
    }

    /// Ends the waiting sign-in with this state when its server is refused now.
    pub(in crate::oauth) fn drop_pending_if(
        &self,
        state: Option<&str>,
        refused: impl FnOnce(&str) -> bool,
    ) -> bool {
        let Some(state) = state else {
            return false;
        };
        let server = {
            let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let waiting = pending
                .iter()
                .find(|p| goat2_host_kit::util::token_eq(&p.state, state));
            waiting.map(|p| p.server.clone())
        };
        if !server.is_some_and(|server| refused(&server)) {
            return false;
        }
        let _ended = NoteOnDrop(self);
        self.take_pending(state).is_some()
    }
}
