//! Centralized MCP OAuth 2.1 broker and gateway (W4-5).
//!
//! A person signs in once per external HTTP MCP server. The broker discovers the server's
//! authorization server (RFC 9728, RFC 8414), registers GOAT as a public client (RFC 7591) or uses
//! a client id the person entered, runs the authorization code flow with PKCE S256 and the RFC 8707
//! resource indicator, and keeps the tokens sealed in goat2-host-secrets
//! ([goat2_host_secrets::mcp_oauth_store]). Engines never receive those tokens: each session gets a
//! per-thread gateway token for `/mcp/gateway/<server>` ([gateway]); the gateway checks the
//! thread's scope on every call, adds the upstream bearer, refreshes it once (single flight) when
//! the server refuses it, and streams the answer back. Engines without HTTP MCP reach the same
//! gateway through `goat2-acp-mcp-bridge` ([inject]).
//!
//! Secret rule for this module: no token, refresh token, client secret, authorization code or
//! PKCE verifier is ever logged, put in an error, a `Debug` output or a wire shape.

pub mod challenge;
mod connect_gate;
mod credential;
mod declarative;
pub mod discovery;
mod entra;
mod fetch;
mod flow;
pub mod gateway;
mod gateway_tiers;
mod gateway_transfer;
mod host_call;
mod inject;
mod message_filter;
pub mod net_guard;
mod port;
mod record_lock;
mod records;
mod refresh;
mod refusal_text;
mod replay_gate;
mod server_headers;
mod server_requests;
mod session_loss;
#[cfg(test)]
mod tests;
mod tool_lists;
pub(crate) mod tools_list;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use goat2_contracts::{
    HostSettings, McpOAuthConnection, McpOAuthErrorCode, McpOAuthState, McpOAuthStatusResponse,
    McpServerConfig,
};
use goat2_host_kit::settings::SettingsStore;
use goat2_host_secrets::mcp_oauth_store::McpOAuthTokenStore;

pub use challenge::{
    CHALLENGE_TTL_MS, McpOAuthChallenge, McpOAuthReauthAction, MetadataUrlRejection,
    parse_bearer_challenge, parse_bearer_challenge_headers, validate_challenge_metadata_url,
};
pub use gateway::{GATEWAY_SIGN_IN_ERROR, gateway_router};
pub use gateway_transfer::TransferDenial;
pub use goat2_host_secrets::mcp_oauth_sealed as sealed_store;
pub use inject::{GatewaySession, gateway_url, resolve_session};
pub use net_guard::NetGuard;
pub use server_requests::{
    ApprovalPrompt, Completion, FormPrompt, McpThreadPrompts, PromptAnswer, PromptReach, SignInNeed,
};

/// Whether a thread may use an external MCP server through the gateway now. The host implements
/// it with the thread's capability ceiling and its bot's `tools.mcpServers` allowlist; it is asked
/// when a session starts and again on every gateway call.
pub trait McpOAuthScope: Send + Sync {
    fn allows(&self, thread_id: &str, server: &str) -> bool;

    /// Returns the owning bot's connector bindings for `thread_id`, if any.
    fn bot_bindings(&self, _thread_id: &str) -> Option<goat2_contracts::BotConnectorBindings> {
        None
    }

    /// Returns the human-visible approval origin (bot name, role, parent thread, depth) for `thread_id`.
    fn approval_origin(&self, _thread_id: &str) -> Option<goat2_contracts::ApprovalOrigin> {
        None
    }

    /// Where `thread_id` stands now: its log's last line, its engine session and its run.
    fn access_point(
        &self,
        _thread_id: &str,
    ) -> goat2_host_ports::connectors::google_ledger::AccessPoint {
        Default::default()
    }

    /// The id of the bot that owns `thread_id`, if any (per-bot read-only allows, lane W2-B12).
    fn bot_id(&self, _thread_id: &str) -> Option<String> {
        None
    }

    /// Whether data of these Google Workspace connectors may go to the model `thread_id` runs on.
    /// With `record` the thread is durably marked as holding it. A host that does not answer
    /// refuses.
    fn workspace_transfer(
        &self,
        _thread_id: &str,
        _connectors: &std::collections::BTreeSet<String>,
        _record: bool,
    ) -> Result<(), TransferDenial> {
        Err(TransferDenial::unavailable())
    }

    /// Why an app with data of these Google Workspace connectors may not be connected now. A host
    /// that does not answer refuses.
    fn connect_refusal(
        &self,
        _connectors: &std::collections::BTreeSet<String>,
    ) -> Option<goat2_host_ports::core::google_ai_transfer::TransferRefusal> {
        Some(goat2_host_ports::core::google_ai_transfer::TransferRefusal::Unavailable)
    }

    /// Stored consent became stricter, so a running turn may no longer be allowed.
    fn transfer_consent_withdrawn(&self) {}
}

/// Current time in Unix milliseconds.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 32 random bytes as unpadded base64url.
pub(crate) fn random_token() -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

/// The OAuth broker: one per host.
pub struct McpOAuthBroker {
    store: McpOAuthTokenStore,
    settings: Arc<SettingsStore>,
    guard: NetGuard,
    /// Values of the configured headers ([McpOAuthBroker::server_headers]).
    header_values: Option<goat2_host_gateway::mcp_servers::McpServerStore>,
    /// The tools each server listed last, to check a call before it leaves.
    tool_lists: tool_lists::ToolLists,
    /// Servers whose new sessions keep failing.
    session_breakers: session_loss::Breakers,
    pending: Mutex<Vec<flow::PendingLogin>>,
    /// Per server, bumped (under the pending lock) when a sign-in starts and on every sign-out. A
    /// code exchange stores its tokens only while its login's epoch is still current, so one that
    /// outlived a sign-out or a newer sign-in drops them.
    sign_in_epochs: Mutex<HashMap<String, u64>>,
    /// How the last sign-in of a storage key ended when it did not finish. Cleared when a new one
    /// starts, one succeeds, or the person signs out. Memory only.
    sign_in_failures: Mutex<HashMap<String, McpOAuthErrorCode>>,
    record_locks: record_lock::RecordLocks,
    /// One per declarative connector ([McpOAuthBroker::hold_connector_changes]).
    change_locks: Mutex<HashMap<String, declarative::ChangeLocks>>,
    grants: Mutex<gateway::GatewayGrants>,
    scope: RwLock<Option<Arc<dyn McpOAuthScope>>>,
    /// The host's cards on a thread ([McpThreadPrompts]). Until they are set, every request of a server is refused.
    thread_prompts: std::sync::OnceLock<Arc<dyn McpThreadPrompts>>,
    /// Optional Layer-3 connector service for gateway scope, D5 policy, and replay-safety checks.
    connectors: RwLock<Option<Arc<goat2_host_ports::connectors::ConnectorService>>>,
    /// Set to `true` when host startup failed to open `ConnectorService`; triggers fail-closed omission.
    connectors_init_failed: std::sync::atomic::AtomicBool,
    /// Registered mobile build schemes keyed by OAuth `state` when `return_to_mobile_app == true`.
    mobile_return_schemes: Mutex<HashMap<String, String>>,
    /// Live 3-form redaction guards for active OAuth bearer/refresh tokens and BYO client secrets,
    /// kept alive while the credential is in use and zeroized on rotation or revocation.
    live_redaction_guards: Mutex<HashMap<String, goat2_secret_redaction::LiveSecretGroup>>,
    /// Bumped on every sign-in state change ([McpOAuthBroker::watch_changes]).
    changes: tokio::sync::watch::Sender<u64>,
    /// Bounded active mid-tool OAuth challenges keyed by `oauth_storage_key(server, account_id)`.
    pending_challenges: Mutex<challenge::PendingChallengeStore>,
    /// This broker, once it is served: a refresh then runs on after the call that needed it is gone.
    shared: std::sync::OnceLock<std::sync::Weak<Self>>,
    /// Set when a reconcile could not lock a record, so it runs again soon.
    reconcile_again: std::sync::atomic::AtomicBool,
    /// Wakes [McpOAuthBroker::spawn_record_reconcile] whenever a pending revocation is queued so
    /// timed retries run even without a settings change (#5822).
    revoke_wake: Arc<tokio::sync::Notify>,
    /// Bounded negative cache for unreachable OAuth discovery endpoints so offline servers do not
    /// stall repeated turns. Cleared on explicit retry, reconnect, or sign-out.
    discovery_cooldown: discovery::DiscoveryCooldownCache,
    /// Pending revocations whose newest state could not be written, by id: what the file still says
    /// about them (due now, tokens not revoked) must not start another request at once.
    unsaved_revocations: Mutex<HashMap<String, UnsavedRevocation>>,
    /// Single-flight token refresh coalescer per `(server, account)` fenced by auth-session epoch.
    refresh_flights: Arc<
        goat2_host_ports::connectors::token_flight::TokenFlightCoalescer<
            String,
            refresh::TokenFailure,
        >,
    >,
    /// Shared per-issuer HTTP 429 backoff table across all servers and accounts.
    issuer_backoff: Arc<goat2_host_ports::connectors::token_flight::IssuerBackoffTable>,
    /// Per-storage-key cooldown after a transient background idle early-renewal failure.
    early_renewal_backoff: Mutex<HashMap<String, tokio::time::Instant>>,
    /// Optional explicit HTTPS CIMD client_id metadata URL override (used in tests or host config).
    cimd_url_override: Mutex<Option<String>>,
    /// Dedicated connect deadline for opening upstream SSE streams before headers arrive.
    sse_connect_deadline: Mutex<std::time::Duration>,
}

/// See [McpOAuthBroker::unsaved_revocations].
#[derive(Debug, Clone, Copy)]
struct UnsavedRevocation {
    /// Not before this (Unix ms).
    until_ms: i64,
    attempts: u32,
    /// Nothing is left to revoke; only its file could not be removed.
    done: bool,
}

impl std::fmt::Debug for McpOAuthBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthBroker")
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

impl McpOAuthBroker {
    pub fn new(store: McpOAuthTokenStore, settings: Arc<SettingsStore>, guard: NetGuard) -> Self {
        Self {
            store,
            settings,
            guard,
            header_values: None,
            tool_lists: Default::default(),
            session_breakers: Default::default(),
            pending: Mutex::new(Vec::new()),
            sign_in_epochs: Mutex::new(HashMap::new()),
            sign_in_failures: Mutex::new(HashMap::new()),
            record_locks: record_lock::RecordLocks::default(),
            change_locks: Mutex::new(HashMap::new()),
            grants: Mutex::new(gateway::GatewayGrants::default()),
            scope: RwLock::new(None),
            thread_prompts: std::sync::OnceLock::new(),
            connectors: RwLock::new(None),
            connectors_init_failed: std::sync::atomic::AtomicBool::new(false),
            mobile_return_schemes: Mutex::new(HashMap::new()),
            live_redaction_guards: Mutex::new(HashMap::new()),
            changes: tokio::sync::watch::channel(0).0,
            pending_challenges: Mutex::new(challenge::PendingChallengeStore::default()),
            shared: std::sync::OnceLock::new(),
            reconcile_again: std::sync::atomic::AtomicBool::new(false),
            revoke_wake: Arc::new(tokio::sync::Notify::new()),
            discovery_cooldown: discovery::DiscoveryCooldownCache::default(),
            unsaved_revocations: Mutex::new(HashMap::new()),
            refresh_flights: Arc::new(
                goat2_host_ports::connectors::token_flight::TokenFlightCoalescer::new(),
            ),
            issuer_backoff: Arc::new(
                goat2_host_ports::connectors::token_flight::IssuerBackoffTable::default(),
            ),
            early_renewal_backoff: Mutex::new(HashMap::new()),
            cimd_url_override: Mutex::new(None),
            sse_connect_deadline: Mutex::new(gateway::SSE_CONNECT_DEADLINE),
        }
    }

    /// Every sign-in state change from now on: a login started, a callback ended a pending login
    /// (signed in or failed), or a sign-out. The value is only a counter.
    pub fn watch_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub(crate) fn note_change(&self) {
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Opens the sealed store in `<data_dir>/secrets` with the system resolver.
    pub fn open(
        data_dir: &std::path::Path,
        settings: Arc<SettingsStore>,
    ) -> Result<Self, goat2_host_secrets::store::StoreError> {
        crate::mcp::events::global_mcp_event_bus().attach_data_dir(data_dir);
        let mut broker = Self::new(
            McpOAuthTokenStore::open(data_dir)?,
            settings,
            NetGuard::system(),
        );
        broker.header_values = Some(goat2_host_gateway::mcp_servers::McpServerStore::open(
            data_dir,
        )?);
        Ok(broker)
    }

    /// Installs the host's scope check. Until it is set the gateway refuses every call.
    pub fn set_scope(&self, scope: Arc<dyn McpOAuthScope>) {
        *self.scope.write().unwrap_or_else(|e| e.into_inner()) = Some(scope);
    }

    /// Attaches the host's `ConnectorService` for D5 policy, bot scopes, and 401 replay-safety checks.
    pub fn set_connectors_service(
        &self,
        service: Arc<goat2_host_ports::connectors::ConnectorService>,
    ) {
        *self.connectors.write().unwrap_or_else(|e| e.into_inner()) = Some(service);
    }

    pub fn connectors_service(
        &self,
    ) -> Option<Arc<goat2_host_ports::connectors::ConnectorService>> {
        self.connectors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_connectors_init_failed(&self, failed: bool) {
        self.connectors_init_failed
            .store(failed, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn connectors_init_failed(&self) -> bool {
        self.connectors_init_failed
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Returns `true` when `(server, account_id)` has no valid connection or is marked `needs_sign_in`.
    pub fn needs_sign_in(&self, server: &str, account_id: Option<&str>) -> bool {
        if self.uses_static_header(server) {
            return false;
        }
        let settings = self.settings.get();
        let Some(url) = Self::http_url(&settings, server) else {
            return false;
        };
        match self.store.load_account(server, account_id) {
            Ok(Some(rec)) if rec.resource_for(&url) => rec.needs_sign_in,
            _ => true,
        }
    }

    pub(crate) fn scope_allows(&self, thread_id: &str, server: &str) -> bool {
        self.scope
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|s| s.allows(thread_id, server))
    }

    /// The bindings of `thread_id`'s bot, or None when it may not use `server`. The permission is read after the
    /// bindings: a bot deleted in between has no bindings, which alone would look like no limits.
    pub(crate) fn limits_for(&self, thread_id: &str, server: &str) -> Option<SessionLimits> {
        let bindings = self.bot_bindings_for(thread_id);
        self.scope_allows(thread_id, server)
            .then_some(SessionLimits { bindings })
    }

    pub(crate) fn bot_bindings_for(
        &self,
        thread_id: &str,
    ) -> Option<goat2_contracts::BotConnectorBindings> {
        self.scope
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|s| s.bot_bindings(thread_id))
    }

    pub(crate) fn workspace_transfer(
        &self,
        thread_id: &str,
        connectors: &std::collections::BTreeSet<String>,
        record: bool,
    ) -> Result<(), TransferDenial> {
        self.scope
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(TransferDenial::unavailable)?
            .workspace_transfer(thread_id, connectors, record)
    }

    /// Record durably that `thread_id` is about to receive data from `server`, when that is a
    /// Google Workspace connector. The caller must not send the request when this fails: a
    /// disconnect could then not find what came back.
    pub(crate) fn record_google_access(&self, server: &str, thread_id: &str) -> Result<(), String> {
        let Some(svc) = self.connectors_service() else {
            return Ok(());
        };
        let preset = svc.registry.get(server).and_then(|r| r.catalog_preset_id);
        if svc.google_purges.blocks_sign_in(server, preset.as_deref()) {
            return Err("this connector is being disconnected".to_owned());
        }
        let point = self
            .scope
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|s| s.access_point(thread_id))
            .unwrap_or_default();
        svc.google_access.record(
            preset.as_deref().unwrap_or(server),
            &goat2_contracts::ThreadId::from(thread_id),
            point,
            &goat2_host_kit::util::now_rfc3339(),
        )
    }

    /// An ordinary sign-out or removal of `server` deletes nothing. Record that its data stays, when it is a
    /// Google Workspace connector that is installed or that a thread called. It is written before the
    /// sign-out and stays when that fails half-way: only a confirmed disconnect clears it.
    pub fn note_unpurged(&self, server: &str) -> Result<(), String> {
        let Some(svc) = self.connectors_service() else {
            return if self.connectors_init_failed()
                && goat2_contracts::google_workspace_connector(server).is_some()
            {
                Err("the connector service is not available".to_owned())
            } else {
                Ok(())
            };
        };
        let record = svc.registry.get(server);
        let preset = record.as_ref().and_then(|r| r.catalog_preset_id.as_deref());
        let Some(id) = goat2_contracts::google_workspace_connector(preset.unwrap_or(server)) else {
            return Ok(());
        };
        if record.is_none() && svc.google_access.threads(id).is_empty() {
            return Ok(());
        }
        svc.google_purges
            .note_unpurged(id, &goat2_host_kit::util::now_rfc3339())
    }

    /// Whether `url` is a Google Workspace connector's server that `server` reaches under another name.
    /// Its rows would not be recognised, so what they return would be stored and a disconnect would
    /// not find it.
    pub(crate) fn renamed_google_server(server: &str, url: &str) -> Option<&'static str> {
        goat2_contracts::google_connector_of_url(url).filter(|id| *id != server)
    }

    /// Whether a confirmed disconnect of `server` has not finished: signing in again now would add
    /// data to what it is removing.
    pub(crate) fn disconnect_unfinished(&self, server: &str) -> bool {
        self.connectors_service().is_some_and(|svc| {
            let preset = svc.registry.get(server).and_then(|r| r.catalog_preset_id);
            svc.google_purges.blocks_sign_in(server, preset.as_deref())
        })
    }

    /// Whether Google refused to renew this connector's sign-in. Its answer (`invalid_grant`) does not
    /// say whether the person revoked access or the sign-in ran out, so nothing is deleted: the person
    /// signs in again, or disconnects and deletes the data. An access token that merely ran out does
    /// not count.
    pub fn needs_reauth_or_disconnect(&self, server: &str) -> bool {
        let preset = self
            .connectors_service()
            .and_then(|svc| svc.registry.get(server))
            .and_then(|r| r.catalog_preset_id);
        if goat2_contracts::google_workspace_connector(preset.as_deref().unwrap_or(server))
            .is_none()
        {
            return false;
        }
        let prefix = format!("{server}#account-");
        let keys = self.store.indexed_servers().unwrap_or_default();
        keys.iter()
            .filter(|key| *key == server || key.starts_with(&prefix))
            .filter_map(|key| self.store.load(key).ok().flatten())
            .any(|rec| rec.needs_sign_in && rec.spent_refresh)
    }

    pub(crate) fn bot_id_for(&self, thread_id: &str) -> Option<String> {
        self.scope
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|s| s.bot_id(thread_id))
    }

    pub(crate) fn approval_origin_for(&self, thread_id: &str) -> goat2_contracts::ApprovalOrigin {
        self.scope
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|s| s.approval_origin(thread_id))
            .unwrap_or(goat2_contracts::ApprovalOrigin {
                thread_id: goat2_contracts::ThreadId::from(thread_id),
                parent_thread_id: None,
                bot_name: None,
                role: Some("agent".to_owned()),
                depth: 0,
            })
    }

    pub fn take_mobile_return_scheme(&self, state: &str) -> Option<String> {
        self.mobile_return_schemes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(state)
    }

    /// Registers a secret's 3 wire forms (raw, JSON-escaped, URL-encoded) in the global live
    /// redaction table under `slot_key`, replacing and zeroizing any prior guard for that slot.
    pub(crate) fn register_live_secret(&self, slot_key: &str, secret: &str) {
        if let Some(group) = goat2_secret_redaction::register_live_secret_variants(secret) {
            self.live_redaction_guards
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(slot_key.to_owned(), group);
        }
    }

    /// Drops and zeroizes exact live redaction guards for one `storage_key` without touching any
    /// other server or account whose name shares a prefix.
    pub(crate) fn clear_live_secrets_for_storage_key(&self, storage_key: &str) {
        let mut guards = self
            .live_redaction_guards
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guards.remove(&format!("oauth:{storage_key}:access"));
        guards.remove(&format!("oauth:{storage_key}:refresh"));
    }

    /// Drops and zeroizes live redaction guards for `server` and all of its `#account-*` slots
    /// using strict delimiter matching (`:` or `#account-`) so sibling servers like `gmail2` are untouched.
    pub(crate) fn clear_live_secrets_for_server_all(&self, server: &str) {
        let bare_prefix = format!("oauth:{server}:");
        let acct_prefix = format!("oauth:{server}#account-");
        self.live_redaction_guards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| !k.starts_with(&bare_prefix) && !k.starts_with(&acct_prefix));
    }

    /// Returns the active mid-tool OAuth challenge for `(server, account_id)` if it matches the
    /// server's currently configured HTTP URL and has not expired.
    pub fn pending_challenge(
        &self,
        server: &str,
        account_id: Option<&str>,
    ) -> Option<challenge::McpOAuthChallenge> {
        let settings = self.settings.get();
        let url = Self::http_url(&settings, server)?;
        let storage_key = goat2_contracts::oauth_storage_key(server, account_id);
        self.pending_challenges
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_for_url(&storage_key, &url, now_ms())
    }

    pub(crate) fn record_challenge(
        &self,
        server: &str,
        account_id: Option<&str>,
        server_url: &str,
        challenge: challenge::McpOAuthChallenge,
    ) {
        let storage_key = goat2_contracts::oauth_storage_key(server, account_id);
        self.pending_challenges
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(storage_key, server_url.to_owned(), challenge, now_ms());
    }

    pub(crate) fn clear_challenge(&self, storage_key: &str) {
        self.pending_challenges
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(storage_key);
    }

    pub(crate) fn clear_challenges_for_server(&self, server: &str) {
        self.pending_challenges
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove_server_all(server);
    }

    /// Clears any unreachable-endpoint discovery cooldown for `server`'s currently configured URL
    /// so an explicit retry or reconnect probes immediately.
    pub fn clear_discovery_cooldown(&self, server: &str) {
        let settings = self.settings.get();
        if let Some(url) = Self::http_url(&settings, server) {
            self.discovery_cooldown.clear(&url);
        }
    }

    /// Clears any unreachable-endpoint discovery cooldown for a specific `server_url`.
    pub fn clear_discovery_cooldown_for_url(&self, server_url: &str) {
        self.discovery_cooldown.clear(server_url);
    }

    /// Configures an explicit HTTPS SEP-991 CIMD client metadata URL override on this broker
    /// (preferred over `GOAT2_MCP_CIMD_URL` when set; non-HTTPS URLs are ignored).
    pub fn set_cimd_client_id_url(&self, url: Option<String>) {
        let valid = url.and_then(|raw| {
            let trimmed = raw.trim();
            if goat2_contracts::contains_unresolved_secret_placeholder(trimmed) {
                return None;
            }
            let parsed = url::Url::parse(trimmed).ok()?;
            (parsed.scheme() == "https" && parsed.host_str().is_some()).then(|| trimmed.to_owned())
        });
        *self
            .cimd_url_override
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = valid;
    }

    /// Overrides the dedicated SSE stream-open connect deadline for this broker.
    pub fn set_sse_connect_deadline(&self, deadline: std::time::Duration) {
        if !deadline.is_zero() {
            *self
                .sse_connect_deadline
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = deadline;
        }
    }

    pub(crate) fn sse_connect_deadline(&self) -> std::time::Duration {
        *self
            .sse_connect_deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Returns the remaining shared HTTP 429 backoff for `issuer`, checking both this broker and
    /// any attached `ConnectorService`.
    pub fn issuer_backoff_remaining(&self, issuer: &str) -> Option<std::time::Duration> {
        let local = self.issuer_backoff.remaining(issuer);
        let shared = self
            .connectors_service()
            .and_then(|svc| svc.issuer_backoff.remaining(issuer));
        match (local, shared) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    /// Records a shared per-issuer HTTP 429 backoff across all servers and connector accounts
    /// backed by `issuer`.
    pub(crate) fn record_issuer_429(
        &self,
        issuer: &str,
        retry_after: Option<std::time::Duration>,
    ) -> std::time::Duration {
        let wait = self.issuer_backoff.record_429(issuer, retry_after);
        if let Some(svc) = self.connectors_service() {
            svc.issuer_backoff.record_429(issuer, Some(wait));
        }
        wait
    }

    /// Clears shared HTTP 429 backoff for `issuer`.
    pub fn clear_issuer_backoff(&self, issuer: &str) -> bool {
        let local = self.issuer_backoff.clear(issuer);
        let shared = self
            .connectors_service()
            .is_some_and(|svc| svc.issuer_backoff.clear(issuer));
        local || shared
    }

    /// Clears all tracked per-issuer HTTP 429 backoffs on this broker and attached connector
    /// service.
    pub fn clear_all_issuer_backoffs(&self) {
        self.issuer_backoff.clear_all();
        if let Some(svc) = self.connectors_service() {
            svc.issuer_backoff.clear_all();
        }
    }

    /// Whether server is on, is reached over HTTP and has no Authorization header of its own.
    pub fn takes_sign_in(&self, server: &str) -> bool {
        !self.uses_static_header(server)
            && matches!(
                self.settings.get().mcp_servers.get(server),
                Some(McpServerConfig::Http { enabled: true, .. })
            )
    }

    /// The configured URL of HTTP server `name`.
    pub(crate) fn http_url(settings: &HostSettings, name: &str) -> Option<String> {
        match settings.mcp_servers.get(name)? {
            McpServerConfig::Http { url, .. } => Some(url.clone()),
            McpServerConfig::Stdio { .. } => None,
        }
    }

    /// One server's connection, metadata only.
    pub fn connection(&self, settings: &HostSettings, name: &str) -> McpOAuthConnection {
        let signed_out = |error| McpOAuthConnection {
            server: name.to_owned(),
            account_id: None,
            account_label: None,
            state: McpOAuthState::SignedOut,
            issuer: None,
            scopes: Vec::new(),
            client: None,
            expires_at_ms: None,
            updated_at_ms: None,
            error,
        };
        let Some(url) = Self::http_url(settings, name) else {
            return signed_out(Some(McpOAuthErrorCode::NotHttpServer));
        };
        if self.uses_static_header(name) {
            return signed_out(None);
        }
        let pending = self.pending_for(name);
        let mut conn = match self.store.load(name) {
            Ok(Some(rec)) if rec.resource_for(&url) => rec.connection(),
            Ok(_) => signed_out(None),
            Err(_) => signed_out(Some(McpOAuthErrorCode::Store)),
        };
        if pending {
            conn.state = McpOAuthState::Pending;
            conn.error = None;
        } else if conn.error.is_none() && conn.state != McpOAuthState::Connected {
            conn.error = self
                .sign_in_failures
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(name)
                .copied();
        }
        conn
    }

    /// Every configured HTTP server's connection.
    pub fn status(&self) -> McpOAuthStatusResponse {
        let settings = self.settings.get();
        McpOAuthStatusResponse {
            connections: settings
                .mcp_servers
                .iter()
                .filter(|(_, c)| matches!(c, McpServerConfig::Http { .. }))
                .map(|(name, _)| self.connection(&settings, name))
                .collect(),
            google_data_pending_purge: self
                .connectors_service()
                .map(|svc| svc.google_purges.unpurged())
                .unwrap_or_default(),
        }
    }
}

/// What limits a session on external servers: its bot's bindings, None for a thread without a bot.
pub(crate) struct SessionLimits {
    pub(crate) bindings: Option<goat2_contracts::BotConnectorBindings>,
}

/// Helper on stored records: a record is used only for the URL it was issued for.
trait RecordExt {
    fn resource_for(&self, url: &str) -> bool;
}

impl RecordExt for goat2_host_secrets::mcp_oauth_store::McpOAuthRecord {
    fn resource_for(&self, url: &str) -> bool {
        self.server_url == url
    }
}

#[cfg(test)]
mod placeholder_and_tombstone_tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use goat2_contracts::{
        McpOAuthErrorCode, McpOAuthLoginRequest, McpSecretInput, McpSecretSlot, McpServerConfig,
        McpServerInput, ProjectMcpServerEntry,
    };
    use goat2_host_gateway::approval_values::ApprovalValues;
    use goat2_host_gateway::mcp_servers::{McpServerStore, ResolveCallerContext, SkipReason};
    use goat2_host_secrets::mcp_oauth_store::McpOAuthTokenStore;
    use goat2_host_storage::SettingsStore;
    use serde_json::json;

    use super::{McpOAuthBroker, NetGuard, gateway_router};

    #[tokio::test]
    async fn unresolved_secret_placeholders_never_dial_and_tombstones_suppress_inherited() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let srv = tokio::spawn(async move {
            while listener.accept().await.is_ok() {
                accepts_srv.fetch_add(1, Ordering::SeqCst);
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let bad_url = format!("http://{addr}/${{MCP_TOKEN}}/mcp");
        settings
            .update(|s| {
                s.mcp_servers.insert(
                    "inherited".into(),
                    McpServerConfig::Http {
                        enabled: true,
                        url: format!("http://{addr}/mcp"),
                        headers: BTreeMap::new(),
                    },
                );
                s.mcp_servers.insert(
                    "bad-url".into(),
                    McpServerConfig::Http {
                        enabled: true,
                        url: bad_url.clone(),
                        headers: BTreeMap::new(),
                    },
                );
                s.mcp_servers.insert(
                    "bad-hdr".into(),
                    McpServerConfig::Http {
                        enabled: true,
                        url: format!("http://{addr}/mcp"),
                        headers: BTreeMap::from([(
                            "Authorization".into(),
                            McpSecretSlot::default(),
                        )]),
                    },
                );
            })
            .unwrap();
        let broker = Arc::new(McpOAuthBroker::new(
            McpOAuthTokenStore::open(dir.path()).unwrap(),
            settings.clone(),
            NetGuard::system(),
        ));

        let login_err = broker
            .begin_login(
                McpOAuthLoginRequest {
                    server: "bad-url".into(),
                    account_id: None,
                    account_label: None,
                    client_id: None,
                    scopes: None,
                    return_to_mobile_app: false,
                    mobile_scheme: None,
                },
                "http://127.0.0.1:8080/cb",
            )
            .await
            .unwrap_err();
        assert_eq!(login_err, McpOAuthErrorCode::InvalidRequest);

        let g_url = broker.mint_gateway_token("thr", "bad-url", &bad_url, &BTreeMap::new());
        let g_hdr = broker.mint_gateway_token(
            "thr",
            "bad-hdr",
            &format!("http://{addr}/mcp"),
            &BTreeMap::from([("Authorization".into(), "Bearer ${API_SECRET}".into())]),
        );
        let gw = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw.local_addr().unwrap();
        let router = gateway_router(broker);
        tokio::spawn(async move {
            let _ = axum::serve(gw, router).await;
        });
        for (name, tok) in [("bad-url", g_url), ("bad-hdr", g_hdr)] {
            let resp = reqwest::Client::new()
                .post(format!("http://{gw_addr}/mcp/gateway/{name}"))
                .header("authorization", format!("Bearer {tok}"))
                .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), 400);
            let body = resp.text().await.unwrap();
            assert!(
                body.contains("mcp_gateway_unresolved_placeholder") && !body.contains("SECRET")
            );
        }

        let store = McpServerStore::open(dir.path()).unwrap();
        assert!(
            store
                .upsert(
                    &settings,
                    "bad-input",
                    McpServerInput::Http {
                        enabled: true,
                        url: format!("http://{addr}/mcp"),
                        headers: BTreeMap::from([(
                            "Authorization".into(),
                            McpSecretInput::Value {
                                value: "Bearer ${ENV_TOKEN}".into(),
                            },
                        )]),
                    },
                )
                .is_err()
        );
        let bundle = store
            .resolve_for_driver_kind_with_project_overrides(
                "codex",
                &settings.get(),
                &BTreeMap::from([("inherited".into(), ProjectMcpServerEntry::Disabled)]),
                None,
                &Arc::new(ApprovalValues::default()),
                &BTreeSet::new(),
                &ResolveCallerContext::default(),
            )
            .await;
        assert!(
            bundle
                .servers
                .iter()
                .all(|s| s.name != "inherited" && s.name != "bad-url")
        );
        assert!(
            bundle
                .skipped
                .iter()
                .any(|s| s.name == "bad-url" && s.reason == SkipReason::InvalidConfig)
        );
        assert_eq!(accepts.load(Ordering::SeqCst), 0);
        srv.abort();
    }
}
