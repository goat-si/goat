//! Telegram channel manager: write-only `FileSecretStore` (`0600`) BYOB bot token storage, live
//! `getMe` verification, 1-Click Deep-Link Managed mode, fail-safe `remove_connection`, and
//! `BotChannelOp` lifecycle methods.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::{DateTime, Utc};
use goat2_contracts::{
    BOT_CHANNEL_BINDING_LIMIT, BotId, ChannelAttachmentCapability, ChannelAuthMode,
    ChannelBotBinding, ChannelConnectionConfig, ChannelConnectionMode, ChannelConnectionStatus,
    ChannelCredentialsInput, ChannelLinkedUserView, ChannelPingView, ChannelPlatform, ChannelScope,
    RuntimeMode, default_unlinked_runtime_mode_ceiling,
};

use crate::secrets::store::{FileSecretStore, SecretStore, StoreError};
use crate::slack::lease::{InMemoryControlLeaseBackend, LeaseError, SlackLeaseBackend};

use super::bot_api::{TelegramApiError, TelegramBotApiClient};
use super::config_store::{
    PersistedTelegramConnection, TelegramConfigStore, TelegramConfigStoreError,
    TelegramOutboxConfig,
};
use super::format::parse_chat_id;
pub use super::lease::{
    DEFAULT_TELEGRAM_LEASE_TTL_MS, TelegramLeaseCoordinator, TelegramLeaseState,
    telegram_connection_lease_key,
};
pub use super::manager_inbound::{
    AcceptedTelegramInput, TelegramAuthDenyReason, TelegramDedupKeys,
    TelegramInboundAttachmentMeta, TelegramInboundEvent, TelegramIngestOutcome,
    TelegramManagedAttachmentNotice, TelegramOutboxFlushReport,
};
use super::rate_limit::TelegramRateLimiter;
use super::{redact_telegram_error, telegram_bot_token_secret_name};

/// User-facing attachment capability note for `OAuthManaged` Telegram connections.
pub const MANAGED_ATTACHMENT_CAPABILITY_NOTE: &str =
    "Text & commands active. Add your own @BotFather token (BYOB) for direct file attachments.";

/// Structured inbound notice surfaced when a file arrives on an `OAuthManaged` Telegram connection.
pub const MANAGED_ATTACHMENT_INBOUND_NOTICE: &str = "File attachment metadata received (binary download unavailable in Managed mode). Add your own @BotFather token (BYOB) for direct file attachments.";

#[derive(Debug, Clone, Default)]
pub struct TelegramConfigureByobRequest {
    pub connection_id: Option<String>,
    pub enabled: bool,
    pub auth_mode: Option<ChannelAuthMode>,
    pub unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
    pub channel_scope: Option<ChannelScope>,
    pub allowed_scope_ids: Option<Vec<String>>,
    pub bot_bindings: Option<Vec<ChannelBotBinding>>,
    pub credentials: Option<ChannelCredentialsInput>,
}

#[derive(Debug, Clone)]
pub struct TelegramCompleteDeeplinkRequest {
    pub connection_id: Option<String>,
    pub chat_id: String,
    pub chat_title: Option<String>,
    pub bot_id: Option<String>,
    pub bot_username: Option<String>,
    pub target_bot_id: Option<BotId>,
    pub linked_external_user_id: Option<String>,
    pub linked_goat_account_id: Option<String>,
    pub now_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct TelegramUpdateRoutingRequest {
    pub connection_id: String,
    pub enabled: Option<bool>,
    pub auth_mode: Option<ChannelAuthMode>,
    pub unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
    pub channel_scope: Option<ChannelScope>,
    pub allowed_scope_ids: Option<Vec<String>>,
    pub bot_bindings: Option<Vec<ChannelBotBinding>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramRemovedConnection {
    pub connection_id: String,
    pub remote_revoke_warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramUnlinkResult {
    pub unlinked: bool,
    pub purged_outbox_count: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum TelegramManagerError {
    #[error("invalid telegram connection_id: {0}")]
    InvalidConnectionId(String),
    #[error("telegram connection not found: {0}")]
    ConnectionNotFound(String),
    #[error("telegram connection is disabled: {0}")]
    ConnectionDisabled(String),
    #[error("missing telegram bot token for {0}")]
    MissingBotToken(String),
    #[error("invalid telegram bot token or verification failed: {0}")]
    InvalidToken(String),
    #[error("invalid telegram bot bindings: {0}")]
    InvalidBotBindings(String),
    #[error("invalid telegram request: {0}")]
    InvalidInput(String),
    #[error(transparent)]
    Lease(#[from] LeaseError),
    #[error(transparent)]
    Store(#[from] TelegramConfigStoreError),
    #[error(transparent)]
    Api(#[from] TelegramApiError),
    #[error("secret store error ({0})")]
    SecretStore(&'static str),
}

impl From<StoreError> for TelegramManagerError {
    fn from(err: StoreError) -> Self {
        Self::SecretStore(err.kind())
    }
}

#[derive(Debug, Clone)]
pub(super) struct StoredTelegramConnection {
    pub(super) persisted: PersistedTelegramConnection,
    pub(super) status: ChannelConnectionStatus,
    pub(super) tools: Arc<super::tools_scope::ToolSession>,
    pub(super) has_tool_token: bool,
}

/// Manages Telegram connections, BYOB `FileSecretStore` (`0600`) tokens, single-leader leases,
/// rate limiting, two-phase inbound admission, and fenced outbox delivery.
pub struct TelegramChannelManager {
    secret_store: Arc<dyn SecretStore>,
    pub(super) store: Arc<TelegramConfigStore>,
    pub(super) leases: Arc<TelegramLeaseCoordinator>,
    pub(super) api: TelegramBotApiClient,
    pub(super) rate_limiter: Arc<TelegramRateLimiter>,
    pub(super) connections: Mutex<BTreeMap<String, StoredTelegramConnection>>,
}

impl TelegramChannelManager {
    pub fn open_at(
        state_dir: impl AsRef<Path>,
        secrets_dir: impl AsRef<Path>,
        lease_backend: Arc<dyn SlackLeaseBackend>,
    ) -> Result<Self, TelegramManagerError> {
        let sqlite_path = state_dir.as_ref().join("state.sqlite");
        let secret_store: Arc<dyn SecretStore> =
            Arc::new(FileSecretStore::open(secrets_dir.as_ref().to_path_buf())?);
        let store = Arc::new(TelegramConfigStore::open(&sqlite_path)?);
        Self::from_parts(
            secret_store,
            store,
            lease_backend,
            TelegramBotApiClient::default(),
        )
    }

    pub fn from_parts(
        secret_store: Arc<dyn SecretStore>,
        store: Arc<TelegramConfigStore>,
        lease_backend: Arc<dyn SlackLeaseBackend>,
        api: TelegramBotApiClient,
    ) -> Result<Self, TelegramManagerError> {
        let max_fence = store.max_observed_fence()?;
        lease_backend.seed_min_fence(max_fence);
        let leases = Arc::new(TelegramLeaseCoordinator::new(lease_backend));

        let mut restored = BTreeMap::new();
        for persisted in store.load_all_connections()? {
            let status = if persisted.enabled {
                ChannelConnectionStatus::Reconnecting
            } else {
                ChannelConnectionStatus::Disabled
            };
            let has_tool_token = persisted.mode == ChannelConnectionMode::Byob
                && secret_store
                    .get(&telegram_bot_token_secret_name(&persisted.connection_id))
                    .ok()
                    .flatten()
                    .is_some_and(|bytes| {
                        std::str::from_utf8(&bytes).is_ok_and(|s| {
                            super::tools_transport::usable_token(
                                s.trim(),
                                persisted.bot_id.as_deref(),
                            )
                        })
                    });
            restored.insert(
                persisted.connection_id.clone(),
                StoredTelegramConnection {
                    persisted,
                    status,
                    tools: Default::default(),
                    has_tool_token,
                },
            );
        }
        Ok(Self {
            secret_store,
            store,
            leases,
            api,
            rate_limiter: Arc::new(TelegramRateLimiter::default()),
            connections: Mutex::new(restored),
        })
    }

    pub fn open_in_memory(
        secrets_dir: impl AsRef<Path>,
        api: TelegramBotApiClient,
        outbox_config: TelegramOutboxConfig,
    ) -> Result<Self, TelegramManagerError> {
        let secret_store: Arc<dyn SecretStore> =
            Arc::new(FileSecretStore::open(secrets_dir.as_ref().to_path_buf())?);
        let store = Arc::new(TelegramConfigStore::open_in_memory_with_outbox_config(
            outbox_config,
        )?);
        let lease_backend: Arc<dyn SlackLeaseBackend> =
            Arc::new(InMemoryControlLeaseBackend::new());
        Self::from_parts(secret_store, store, lease_backend, api)
    }

    pub fn with_api_client(mut self, api: TelegramBotApiClient) -> Self {
        self.api = api;
        self
    }

    pub fn store(&self) -> &Arc<TelegramConfigStore> {
        &self.store
    }

    pub fn leases(&self) -> &Arc<TelegramLeaseCoordinator> {
        &self.leases
    }

    pub fn api(&self) -> &TelegramBotApiClient {
        &self.api
    }

    pub fn rate_limiter(&self) -> &Arc<TelegramRateLimiter> {
        &self.rate_limiter
    }

    pub fn list_connections(&self) -> Result<Vec<ChannelConnectionConfig>, TelegramManagerError> {
        let snapshot: Vec<StoredTelegramConnection> = self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        snapshot
            .iter()
            .map(|item| self.build_public_config(item))
            .collect()
    }

    pub fn get_connection(
        &self,
        connection_id: &str,
    ) -> Result<Option<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>)>, TelegramManagerError>
    {
        let stored = self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(connection_id)
            .cloned();
        let Some(stored) = stored else {
            return Ok(None);
        };
        let cfg = self.build_public_config(&stored)?;
        let links = self
            .store
            .list_linked_users(connection_id)?
            .into_iter()
            .map(|l| ChannelLinkedUserView {
                external_user_id: l.external_user_id,
                external_scope_id: stored.persisted.chat_id.clone(),
                goat_account_id: l.account_id,
                linked_at: ms_to_rfc3339(l.linked_at_ms),
                display_name: l.display_name,
            })
            .collect();
        Ok(Some((cfg, links)))
    }

    /// Configures or updates a BYOB Telegram connection. Performs live `getMe` verification BEFORE
    /// persisting credentials or SQLite config so invalid tokens are never stored.
    pub async fn configure_byob(
        &self,
        req: TelegramConfigureByobRequest,
    ) -> Result<ChannelConnectionConfig, TelegramManagerError> {
        let connection_id = match req.connection_id.as_deref() {
            Some(id) => validate_connection_id(id)?.to_owned(),
            None => format!("telegram-{}", uuid::Uuid::new_v4().simple()),
        };
        if let Some(ref bindings) = req.bot_bindings {
            validate_bot_bindings(bindings)?;
        }

        let existing = self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&connection_id)
            .cloned();

        let clear = req
            .credentials
            .as_ref()
            .is_some_and(|c| c.clear_credentials);
        let supplied_token = req
            .credentials
            .as_ref()
            .and_then(|c| c.bot_token.as_ref())
            .map(|s| s.as_str().trim().to_owned())
            .filter(|s| !s.is_empty());

        let token_to_verify = if let Some(tok) = supplied_token.clone() {
            Some(tok)
        } else if clear {
            None
        } else {
            self.load_bot_token(&connection_id)?
        };

        let verified = match token_to_verify.as_deref() {
            Some(tok) => Some(self.api.get_me(tok).await.map_err(|err| {
                TelegramManagerError::InvalidToken(redact_telegram_error(&err.to_string(), &[tok]))
            })?),
            None if req.enabled => {
                return Err(TelegramManagerError::MissingBotToken(connection_id));
            }
            None => None,
        };

        let secret_name = telegram_bot_token_secret_name(&connection_id);
        if clear && supplied_token.is_none() {
            self.secret_store.remove(&secret_name)?;
        } else if let Some(tok) = supplied_token {
            self.secret_store.set(&secret_name, tok.as_bytes())?;
        }

        let prev = existing.as_ref().map(|e| &e.persisted);
        // A connection id is reusable. Never carry a managed chat or another
        // Telegram bot's explicit targets over to a new bot.
        let same_bot = prev.filter(|p| {
            p.mode == ChannelConnectionMode::Byob
                && verified
                    .as_ref()
                    .is_none_or(|v| p.bot_id.as_deref() == Some(&v.bot_id.to_string()))
        });
        let persisted = PersistedTelegramConnection {
            connection_id: connection_id.clone(),
            mode: ChannelConnectionMode::Byob,
            enabled: req.enabled,
            bot_id: verified
                .as_ref()
                .map(|v| v.bot_id.to_string())
                .or_else(|| prev.and_then(|p| p.bot_id.clone())),
            bot_username: verified
                .as_ref()
                .map(|v| v.username.clone())
                .filter(|u| !u.is_empty())
                .or_else(|| same_bot.and_then(|p| p.bot_username.clone())),
            chat_id: None,
            chat_title: None,
            auth_mode: req
                .auth_mode
                .or_else(|| prev.map(|p| p.auth_mode))
                .unwrap_or(ChannelAuthMode::Linked),
            unlinked_runtime_mode_ceiling: req
                .unlinked_runtime_mode_ceiling
                .or_else(|| prev.map(|p| p.unlinked_runtime_mode_ceiling.clone()))
                .unwrap_or_else(default_unlinked_runtime_mode_ceiling),
            channel_scope: req
                .channel_scope
                .or_else(|| prev.map(|p| p.channel_scope))
                .unwrap_or(ChannelScope::All),
            allowed_scope_ids: req
                .allowed_scope_ids
                .or_else(|| prev.map(|p| p.allowed_scope_ids.clone()))
                .unwrap_or_default(),
            bot_bindings: req
                .bot_bindings
                .or_else(|| same_bot.map(|p| p.bot_bindings.clone()))
                .unwrap_or_default(),
            polling_offset: prev.map_or(0, |p| p.polling_offset),
            last_error: None,
            remote_revoke_warning: None,
        };
        let status = if req.enabled {
            ChannelConnectionStatus::Connected
        } else {
            ChannelConnectionStatus::Disabled
        };
        self.store.upsert_connection(&persisted)?;
        let has_tool_token = token_to_verify.as_deref().is_some_and(|token| {
            super::tools_transport::usable_token(token, persisted.bot_id.as_deref())
        });
        let stored = StoredTelegramConnection {
            persisted,
            status,
            tools: Default::default(),
            has_tool_token,
        };
        self.connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(connection_id, stored.clone());
        self.build_public_config(&stored)
    }

    /// Bot API 9.6 Managed Bots flow: retrieves the newly created managed bot's token via
    /// `getManagedBotToken` using the manager bot token, validates it with `getMe`, and persists
    /// it as an independent BYOB connection (never logging or exposing either token on error).
    pub async fn provision_managed_bot(
        &self,
        manager_bot_token: &str,
        managed_bot_user_id: i64,
        connection_id: Option<String>,
    ) -> Result<ChannelConnectionConfig, TelegramManagerError> {
        self.provision_managed_bot_for_owner(
            manager_bot_token,
            managed_bot_user_id,
            connection_id,
            None,
            0,
        )
        .await
    }

    /// Bot API 9.6 Managed Bots flow with optional automatic owner-user linking so the creator can
    /// Provisions a Telegram Bot API 9.6 Managed Bot (token fetched via `getManagedBotToken`),
    /// saves it as an enabled BYOB connection, and links the verified parent-connection user
    /// preserving their `account_id` and `runtime_mode_ceiling` (never escalating privileges).
    pub async fn provision_managed_bot_for_owner(
        &self,
        manager_bot_token: &str,
        managed_bot_user_id: i64,
        connection_id: Option<String>,
        verified_link: Option<(&str, &str, RuntimeMode)>,
        now_ms: u64,
    ) -> Result<ChannelConnectionConfig, TelegramManagerError> {
        let managed_token = self
            .api
            .get_managed_bot_token(manager_bot_token, managed_bot_user_id)
            .await
            .map_err(|err| {
                TelegramManagerError::InvalidToken(redact_telegram_error(
                    &err.to_string(),
                    &[manager_bot_token],
                ))
            })?;
        let cfg = self
            .configure_byob(TelegramConfigureByobRequest {
                connection_id,
                enabled: true,
                auth_mode: None,
                unlinked_runtime_mode_ceiling: None,
                channel_scope: None,
                allowed_scope_ids: None,
                bot_bindings: None,
                credentials: Some(goat2_contracts::ChannelCredentialsInput {
                    app_token: None,
                    bot_token: Some(goat2_contracts::SecretPlaintext::new(managed_token)),
                    signing_secret: None,
                    user_token: None,
                    public_key: None,
                    clear_credentials: false,
                }),
            })
            .await?;
        if let Some((uid, account_id, ceiling)) = verified_link {
            let uid = uid.trim();
            if !uid.is_empty() {
                self.auto_link_verified_user(&cfg.connection_id, uid, account_id, ceiling, now_ms)?;
            }
        }
        Ok(cfg)
    }

    /// Links a verified Telegram user on `connection_id` with an explicit `account_id` and
    /// `runtime_mode_ceiling` copied from a verified parent-connection link.
    pub fn auto_link_verified_user(
        &self,
        connection_id: &str,
        external_user_id: &str,
        account_id: &str,
        runtime_mode_ceiling: RuntimeMode,
        now_ms: u64,
    ) -> Result<(), TelegramManagerError> {
        self.ensure_exists(connection_id)?;
        self.store.link_user(
            connection_id,
            external_user_id,
            account_id,
            runtime_mode_ceiling,
            None,
            now_ms,
        )?;
        Ok(())
    }

    /// Marks a connection as `Error` with a redacted `last_error` (e.g., 409 polling conflict).
    pub fn record_runtime_error(
        &self,
        connection_id: &str,
        raw_error: &str,
        extra_secrets: &[&str],
    ) -> Result<(), TelegramManagerError> {
        let redacted = redact_telegram_error(raw_error, extra_secrets);
        let updated = {
            let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            let entry = map.get_mut(connection_id).ok_or_else(|| {
                TelegramManagerError::ConnectionNotFound(connection_id.to_owned())
            })?;
            entry.status = ChannelConnectionStatus::Error;
            entry.persisted.last_error = Some(redacted);
            entry.persisted.clone()
        };
        self.store.upsert_connection(&updated)?;
        Ok(())
    }

    /// Completes 1-Click Deep-Link Managed onboarding (`mode = OAuthManaged`, 0 local bot token).
    pub fn complete_deeplink_managed(
        &self,
        req: TelegramCompleteDeeplinkRequest,
    ) -> Result<ChannelConnectionConfig, TelegramManagerError> {
        let chat_id = req.chat_id.trim();
        parse_chat_id(chat_id).map_err(|e| TelegramManagerError::InvalidInput(e.to_string()))?;
        let connection_id = match req.connection_id.as_deref() {
            Some(id) => validate_connection_id(id)?.to_owned(),
            None => format!("telegram-managed-{}", uuid::Uuid::new_v4().simple()),
        };

        let existing = self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&connection_id)
            .cloned();
        let prev = existing.as_ref().map(|e| &e.persisted);

        let same_chat = prev.filter(|p| {
            p.mode == ChannelConnectionMode::OAuthManaged && p.chat_id.as_deref() == Some(chat_id)
        });
        let mut bot_bindings = same_chat
            .map(|p| p.bot_bindings.clone())
            .unwrap_or_default();
        if let Some(bot_id) = req.target_bot_id
            && !bot_bindings.iter().any(|b| b.scope_id == chat_id)
        {
            bot_bindings.push(ChannelBotBinding {
                scope_id: chat_id.to_owned(),
                bot_id,
                label: req.chat_title.clone(),
            });
            validate_bot_bindings(&bot_bindings)?;
        }

        let numeric_bot_id = req
            .bot_id
            .as_deref()
            .map(str::trim)
            .filter(|s| s.parse::<i64>().is_ok_and(|id| id > 0))
            .map(str::to_owned);
        let persisted = PersistedTelegramConnection {
            connection_id: connection_id.clone(),
            mode: ChannelConnectionMode::OAuthManaged,
            enabled: true,
            bot_id: numeric_bot_id.or_else(|| same_chat.and_then(|p| p.bot_id.clone())),
            bot_username: req
                .bot_username
                .or_else(|| same_chat.and_then(|p| p.bot_username.clone())),
            chat_id: Some(chat_id.to_owned()),
            chat_title: req
                .chat_title
                .or_else(|| same_chat.and_then(|p| p.chat_title.clone())),
            auth_mode: prev.map_or(ChannelAuthMode::Linked, |p| p.auth_mode),
            unlinked_runtime_mode_ceiling: prev
                .map(|p| p.unlinked_runtime_mode_ceiling.clone())
                .unwrap_or_else(default_unlinked_runtime_mode_ceiling),
            channel_scope: prev.map_or(ChannelScope::All, |p| p.channel_scope),
            allowed_scope_ids: prev
                .map(|p| p.allowed_scope_ids.clone())
                .unwrap_or_default(),
            bot_bindings,
            polling_offset: prev.map_or(0, |p| p.polling_offset),
            last_error: None,
            remote_revoke_warning: None,
        };
        self.store.upsert_connection(&persisted)?;

        if let (Some(ext_uid), Some(acc_id)) = (
            req.linked_external_user_id.as_deref(),
            req.linked_goat_account_id.as_deref(),
        ) {
            self.store.link_user(
                &connection_id,
                ext_uid,
                acc_id,
                RuntimeMode::FullAccess,
                None,
                req.now_ms,
            )?;
        }

        let stored = StoredTelegramConnection {
            persisted,
            status: ChannelConnectionStatus::Connected,
            tools: Default::default(),
            has_tool_token: false,
        };
        self.connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(connection_id, stored.clone());
        self.build_public_config(&stored)
    }

    pub fn update_routing(
        &self,
        req: TelegramUpdateRoutingRequest,
    ) -> Result<ChannelConnectionConfig, TelegramManagerError> {
        if let Some(ref bindings) = req.bot_bindings {
            validate_bot_bindings(bindings)?;
        }
        let updated = {
            let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            let entry = map.get_mut(&req.connection_id).ok_or_else(|| {
                TelegramManagerError::ConnectionNotFound(req.connection_id.clone())
            })?;
            entry.tools = Default::default();
            if let Some(enabled) = req.enabled {
                entry.persisted.enabled = enabled;
                entry.status = if enabled {
                    ChannelConnectionStatus::Connected
                } else {
                    ChannelConnectionStatus::Disabled
                };
            }
            if let Some(auth_mode) = req.auth_mode {
                entry.persisted.auth_mode = auth_mode;
            }
            if let Some(ceiling) = req.unlinked_runtime_mode_ceiling {
                entry.persisted.unlinked_runtime_mode_ceiling = ceiling;
            }
            if let Some(scope) = req.channel_scope {
                entry.persisted.channel_scope = scope;
            }
            if let Some(allowed) = req.allowed_scope_ids {
                entry.persisted.allowed_scope_ids = allowed;
            }
            if let Some(bindings) = req.bot_bindings {
                entry.persisted.bot_bindings = bindings;
            }
            entry.clone()
        };
        self.store.upsert_connection(&updated.persisted)?;
        self.build_public_config(&updated)
    }

    pub async fn test_ping(
        &self,
        connection_id: &str,
    ) -> Result<(ChannelPingView, ChannelConnectionConfig), TelegramManagerError> {
        let stored = self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(connection_id)
            .cloned()
            .ok_or_else(|| TelegramManagerError::ConnectionNotFound(connection_id.to_owned()))?;

        let started = Instant::now();
        let (ok, ready, status, message, bot_handle, last_error) = match stored.persisted.mode {
            ChannelConnectionMode::Byob => match self.load_bot_token(connection_id)? {
                Some(tok) => match self.api.get_me(&tok).await {
                    Ok(identity) => (
                        true,
                        stored.persisted.enabled,
                        if stored.persisted.enabled {
                            ChannelConnectionStatus::Connected
                        } else {
                            ChannelConnectionStatus::Disabled
                        },
                        format!("Verified @{}", identity.username),
                        Some(identity.username),
                        None,
                    ),
                    Err(err) => {
                        let redacted = redact_telegram_error(&err.to_string(), &[&tok]);
                        (
                            false,
                            false,
                            ChannelConnectionStatus::Error,
                            redacted.clone(),
                            stored.persisted.bot_username.clone(),
                            Some(redacted),
                        )
                    }
                },
                None => (
                    false,
                    false,
                    ChannelConnectionStatus::Error,
                    "Missing Telegram bot token".into(),
                    stored.persisted.bot_username.clone(),
                    Some("Missing Telegram bot token".into()),
                ),
            },
            ChannelConnectionMode::OAuthManaged => {
                let bound = stored.persisted.chat_id.is_some();
                let ready = stored.persisted.enabled && bound;
                let st = if !stored.persisted.enabled {
                    ChannelConnectionStatus::Disabled
                } else if bound {
                    ChannelConnectionStatus::Connected
                } else {
                    ChannelConnectionStatus::Error
                };
                let msg = if ready {
                    "Managed Telegram deep-link bridge ready".into()
                } else if !bound {
                    "Managed Telegram chat binding incomplete".into()
                } else {
                    "Telegram connection disabled".into()
                };
                (
                    bound,
                    ready,
                    st,
                    msg,
                    stored.persisted.bot_username.clone(),
                    None,
                )
            }
        };
        let latency_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

        let updated = {
            let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            let entry = map.get_mut(connection_id).ok_or_else(|| {
                TelegramManagerError::ConnectionNotFound(connection_id.to_owned())
            })?;
            entry.status = status;
            entry.persisted.last_error = last_error;
            if let Some(ref handle) = bot_handle {
                entry.persisted.bot_username = Some(handle.clone());
            }
            entry.clone()
        };
        self.store.upsert_connection(&updated.persisted)?;
        let cfg = self.build_public_config(&updated)?;
        let ping = ChannelPingView {
            ok,
            ready,
            status,
            message,
            external_scope_id: updated.persisted.chat_id.clone(),
            display_name: updated
                .persisted
                .chat_title
                .clone()
                .or_else(|| updated.persisted.bot_username.clone()),
            bot_handle,
            latency_ms: Some(latency_ms),
        };
        Ok((ping, cfg))
    }

    pub fn reconnect(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        now_ms: u64,
    ) -> Result<(ChannelConnectionConfig, TelegramLeaseState), TelegramManagerError> {
        let lease = self
            .leases
            .acquire(connection_id, holder_machine_id, now_ms)?;
        let _ =
            self.store
                .mark_stale_in_flight_ambiguous(connection_id, lease.lease_seq, now_ms)?;
        let updated = {
            let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            let entry = map.get_mut(connection_id).ok_or_else(|| {
                TelegramManagerError::ConnectionNotFound(connection_id.to_owned())
            })?;
            entry.persisted.enabled = true;
            entry.persisted.last_error = None;
            entry.status = ChannelConnectionStatus::Connected;
            entry.clone()
        };
        self.store.upsert_connection(&updated.persisted)?;
        Ok((self.build_public_config(&updated)?, lease))
    }

    pub fn disconnect(
        &self,
        connection_id: &str,
        holder_machine_id: Option<&str>,
        lease_seq: Option<u64>,
        now_ms: u64,
    ) -> Result<ChannelConnectionConfig, TelegramManagerError> {
        if let (Some(holder), Some(seq)) = (holder_machine_id, lease_seq) {
            let _ = self.leases.release(connection_id, holder, seq, now_ms);
        }
        let updated = {
            let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            let entry = map.get_mut(connection_id).ok_or_else(|| {
                TelegramManagerError::ConnectionNotFound(connection_id.to_owned())
            })?;
            entry.tools = Default::default();
            entry.persisted.enabled = false;
            entry.status = ChannelConnectionStatus::Disabled;
            entry.clone()
        };
        self.store.upsert_connection(&updated.persisted)?;
        self.build_public_config(&updated)
    }

    /// Fail-safe local removal + optional remote bridge/webhook unbind. Local purge ALWAYS
    /// succeeds immediately; a remote unbind error becomes a redacted `remote_revoke_warning`.
    pub async fn remove_connection<F, Fut>(
        &self,
        connection_id: &str,
        holder_machine_id: Option<&str>,
        lease_seq: Option<u64>,
        now_ms: u64,
        remote_unbind: F,
    ) -> Result<TelegramRemovedConnection, TelegramManagerError>
    where
        F: FnOnce(&str, Option<&str>) -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        let existing = self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(connection_id)
            .ok_or_else(|| TelegramManagerError::ConnectionNotFound(connection_id.to_owned()))?;

        if let (Some(holder), Some(seq)) = (holder_machine_id, lease_seq) {
            let _ = self.leases.release(connection_id, holder, seq, now_ms);
        }
        let prev_token = self.load_bot_token(connection_id).ok().flatten();
        self.secret_store
            .remove(&telegram_bot_token_secret_name(connection_id))?;
        self.store.delete_connection_cascade(connection_id)?;

        let remote_revoke_warning =
            match remote_unbind(connection_id, existing.persisted.chat_id.as_deref()).await {
                Ok(()) => None,
                Err(err) => {
                    let extra: Vec<&str> = prev_token.as_deref().into_iter().collect();
                    Some(redact_telegram_error(&err, &extra))
                }
            };
        Ok(TelegramRemovedConnection {
            connection_id: connection_id.to_owned(),
            remote_revoke_warning,
        })
    }

    pub(super) fn ensure_exists(&self, connection_id: &str) -> Result<(), TelegramManagerError> {
        if self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(connection_id)
        {
            Ok(())
        } else {
            Err(TelegramManagerError::ConnectionNotFound(
                connection_id.to_owned(),
            ))
        }
    }

    pub fn load_bot_token(
        &self,
        connection_id: &str,
    ) -> Result<Option<String>, TelegramManagerError> {
        let Some(bytes) = self
            .secret_store
            .get(&telegram_bot_token_secret_name(connection_id))?
        else {
            return Ok(None);
        };
        let value = String::from_utf8(bytes).map_err(|_| {
            TelegramManagerError::InvalidToken(
                "stored telegram bot token is not valid UTF-8".into(),
            )
        })?;
        let trimmed = value.trim();
        Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
    }

    pub(super) fn build_public_config(
        &self,
        stored: &StoredTelegramConnection,
    ) -> Result<ChannelConnectionConfig, TelegramManagerError> {
        let has_bot_token = match stored.persisted.mode {
            ChannelConnectionMode::Byob => self
                .secret_store
                .get(&telegram_bot_token_secret_name(
                    &stored.persisted.connection_id,
                ))?
                .is_some_and(|b| !b.is_empty()),
            ChannelConnectionMode::OAuthManaged => false,
        };
        let attachment_capability = match stored.persisted.mode {
            ChannelConnectionMode::Byob => ChannelAttachmentCapability {
                inbound_direct: true,
                outbound_direct: true,
                note: None,
            },
            ChannelConnectionMode::OAuthManaged => ChannelAttachmentCapability {
                inbound_direct: false,
                outbound_direct: false,
                note: Some(MANAGED_ATTACHMENT_CAPABILITY_NOTE.to_owned()),
            },
        };
        Ok(ChannelConnectionConfig {
            connection_id: stored.persisted.connection_id.clone(),
            platform: ChannelPlatform::Telegram,
            mode: stored.persisted.mode,
            enabled: stored.persisted.enabled,
            status: stored.status,
            display_name: stored
                .persisted
                .chat_title
                .clone()
                .or_else(|| stored.persisted.bot_username.clone()),
            external_scope_id: stored.persisted.chat_id.clone(),
            bot_handle: stored.persisted.bot_username.clone(),
            has_app_token: false,
            has_bot_token,
            has_user_token: false,
            has_signing_secret: false,
            has_public_key: false,
            auth_mode: stored.persisted.auth_mode,
            unlinked_runtime_mode_ceiling: stored.persisted.unlinked_runtime_mode_ceiling.clone(),
            channel_scope: stored.persisted.channel_scope,
            allowed_scope_ids: stored.persisted.allowed_scope_ids.clone(),
            bot_bindings: stored.persisted.bot_bindings.clone(),
            attachment_capability,
            last_error: stored.persisted.last_error.clone(),
            remote_revoke_warning: stored.persisted.remote_revoke_warning.clone(),
            scope_report: None,
        })
    }
}

fn validate_connection_id(raw: &str) -> Result<&str, TelegramManagerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains(['/', '\\', '\0'])
        || trimmed.contains("..")
        || trimmed.len() > 128
    {
        return Err(TelegramManagerError::InvalidConnectionId(raw.to_owned()));
    }
    Ok(trimmed)
}

fn validate_bot_bindings(bindings: &[ChannelBotBinding]) -> Result<(), TelegramManagerError> {
    if bindings.len() > BOT_CHANNEL_BINDING_LIMIT {
        return Err(TelegramManagerError::InvalidBotBindings(format!(
            "binding count {} exceeds limit {BOT_CHANNEL_BINDING_LIMIT}",
            bindings.len()
        )));
    }
    let mut seen = BTreeSet::new();
    for b in bindings {
        let scope = b.scope_id.trim();
        if scope.is_empty() {
            return Err(TelegramManagerError::InvalidBotBindings(
                "bot binding scope_id must be non-empty".into(),
            ));
        }
        if b.bot_id.as_str().trim().is_empty() {
            return Err(TelegramManagerError::InvalidBotBindings(format!(
                "bot binding for {scope} has empty bot_id"
            )));
        }
        if !seen.insert(scope.to_owned()) {
            return Err(TelegramManagerError::InvalidBotBindings(format!(
                "duplicate bot binding for scope {scope}"
            )));
        }
    }
    Ok(())
}

pub(super) fn ms_to_rfc3339(ms: u64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms.min(i64::MAX as u64) as i64)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_owned())
}
