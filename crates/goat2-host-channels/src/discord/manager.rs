//! `DiscordChannelManager`: connection lifecycle (BYOB & OAuth Managed), write-only secret
//! storage, fail-safe removal with remote bridge unbind, link codes with 5-attempt lockout,
//! and scope listing. Two-phase inbound admission and outbox flushing live in `manager_inbound.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use goat2_contracts::{
    BOT_CHANNEL_BINDING_LIMIT, BotId, ChannelAuthMode, ChannelBotBinding, ChannelConnectionConfig,
    ChannelConnectionMode, ChannelConnectionStatus, ChannelLinkedUserView, ChannelPingView,
    ChannelPlatform, ChannelScope, RuntimeMode, default_unlinked_runtime_mode_ceiling,
};

use crate::secrets::store::{FileSecretStore, SecretStore, StoreError};

use super::config_store::{DiscordStateStore, DiscordStoreError, PersistedDiscordConnection};
pub use super::manager_inbound::{
    AcceptedDiscordInput, DiscordAuthDenyReason, DiscordBotCatalog, DiscordDedupKeys,
    DiscordInboundEvent, DiscordIngestOutcome, build_conversation_key,
};
use super::rest::DiscordApiClient;
use super::{
    DiscordLeaseBackend, DiscordLeaseCoordinator, DiscordLeaseError, DiscordLeaseState,
    SecretToken, attachment_capability_for_mode, bot_token_secret_name, public_key_secret_name,
    redact_discord_error,
};

/// Optional bridge unbind hook invoked during [`DiscordChannelManager::remove_connection`].
#[async_trait]
pub trait DiscordBridgeUnbinder: Send + Sync {
    async fn unbind_guild(&self, connection_id: &str, guild_id: &str) -> Result<(), String>;
}

/// Request to configure (or update) a Discord BYOB Bot Token connection.
#[derive(Clone, Default)]
pub struct DiscordConfigureByobRequest {
    pub connection_id: String,
    pub enabled: bool,
    pub bot_token: Option<String>,
    pub public_key: Option<String>,
    pub clear_credentials: bool,
    pub guild_id: Option<String>,
    pub guild_name: Option<String>,
    pub auth_mode: Option<ChannelAuthMode>,
    pub unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
    pub channel_scope: Option<ChannelScope>,
    pub allowed_scope_ids: Option<Vec<String>>,
    pub bot_bindings: Option<Vec<ChannelBotBinding>>,
}

impl std::fmt::Debug for DiscordConfigureByobRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordConfigureByobRequest")
            .field("connection_id", &self.connection_id)
            .field("enabled", &self.enabled)
            .field("has_bot_token", &self.bot_token.is_some())
            .field("has_public_key", &self.public_key.is_some())
            .field("clear_credentials", &self.clear_credentials)
            .field("guild_id", &self.guild_id)
            .finish()
    }
}

/// Request to complete a 1-Click OAuth2 Managed Discord connection (non-secret metadata only).
#[derive(Debug, Clone, Default)]
pub struct DiscordCompleteOAuthRequest {
    pub connection_id: String,
    pub guild_id: String,
    pub guild_name: Option<String>,
    pub bot_user_id: Option<String>,
    pub bot_handle: Option<String>,
    pub target_bot_id: Option<BotId>,
    pub linked_external_user_id: Option<String>,
    pub linked_external_username: Option<String>,
    pub linked_goat_account_id: Option<String>,
    pub now_ms: u64,
}

/// Request to update routing and access-control fields on an existing Discord connection.
#[derive(Debug, Clone, Default)]
pub struct DiscordUpdateRoutingRequest {
    pub connection_id: String,
    pub enabled: Option<bool>,
    pub auth_mode: Option<ChannelAuthMode>,
    pub unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
    pub channel_scope: Option<ChannelScope>,
    pub allowed_scope_ids: Option<Vec<String>>,
    pub bot_bindings: Option<Vec<ChannelBotBinding>>,
}

/// Result of [`DiscordChannelManager::remove_connection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordRemoveResult {
    pub connection_id: String,
    pub remote_revoke_warning: Option<String>,
}

/// Result of [`DiscordChannelManager::unlink_user`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordUnlinkResult {
    pub removed: bool,
    pub purged_outbox_rows: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum DiscordManagerError {
    #[error("invalid discord connection_id: {0}")]
    InvalidConnectionId(String),
    #[error("discord connection not found: {0}")]
    ConnectionNotFound(String),
    #[error("discord connection is disabled: {0}")]
    ConnectionDisabled(String),
    #[error("missing required discord credentials for {connection_id}: {missing}")]
    MissingCredentials {
        connection_id: String,
        missing: &'static str,
    },
    #[error("invalid discord bot token: {0}")]
    InvalidToken(String),
    #[error("invalid discord bot binding: {0}")]
    InvalidBinding(String),
    #[error("invalid discord input: {0}")]
    InvalidInput(String),
    #[error("discord API error: {0}")]
    Api(String),
    #[error(transparent)]
    Store(#[from] DiscordStoreError),
    #[error(transparent)]
    Lease(#[from] DiscordLeaseError),
    #[error("secret store error ({0})")]
    SecretStore(&'static str),
}

impl From<StoreError> for DiscordManagerError {
    fn from(err: StoreError) -> Self {
        Self::SecretStore(err.kind())
    }
}

/// Manages all Discord connections, secrets, leases, link codes, admission, and outbox delivery.
pub struct DiscordChannelManager {
    store: Arc<DiscordStateStore>,
    secret_store: Arc<dyn SecretStore>,
    leases: Arc<DiscordLeaseCoordinator>,
    api: Arc<dyn DiscordApiClient>,
    pub(super) bot_mentions: Mutex<super::bot_mentions::Policy>,
    statuses: Mutex<BTreeMap<String, ChannelConnectionStatus>>,
    reconnect_attempts: Mutex<BTreeMap<String, u32>>,
}

impl DiscordChannelManager {
    pub fn new(
        store: Arc<DiscordStateStore>,
        secret_store: Arc<dyn SecretStore>,
        leases: Arc<DiscordLeaseCoordinator>,
        api: Arc<dyn DiscordApiClient>,
    ) -> Self {
        let mut initial_statuses = BTreeMap::new();
        if let Ok(rows) = store.list_connections() {
            for row in rows {
                let status = if row.enabled {
                    ChannelConnectionStatus::Reconnecting
                } else {
                    ChannelConnectionStatus::Disabled
                };
                initial_statuses.insert(row.connection_id, status);
            }
        }
        Self {
            store,
            secret_store,
            leases,
            api,
            bot_mentions: Mutex::new(super::bot_mentions::Policy::from_config(
                &std::env::var("GOAT_DISCORD_BOT_MENTIONS").unwrap_or_default(),
            )),
            statuses: Mutex::new(initial_statuses),
            reconnect_attempts: Mutex::new(BTreeMap::new()),
        }
    }

    /// Opens a durable manager storing SQLite state at `<data_dir>/channels/discord/state.sqlite`
    /// and write-only secrets in `secrets_dir` (`0600`), seeding `lease_backend` above the highest
    /// observed outbox fence so restarts never regress fencing tokens.
    pub fn open_at(
        data_dir: impl AsRef<Path>,
        secrets_dir: impl AsRef<Path>,
        api: Arc<dyn DiscordApiClient>,
        lease_backend: Arc<dyn DiscordLeaseBackend>,
    ) -> Result<Self, DiscordManagerError> {
        let sqlite_path = data_dir
            .as_ref()
            .join("channels")
            .join("discord")
            .join("state.sqlite");
        let store = Arc::new(DiscordStateStore::open(sqlite_path)?);
        let secret_store: Arc<dyn SecretStore> =
            Arc::new(FileSecretStore::open(secrets_dir.as_ref().to_path_buf())?);
        let max_fence = store.max_observed_fence()?;
        lease_backend.seed_min_fence(max_fence);
        let leases = Arc::new(DiscordLeaseCoordinator::new(lease_backend));
        Ok(Self::new(store, secret_store, leases, api))
    }

    pub fn store(&self) -> &Arc<DiscordStateStore> {
        &self.store
    }

    pub fn leases(&self) -> &Arc<DiscordLeaseCoordinator> {
        &self.leases
    }

    pub fn api(&self) -> &Arc<dyn DiscordApiClient> {
        &self.api
    }

    pub fn list_connections(&self) -> Result<Vec<ChannelConnectionConfig>, DiscordManagerError> {
        let rows = self.store.list_connections()?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.build_connection_view(&row)?);
        }
        Ok(out)
    }

    pub fn get_connection(
        &self,
        connection_id: &str,
    ) -> Result<Option<(ChannelConnectionConfig, Vec<ChannelLinkedUserView>)>, DiscordManagerError>
    {
        let Some(row) = self.store.get_connection(connection_id)? else {
            return Ok(None);
        };
        let config = self.build_connection_view(&row)?;
        let links = self
            .store
            .list_user_links(connection_id)?
            .into_iter()
            .map(|u| ChannelLinkedUserView {
                external_user_id: u.external_user_id,
                external_scope_id: row.guild_id.clone(),
                goat_account_id: u.account_id,
                linked_at: format_epoch_ms_rfc3339(u.linked_at_ms),
                display_name: u.display_name,
            })
            .collect();
        Ok(Some((config, links)))
    }

    /// Configures or updates a BYOB Discord Bot Token connection.
    ///
    /// Verifies the effective bot token live against `GET /users/@me` via [`DiscordApiClient`]
    /// BEFORE writing credentials or updating SQLite state.
    pub async fn configure_byob(
        &self,
        req: DiscordConfigureByobRequest,
    ) -> Result<ChannelConnectionConfig, DiscordManagerError> {
        let connection_id = validate_connection_id(&req.connection_id)?.to_owned();
        if let Some(bindings) = &req.bot_bindings {
            validate_bot_bindings(bindings)?;
        }

        let existing = self.store.get_connection(&connection_id)?;
        let new_token = req.bot_token.as_deref().and_then(non_empty_trimmed);
        let new_public_key = req.public_key.as_deref().and_then(non_empty_trimmed);

        let effective_token = if let Some(tok) = new_token {
            Some(SecretToken::new(tok.to_owned()))
        } else if req.clear_credentials {
            None
        } else {
            self.load_bot_token(&connection_id)?
        };

        let mut verified_bot_user_id = existing.as_ref().and_then(|c| c.bot_user_id.clone());
        let mut verified_bot_handle = existing.as_ref().and_then(|c| c.bot_handle.clone());

        if new_token.is_some() || req.enabled {
            let Some(token) = effective_token.as_ref() else {
                return Err(DiscordManagerError::MissingCredentials {
                    connection_id,
                    missing: "bot_token",
                });
            };
            match self.api.verify_bot_token(token).await {
                Ok(identity) => {
                    verified_bot_user_id = Some(identity.bot_user_id);
                    verified_bot_handle = Some(identity.username);
                }
                Err(err) => {
                    let secrets = self.collect_secrets_with(&connection_id, Some(token.expose()));
                    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
                    let redacted = redact_discord_error(&err.to_string(), &refs);
                    return Err(DiscordManagerError::InvalidToken(redacted));
                }
            }
        }

        {
            let consume_lock = self.secret_store.consume_lock();
            let _guard = consume_lock.lock().unwrap_or_else(|p| p.into_inner());
            if req.clear_credentials {
                self.secret_store
                    .remove(&bot_token_secret_name(&connection_id))?;
                self.secret_store
                    .remove(&public_key_secret_name(&connection_id))?;
            }
            if let Some(tok) = new_token {
                self.secret_store
                    .set(&bot_token_secret_name(&connection_id), tok.as_bytes())?;
            }
            if let Some(pk) = new_public_key {
                self.secret_store
                    .set(&public_key_secret_name(&connection_id), pk.as_bytes())?;
            }
        }

        let record = PersistedDiscordConnection {
            connection_id: connection_id.clone(),
            mode: ChannelConnectionMode::Byob,
            enabled: req.enabled,
            guild_id: req
                .guild_id
                .and_then(|g| non_empty_trimmed(&g).map(str::to_owned))
                .or_else(|| existing.as_ref().and_then(|c| c.guild_id.clone())),
            guild_name: req
                .guild_name
                .and_then(|g| non_empty_trimmed(&g).map(str::to_owned))
                .or_else(|| existing.as_ref().and_then(|c| c.guild_name.clone())),
            bot_user_id: verified_bot_user_id,
            bot_handle: verified_bot_handle,
            auth_mode: req
                .auth_mode
                .or_else(|| existing.as_ref().map(|c| c.auth_mode))
                .unwrap_or(ChannelAuthMode::Linked),
            unlinked_runtime_mode_ceiling: req
                .unlinked_runtime_mode_ceiling
                .or_else(|| {
                    existing
                        .as_ref()
                        .map(|c| c.unlinked_runtime_mode_ceiling.clone())
                })
                .unwrap_or_else(default_unlinked_runtime_mode_ceiling),
            channel_scope: req
                .channel_scope
                .or_else(|| existing.as_ref().map(|c| c.channel_scope))
                .unwrap_or(ChannelScope::All),
            allowed_scope_ids: req
                .allowed_scope_ids
                .map(normalize_scope_ids)
                .or_else(|| existing.as_ref().map(|c| c.allowed_scope_ids.clone()))
                .unwrap_or_default(),
            bot_bindings: req
                .bot_bindings
                .or_else(|| existing.as_ref().map(|c| c.bot_bindings.clone()))
                .unwrap_or_default(),
            last_error: None,
            remote_revoke_warning: None,
        };
        self.store.upsert_connection(&record)?;
        if !record.enabled || req.clear_credentials {
            self.forget_mentions(&connection_id);
        }
        self.set_status(
            &connection_id,
            if record.enabled {
                ChannelConnectionStatus::Connecting
            } else {
                ChannelConnectionStatus::Disabled
            },
        );
        self.build_connection_view(&record)
    }

    /// Completes a 1-Click OAuth2 Managed Discord connection, persisting only non-secret guild
    /// metadata and preserving existing bindings on re-auth.
    pub fn complete_oauth_managed(
        &self,
        req: DiscordCompleteOAuthRequest,
    ) -> Result<ChannelConnectionConfig, DiscordManagerError> {
        let connection_id = validate_connection_id(&req.connection_id)?.to_owned();
        let guild_id = non_empty_trimmed(&req.guild_id)
            .ok_or_else(|| DiscordManagerError::InvalidInput("guild_id must be non-empty".into()))?
            .to_owned();

        let existing = self.store.get_connection(&connection_id)?;
        let mut bot_bindings = existing
            .as_ref()
            .map(|c| c.bot_bindings.clone())
            .unwrap_or_default();
        if let Some(target_bot) = req.target_bot_id
            && !target_bot.as_str().trim().is_empty()
            && !bot_bindings.iter().any(|b| b.scope_id == guild_id)
        {
            bot_bindings.push(ChannelBotBinding {
                scope_id: guild_id.clone(),
                bot_id: target_bot,
                label: req.guild_name.clone(),
            });
            validate_bot_bindings(&bot_bindings)?;
        }

        let record = PersistedDiscordConnection {
            connection_id: connection_id.clone(),
            mode: ChannelConnectionMode::OAuthManaged,
            enabled: true,
            guild_id: Some(guild_id),
            guild_name: req
                .guild_name
                .and_then(|s| non_empty_trimmed(&s).map(str::to_owned))
                .or_else(|| existing.as_ref().and_then(|c| c.guild_name.clone())),
            bot_user_id: req
                .bot_user_id
                .and_then(|s| non_empty_trimmed(&s).map(str::to_owned))
                .or_else(|| existing.as_ref().and_then(|c| c.bot_user_id.clone())),
            bot_handle: req
                .bot_handle
                .and_then(|s| non_empty_trimmed(&s).map(str::to_owned))
                .or_else(|| existing.as_ref().and_then(|c| c.bot_handle.clone())),
            auth_mode: existing
                .as_ref()
                .map(|c| c.auth_mode)
                .unwrap_or(ChannelAuthMode::Linked),
            unlinked_runtime_mode_ceiling: existing
                .as_ref()
                .map(|c| c.unlinked_runtime_mode_ceiling.clone())
                .unwrap_or_else(default_unlinked_runtime_mode_ceiling),
            channel_scope: existing
                .as_ref()
                .map(|c| c.channel_scope)
                .unwrap_or(ChannelScope::All),
            allowed_scope_ids: existing
                .as_ref()
                .map(|c| c.allowed_scope_ids.clone())
                .unwrap_or_default(),
            bot_bindings,
            last_error: None,
            remote_revoke_warning: None,
        };
        self.store.upsert_connection(&record)?;
        self.forget_mentions(&connection_id);
        if let (Some(ext_uid), Some(acct_id)) = (
            req.linked_external_user_id
                .as_deref()
                .and_then(non_empty_trimmed),
            req.linked_goat_account_id
                .as_deref()
                .and_then(non_empty_trimmed),
        ) {
            let display_name = req
                .linked_external_username
                .as_deref()
                .and_then(non_empty_trimmed);
            self.store.link_user(
                &connection_id,
                ext_uid,
                acct_id,
                RuntimeMode::FullAccess,
                display_name,
                req.now_ms,
            )?;
        }
        self.set_status(&connection_id, ChannelConnectionStatus::Connected);
        self.build_connection_view(&record)
    }

    pub fn update_routing(
        &self,
        req: DiscordUpdateRoutingRequest,
    ) -> Result<ChannelConnectionConfig, DiscordManagerError> {
        if let Some(bindings) = &req.bot_bindings {
            validate_bot_bindings(bindings)?;
        }
        let mut record = self.require_connection(&req.connection_id)?;
        if let Some(enabled) = req.enabled {
            record.enabled = enabled;
            if !enabled {
                self.forget_mentions(&record.connection_id);
                self.set_status(&record.connection_id, ChannelConnectionStatus::Disabled);
            }
        }
        if let Some(auth_mode) = req.auth_mode {
            record.auth_mode = auth_mode;
        }
        if let Some(ceiling) = req.unlinked_runtime_mode_ceiling {
            record.unlinked_runtime_mode_ceiling = ceiling;
        }
        if let Some(scope) = req.channel_scope {
            record.channel_scope = scope;
        }
        if let Some(allowed) = req.allowed_scope_ids {
            record.allowed_scope_ids = normalize_scope_ids(allowed);
        }
        if let Some(bindings) = req.bot_bindings {
            record.bot_bindings = bindings;
        }
        self.store.upsert_connection(&record)?;
        self.build_connection_view(&record)
    }

    pub async fn test_ping(
        &self,
        connection_id: &str,
    ) -> Result<(ChannelPingView, ChannelConnectionConfig), DiscordManagerError> {
        let mut record = self.require_connection(connection_id)?;
        let started = Instant::now();
        let make_ping = |rec: &PersistedDiscordConnection,
                         ok: bool,
                         ready: bool,
                         status: ChannelConnectionStatus,
                         message: String| ChannelPingView {
            ok,
            ready,
            status,
            message,
            external_scope_id: rec.guild_id.clone(),
            display_name: rec.guild_name.clone().or_else(|| rec.bot_handle.clone()),
            bot_handle: rec.bot_handle.clone(),
            latency_ms: Some(started.elapsed().as_millis() as u64),
        };

        match record.mode {
            ChannelConnectionMode::Byob => {
                let Some(token) = self.load_bot_token(connection_id)? else {
                    let view = self.build_connection_view(&record)?;
                    return Ok((
                        make_ping(
                            &record,
                            false,
                            false,
                            ChannelConnectionStatus::Error,
                            "Missing Discord bot token".into(),
                        ),
                        view,
                    ));
                };

                match self.api.verify_bot_token(&token).await {
                    Ok(identity) => {
                        record.bot_user_id = Some(identity.bot_user_id);
                        record.bot_handle = Some(identity.username.clone());
                        record.last_error = None;
                        self.store.upsert_connection(&record)?;
                        let status = if record.enabled {
                            ChannelConnectionStatus::Connected
                        } else {
                            ChannelConnectionStatus::Disabled
                        };
                        self.set_status(connection_id, status);
                        let view = self.build_connection_view(&record)?;
                        let msg = format!("Connected as @{}", identity.username);
                        Ok((make_ping(&record, true, record.enabled, status, msg), view))
                    }
                    Err(err) => {
                        let secrets =
                            self.collect_secrets_with(connection_id, Some(token.expose()));
                        let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
                        let redacted = redact_discord_error(&err.to_string(), &refs);
                        record.last_error = Some(redacted.clone());
                        self.store.upsert_connection(&record)?;
                        self.set_status(connection_id, ChannelConnectionStatus::Error);
                        let view = self.build_connection_view(&record)?;
                        Ok((
                            make_ping(
                                &record,
                                false,
                                false,
                                ChannelConnectionStatus::Error,
                                redacted,
                            ),
                            view,
                        ))
                    }
                }
            }
            ChannelConnectionMode::OAuthManaged => {
                let ready = record.enabled && record.guild_id.is_some();
                let status = if ready {
                    ChannelConnectionStatus::Connected
                } else {
                    ChannelConnectionStatus::Disabled
                };
                self.set_status(connection_id, status);
                let view = self.build_connection_view(&record)?;
                let msg = if ready {
                    "Managed Discord bridge connection ready".into()
                } else {
                    "Managed Discord connection is disabled or unbound".into()
                };
                Ok((make_ping(&record, ready, ready, status, msg), view))
            }
        }
    }

    pub fn reconnect(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        now_ms: u64,
    ) -> Result<(ChannelConnectionConfig, DiscordLeaseState), DiscordManagerError> {
        let mut record = self.require_connection(connection_id)?;
        if !record.enabled {
            return Err(DiscordManagerError::ConnectionDisabled(
                connection_id.to_owned(),
            ));
        }
        if record.mode == ChannelConnectionMode::Byob && !self.has_bot_token(connection_id)? {
            return Err(DiscordManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "bot_token",
            });
        }
        if let Some(existing) = self.leases.current_state(connection_id, now_ms)?
            && existing.active
            && existing.holder_machine_id.as_deref() == Some(holder_machine_id)
        {
            let _ =
                self.leases
                    .release(connection_id, holder_machine_id, existing.lease_seq, now_ms);
        }
        let lease = self
            .leases
            .acquire(connection_id, holder_machine_id, now_ms)?;
        let _ =
            self.store
                .mark_stale_in_flight_ambiguous(connection_id, lease.lease_seq, now_ms)?;
        record.last_error = None;
        self.store.upsert_connection(&record)?;
        self.set_status(connection_id, ChannelConnectionStatus::Reconnecting);
        self.increment_reconnect_attempts(connection_id);
        let view = self.build_connection_view(&record)?;
        Ok((view, lease))
    }

    pub fn disconnect(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: Option<u64>,
        now_ms: u64,
    ) -> Result<ChannelConnectionConfig, DiscordManagerError> {
        let mut record = self.require_connection(connection_id)?;
        let seq_to_release = match lease_seq {
            Some(seq) => Some(seq),
            None => self
                .leases
                .current_state(connection_id, now_ms)?
                .filter(|s| s.active)
                .map(|s| s.lease_seq),
        };
        if let Some(seq) = seq_to_release {
            let _ = self
                .leases
                .release(connection_id, holder_machine_id, seq, now_ms);
        }
        record.enabled = false;
        self.store.upsert_connection(&record)?;
        self.forget_mentions(connection_id);
        self.set_status(connection_id, ChannelConnectionStatus::Disabled);
        self.build_connection_view(&record)
    }

    /// Fail-safe connection removal (§5.6): purges local secrets + SQLite rows immediately, then
    /// attempts remote bridge unbinding. If remote unbind fails, local removal STILL succeeds and
    /// surfaces a redacted non-fatal `remote_revoke_warning`.
    pub async fn remove_connection_with_unbinder(
        &self,
        connection_id: &str,
        unbinder: Option<&dyn DiscordBridgeUnbinder>,
    ) -> Result<DiscordRemoveResult, DiscordManagerError> {
        let record = self.require_connection(connection_id)?;
        let prior_secrets = self.collect_secrets_with(connection_id, None);

        {
            let consume_lock = self.secret_store.consume_lock();
            let _guard = consume_lock.lock().unwrap_or_else(|p| p.into_inner());
            self.secret_store
                .remove(&bot_token_secret_name(connection_id))?;
            self.secret_store
                .remove(&public_key_secret_name(connection_id))?;
        }

        self.forget_mentions(connection_id);
        self.store.purge_connection(connection_id)?;
        self.statuses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(connection_id);
        self.reconnect_attempts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(connection_id);

        let mut remote_revoke_warning = None;
        if let (Some(hook), Some(guild_id)) = (unbinder, record.guild_id.as_deref())
            && let Err(err) = hook.unbind_guild(connection_id, guild_id).await
        {
            let refs: Vec<&str> = prior_secrets.iter().map(String::as_str).collect();
            remote_revoke_warning = Some(redact_discord_error(&err, &refs));
        }

        Ok(DiscordRemoveResult {
            connection_id: connection_id.to_owned(),
            remote_revoke_warning,
        })
    }

    pub fn load_bot_token(
        &self,
        connection_id: &str,
    ) -> Result<Option<SecretToken>, DiscordManagerError> {
        let Some(bytes) = self
            .secret_store
            .get(&bot_token_secret_name(connection_id))?
        else {
            return Ok(None);
        };
        let raw = String::from_utf8(bytes).map_err(|_| {
            DiscordManagerError::InvalidToken("stored bot token is not valid UTF-8".into())
        })?;
        Ok(non_empty_trimmed(&raw).map(|s| SecretToken::new(s.to_owned())))
    }

    pub(super) fn require_connection(
        &self,
        connection_id: &str,
    ) -> Result<PersistedDiscordConnection, DiscordManagerError> {
        self.store
            .get_connection(connection_id)?
            .ok_or_else(|| DiscordManagerError::ConnectionNotFound(connection_id.to_owned()))
    }

    pub(super) fn collect_secrets_with(
        &self,
        connection_id: &str,
        extra: Option<&str>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for name in [
            bot_token_secret_name(connection_id),
            public_key_secret_name(connection_id),
        ] {
            if let Ok(Some(bytes)) = self.secret_store.get(&name)
                && let Ok(val) = String::from_utf8(bytes)
                && !val.is_empty()
            {
                out.push(val);
            }
        }
        if let Some(tok) = extra.filter(|s| !s.is_empty()) {
            out.push(tok.to_owned());
        }
        out
    }

    fn has_bot_token(&self, connection_id: &str) -> Result<bool, DiscordManagerError> {
        Ok(self
            .secret_store
            .get(&bot_token_secret_name(connection_id))?
            .is_some_and(|b| !b.is_empty()))
    }

    fn has_public_key(&self, connection_id: &str) -> Result<bool, DiscordManagerError> {
        Ok(self
            .secret_store
            .get(&public_key_secret_name(connection_id))?
            .is_some_and(|b| !b.is_empty()))
    }

    fn set_status(&self, connection_id: &str, status: ChannelConnectionStatus) {
        self.statuses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(connection_id.to_owned(), status);
    }

    /// Updates live runtime status and persisted `last_error` for an active connection.
    /// No-ops if the connection was removed or disabled so stale worker events never revive it.
    pub fn record_runtime_status(
        &self,
        connection_id: &str,
        status: ChannelConnectionStatus,
        last_error: Option<String>,
    ) -> Result<(), DiscordManagerError> {
        let Some(mut record) = self.store.get_connection(connection_id)? else {
            return Ok(());
        };
        if !record.enabled {
            return Ok(());
        }
        let next_error = match status {
            ChannelConnectionStatus::Connected => None,
            _ => match last_error {
                Some(err) => {
                    let secrets = self.collect_secrets_with(connection_id, None);
                    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
                    let trimmed = redact_discord_error(&err, &refs);
                    non_empty_trimmed(&trimmed).map(str::to_owned)
                }
                None => record.last_error.clone(),
            },
        };
        if record.last_error != next_error {
            record.last_error = next_error;
            self.store.upsert_connection(&record)?;
        }
        if status == ChannelConnectionStatus::Reconnecting {
            self.increment_reconnect_attempts(connection_id);
        }
        self.set_status(connection_id, status);
        Ok(())
    }

    fn increment_reconnect_attempts(&self, connection_id: &str) {
        let mut attempts = self
            .reconnect_attempts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = attempts.entry(connection_id.to_owned()).or_default();
        *entry = entry.saturating_add(1);
    }

    fn build_connection_view(
        &self,
        row: &PersistedDiscordConnection,
    ) -> Result<ChannelConnectionConfig, DiscordManagerError> {
        let status = self
            .statuses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&row.connection_id)
            .copied()
            .unwrap_or(if row.enabled {
                ChannelConnectionStatus::Reconnecting
            } else {
                ChannelConnectionStatus::Disabled
            });
        Ok(ChannelConnectionConfig {
            connection_id: row.connection_id.clone(),
            platform: ChannelPlatform::Discord,
            mode: row.mode,
            enabled: row.enabled,
            status,
            reconnect_attempts: self
                .reconnect_attempts
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&row.connection_id)
                .copied(),
            display_name: row.guild_name.clone().or_else(|| row.bot_handle.clone()),
            external_scope_id: row.guild_id.clone(),
            bot_handle: row.bot_handle.clone(),
            has_app_token: false,
            has_bot_token: self.has_bot_token(&row.connection_id)?,
            has_user_token: false,
            has_signing_secret: false,
            has_public_key: self.has_public_key(&row.connection_id)?,
            auth_mode: row.auth_mode,
            unlinked_runtime_mode_ceiling: row.unlinked_runtime_mode_ceiling.clone(),
            channel_scope: row.channel_scope,
            allowed_scope_ids: row.allowed_scope_ids.clone(),
            bot_bindings: row.bot_bindings.clone(),
            attachment_capability: attachment_capability_for_mode(row.mode),
            last_error: row.last_error.clone(),
            remote_revoke_warning: row.remote_revoke_warning.clone(),
            slack_tool_opt_ins: None,
            scope_report: None,
        })
    }
}

fn validate_connection_id(raw: &str) -> Result<&str, DiscordManagerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(DiscordManagerError::InvalidConnectionId(raw.to_owned()));
    }
    Ok(trimmed)
}

fn validate_bot_bindings(bindings: &[ChannelBotBinding]) -> Result<(), DiscordManagerError> {
    if bindings.len() > BOT_CHANNEL_BINDING_LIMIT {
        return Err(DiscordManagerError::InvalidBinding(format!(
            "binding count {} exceeds limit {BOT_CHANNEL_BINDING_LIMIT}",
            bindings.len()
        )));
    }
    let mut seen = BTreeSet::new();
    for binding in bindings {
        let scope = binding.scope_id.trim();
        if scope.is_empty() {
            return Err(DiscordManagerError::InvalidBinding(
                "scope_id must be non-empty".into(),
            ));
        }
        if binding.bot_id.as_str().trim().is_empty() {
            return Err(DiscordManagerError::InvalidBinding(format!(
                "bot_id for scope {scope} must be non-empty"
            )));
        }
        if !seen.insert(scope.to_owned()) {
            return Err(DiscordManagerError::InvalidBinding(format!(
                "duplicate bot binding for scope {scope}"
            )));
        }
    }
    Ok(())
}

fn normalize_scope_ids(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in ids {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn non_empty_trimmed(raw: &str) -> Option<&str> {
    let t = raw.trim();
    if t.is_empty() { None } else { Some(t) }
}

pub(super) fn format_epoch_ms_rfc3339(ms: u64) -> String {
    let secs = (ms / 1_000) as i64;
    let nanos = ((ms % 1_000) * 1_000_000) as u32;
    DateTime::<Utc>::from_timestamp(secs, nanos)
        .unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
        .to_rfc3339()
}
