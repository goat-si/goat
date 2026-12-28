//! [SlackChannelManager]: DM link codes and linked users, connection settings, the connection
//! lifecycle under its control lease (start, renew, stop, reconnect), the test ping and the
//! socket credentials.

// discipline-allow: suppression-reason split out of slack/mod.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;
use crate::slack_oauth::{SlackOAuthTokenBundle, SlackOAuthTokenStore};

impl SlackChannelManager {
    /// Issues a one-time DM link code (`link <CODE>`) for `(connection_id, goat_account_id)`
    /// with the default runtime mode ceiling (`full-access`).
    pub fn issue_link_code(
        &self,
        connection_id: &str,
        goat_account_id: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<IssuedLinkCode, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self
            .auth
            .issue_link_code(connection_id, goat_account_id, now_ms, ttl_ms)?)
    }

    /// Issues a one-time DM link code carrying a runtime mode ceiling clamped by `issuer_ceiling`.
    pub fn issue_link_code_with_ceiling(
        &self,
        connection_id: &str,
        goat_account_id: &str,
        requested_ceiling: RuntimeMode,
        issuer_ceiling: RuntimeMode,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<IssuedLinkCode, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self.auth.issue_link_code_with_ceiling(
            connection_id,
            goat_account_id,
            requested_ceiling,
            issuer_ceiling,
            now_ms,
            ttl_ms,
        )?)
    }

    /// Removes a Slack user identity link for `connection_id`.
    pub fn unlink_user(
        &self,
        connection_id: &str,
        team_id: &str,
        slack_user_id: &str,
    ) -> Result<bool, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self.auth.unlink_user(
            connection_id,
            team_id,
            slack_user_id,
            crate::unified_manager::now_ms(),
        )?)
    }

    /// Lists all linked Slack users for `connection_id`.
    pub fn list_linked_users(
        &self,
        connection_id: &str,
    ) -> Result<Vec<LinkedSlackUser>, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self.auth.list_linked_users(connection_id)?)
    }

    /// Creates or updates a Slack connection's configuration and write-only credentials.
    ///
    /// New connections default to [`SlackAuthMode::Linked`] and
    /// `unlinked_runtime_mode_ceiling = RuntimeMode::ApprovalRequired` (see
    /// [goat2_contracts::default_unlinked_runtime_mode_ceiling]).
    /// When a [`SlackTokenVerifier`] is installed and credentials are updated or `enabled` is
    /// true, tokens are verified before being persisted.
    /// The checks of [Self::configure_connection] that need no network and change nothing:
    /// the connection id, bot bindings, user token shape and tool opt-ins. A caller runs them
    /// before it takes a running bridge down for the change.
    pub fn validate_configure_request(
        &self,
        req: &SlackConfigureRequest,
    ) -> Result<(), SlackManagerError> {
        validate_connection_id(&req.connection_id)?;
        if let Some(bindings) = &req.bot_bindings {
            validate_bot_bindings(bindings)?;
        }
        super::manager_tools::requested_user_token(req.credentials.as_ref())?;
        req.tool_opt_ins
            .clone()
            .map(super::manager_tools::normalized_opt_ins)
            .transpose()?;
        Ok(())
    }

    pub fn configure_connection(
        &self,
        req: SlackConfigureRequest,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let mut req = req;
        if let Some(bindings) = &mut req.bot_bindings {
            *bindings = canonicalize_slack_bot_bindings(std::mem::take(bindings));
        }
        if let Some(allowed) = &mut req.allowed_channel_ids {
            *allowed = canonicalize_slack_channel_ids(std::mem::take(allowed));
        }
        let connection_id = validate_connection_id(&req.connection_id)?;

        if let Some(bindings) = &req.bot_bindings {
            validate_bot_bindings(bindings)?;
        }
        let user_token = super::manager_tools::requested_user_token(req.credentials.as_ref())?;
        let tool_opt_ins = req
            .tool_opt_ins
            .clone()
            .map(super::manager_tools::normalized_opt_ins)
            .transpose()?;

        let clear_credentials = req
            .credentials
            .as_ref()
            .is_some_and(|creds| creds.clear_credentials);
        let tokens_updated = req.credentials.as_ref().is_some_and(|creds| {
            creds
                .app_token
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                || creds
                    .bot_token
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
        });

        let mut verified_identity: Option<VerifiedSlackIdentity> = None;
        if let Some(verifier) = &self.token_verifier
            && (tokens_updated || req.enabled)
        {
            let effective_app = req
                .credentials
                .as_ref()
                .and_then(|c| c.app_token.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    if clear_credentials {
                        None
                    } else {
                        self.get_secret_string(&app_token_secret_name(connection_id))
                            .ok()
                            .flatten()
                    }
                });
            let effective_bot = req
                .credentials
                .as_ref()
                .and_then(|c| c.bot_token.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    if clear_credentials {
                        None
                    } else {
                        self.get_secret_string(&bot_token_secret_name(connection_id))
                            .ok()
                            .flatten()
                    }
                });

            let (app_token, bot_token) = match (effective_app, effective_bot) {
                (Some(app), Some(bot)) => (app, bot),
                (None, None) => {
                    return Err(SlackManagerError::MissingCredentials {
                        connection_id: connection_id.to_owned(),
                        missing: "app_token and bot_token",
                    });
                }
                (None, Some(_)) => {
                    return Err(SlackManagerError::MissingCredentials {
                        connection_id: connection_id.to_owned(),
                        missing: "app_token",
                    });
                }
                (Some(_), None) => {
                    return Err(SlackManagerError::MissingCredentials {
                        connection_id: connection_id.to_owned(),
                        missing: "bot_token",
                    });
                }
            };

            let extra_signing = req
                .credentials
                .as_ref()
                .and_then(|c| c.signing_secret.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let identity = self.verify_tokens_redacted(
                verifier.as_ref(),
                connection_id,
                &app_token,
                &bot_token,
                extra_signing,
            )?;

            if let Some(expected) = req.team_id.clone().and_then(non_empty_trimmed)
                && expected != identity.team_id
            {
                return Err(SlackManagerError::WorkspaceMismatch {
                    expected,
                    actual: identity.team_id,
                });
            }
            verified_identity = Some(identity);
        }

        // Verification can overlap another authorization. Recheck under the same lock as
        // the secrets and settings writes before accepting either workspace's credentials.
        let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
        let team = verified_identity
            .as_ref()
            .map(|id| id.team_id.as_str())
            .or(req.team_id.as_deref().map(str::trim));
        if let Some(existing) = map.get(connection_id)
            && let Some(expected) = &existing.team_id
            && let Some(actual) = team
            && actual != expected
        {
            return Err(SlackManagerError::WorkspaceMismatch {
                expected: expected.clone(),
                actual: actual.to_owned(),
            });
        }
        if let Some(creds) = &req.credentials {
            let consume_lock = self.secret_store.consume_lock();
            let _lock = consume_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if creds.clear_credentials {
                self.secret_store
                    .remove(&app_token_secret_name(connection_id))?;
                self.secret_store
                    .remove(&bot_token_secret_name(connection_id))?;
                self.secret_store
                    .remove(&signing_secret_name(connection_id))?;
            }
            if creds.clear_credentials || creds.clear_user_token {
                self.secret_store
                    .remove(&user_token_secret_name(connection_id))?;
            }
            if let Some(token) = &user_token {
                self.secret_store
                    .set(&user_token_secret_name(connection_id), token.as_bytes())?;
            }
            if let Some(token) = creds.app_token.as_deref().map(str::trim)
                && !token.is_empty()
            {
                self.secret_store
                    .set(&app_token_secret_name(connection_id), token.as_bytes())?;
            }
            if let Some(token) = creds.bot_token.as_deref().map(str::trim)
                && !token.is_empty()
            {
                self.secret_store
                    .set(&bot_token_secret_name(connection_id), token.as_bytes())?;
            }
            if let Some(secret) = creds.signing_secret.as_deref().map(str::trim)
                && !secret.is_empty()
            {
                self.secret_store
                    .set(&signing_secret_name(connection_id), secret.as_bytes())?;
            }
        }

        let has_user_token = self.has_secret(&user_token_secret_name(connection_id))?;
        let mut entry = map
            .get(connection_id)
            .cloned()
            .unwrap_or_else(|| StoredSlackConnection {
                connection_id: connection_id.to_owned(),
                enabled: false,
                team_id: None,
                team_name: None,
                bot_user_id: None,
                auth_mode: SlackAuthMode::Linked,
                unlinked_runtime_mode_ceiling: default_unlinked_runtime_mode_ceiling(),
                channel_scope: SlackChannelScope::All,
                allowed_channel_ids: Vec::new(),
                bot_bindings: Vec::new(),
                status: SlackConnectionStatus::Disabled,
                last_error: None,
                last_delivery_error: None,
                tool_opt_ins: Default::default(),
                has_user_token: false,
            });

        entry.enabled = req.enabled;
        if let Some(team_id) = req.team_id {
            entry.team_id = non_empty_trimmed(team_id);
        }
        if let Some(bot_user_id) = req.bot_user_id {
            entry.bot_user_id = non_empty_trimmed(bot_user_id);
        }
        if let Some(identity) = verified_identity {
            if let Some(name) = &identity.team_name {
                self.record_team_name(&entry.connection_id, &identity.team_id, name);
            }
            entry.team_id = Some(identity.team_id);
            if identity.team_name.is_some() {
                entry.team_name = identity.team_name;
            }
            entry.bot_user_id = Some(identity.bot_user_id);
        }
        if let Some(auth_mode) = req.auth_mode {
            entry.auth_mode = auth_mode;
        }
        if let Some(ceiling) = req.unlinked_runtime_mode_ceiling {
            entry.unlinked_runtime_mode_ceiling = ceiling;
        }
        if let Some(allowed) = req.allowed_channel_ids {
            entry.allowed_channel_ids = allowed;
            if req.channel_scope.is_none() {
                entry.channel_scope = SlackChannelScope::resolve(None, &entry.allowed_channel_ids);
            }
        }
        if let Some(scope) = req.channel_scope {
            entry.channel_scope = scope;
        }
        if let Some(bindings) = req.bot_bindings {
            entry.bot_bindings = bindings;
        }
        entry.has_user_token = has_user_token;
        if !entry.enabled {
            entry.status = SlackConnectionStatus::Disabled;
        }
        if let Some(store) = &self.config_store {
            store.upsert_settings(&entry.to_persisted(), tool_opt_ins.as_ref())?;
        }
        if let Some(opt_ins) = tool_opt_ins {
            self.names
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .set_member_lookup(connection_id, opt_ins.members);
            entry.tool_opt_ins = opt_ins;
        }
        map.insert(connection_id.to_owned(), entry.clone());
        drop(map);
        self.build_public_config(&entry, now_ms)
    }

    /// Returns a public connection snapshot (tokens never included).
    pub fn get_connection(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<Option<SlackConnectionConfig>, SlackManagerError> {
        let stored = {
            let map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.get(connection_id).cloned()
        };
        match stored {
            Some(conn) => Ok(Some(self.build_public_config(&conn, now_ms)?)),
            None => Ok(None),
        }
    }

    /// Lists all configured Slack connection IDs in deterministic ascending order.
    pub fn list_connection_ids(&self) -> Vec<String> {
        self.connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    /// Upserts a multi-workspace OAuth v2 Managed Slack connection without requiring Socket Mode
    /// `xapp-` credentials (tokens live in `SlackOAuthTokenStore`).
    pub fn upsert_oauth_connection(
        &self,
        connection_id: &str,
        team_id: &str,
        bot_user_id: Option<&str>,
        target_bot_id: Option<BotId>,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let identity = SlackOAuthTokenBundle {
            connection_id: connection_id.to_owned(),
            team_id: team_id.to_owned(),
            bot_user_id: bot_user_id.map(str::to_owned),
            ..Default::default()
        };
        self.commit_oauth_connection(&identity, None, target_bot_id, now_ms)
    }

    /// Serialize the team check, sealed credential replacement and settings publication.
    /// A second callback for this ID must see the first team's binding, even on first install.
    pub(crate) fn commit_oauth_connection(
        &self,
        bundle: &SlackOAuthTokenBundle,
        tokens: Option<&SlackOAuthTokenStore>,
        target_bot_id: Option<BotId>,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let connection_id = validate_connection_id(&bundle.connection_id)?;
        let team_id = bundle.team_id.clone();
        if team_id.trim().is_empty()
            || team_id.trim() != team_id
            || connection_id != bundle.connection_id
        {
            return Err(SlackManagerError::InvalidToken(
                "invalid OAuth Slack workspace identity".into(),
            ));
        }
        let bot_user_id = bundle.bot_user_id.clone().and_then(non_empty_trimmed);
        let stored = {
            let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(previous) = map.get(connection_id) {
                previous.check_team(&team_id)?;
            }
            let mut entry =
                map.get(connection_id)
                    .cloned()
                    .unwrap_or_else(|| StoredSlackConnection {
                        connection_id: connection_id.to_owned(),
                        enabled: true,
                        team_id: Some(team_id.clone()),
                        team_name: None,
                        bot_user_id: bot_user_id.clone(),
                        auth_mode: SlackAuthMode::Linked,
                        unlinked_runtime_mode_ceiling: default_unlinked_runtime_mode_ceiling(),
                        channel_scope: SlackChannelScope::All,
                        allowed_channel_ids: Vec::new(),
                        bot_bindings: Vec::new(),
                        status: SlackConnectionStatus::Connected,
                        last_error: None,
                        last_delivery_error: None,
                        tool_opt_ins: Default::default(),
                        has_user_token: false,
                    });
            entry.enabled = true;
            entry.team_id = Some(team_id.clone());
            if let Some(uid) = bot_user_id {
                entry.bot_user_id = Some(uid);
            }
            if let Some(bot_id) = target_bot_id
                && !bot_id.as_str().trim().is_empty()
                && !entry.bot_bindings.iter().any(|b| b.channel_id == team_id)
            {
                let mut next_bindings = entry.bot_bindings.clone();
                next_bindings.push(SlackBotBinding {
                    channel_id: team_id,
                    bot_id,
                });
                validate_bot_bindings(&next_bindings)?;
                entry.bot_bindings = next_bindings;
            }
            entry.status = SlackConnectionStatus::Connected;
            entry.last_error = None;
            if let Some(tokens) = tokens {
                // A previous callback may have sealed a token before its settings write failed.
                if let Some(old) = tokens.load(connection_id)?
                    && old.team_id != bundle.team_id
                {
                    return Err(SlackManagerError::WorkspaceMismatch {
                        expected: old.team_id,
                        actual: bundle.team_id.clone(),
                    });
                }
                tokens.save(bundle)?;
            }
            if let Some(store) = &self.config_store {
                store.upsert(&entry.to_persisted())?;
            }
            map.insert(connection_id.to_owned(), entry.clone());
            entry
        };
        self.build_public_config(&stored, now_ms)
    }

    /// Serialize the final identity check with callback replacement and removal.
    pub(crate) fn revoke_oauth_grant(
        &self,
        tokens: &SlackOAuthTokenStore,
        id: &str,
        team: &str,
    ) -> Result<(), SlackManagerError> {
        let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = map.get_mut(id) else {
            return Ok(());
        };
        if entry.team_id.as_deref() != Some(team)
            || self.has_secret(&app_token_secret_name(id))?
            || tokens.load(id)?.is_none_or(|b| b.team_id != team)
        {
            return Ok(());
        }
        tokens.remove(id)?;
        entry.enabled = false;
        entry.status = SlackConnectionStatus::Error;
        entry.last_error = Some("Slack app uninstalled or authorization revoked. Re-authorize this workspace in Settings > Channels > Slack.".into());
        if let Some(store) = &self.config_store {
            store.upsert(&entry.to_persisted())?;
        }
        Ok(())
    }

    /// Updates routing and access-control fields on an existing Slack connection (works for both
    /// BYOB Socket Mode and OAuth Managed workspaces without altering stored credentials).
    #[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason mirrors BotChannelOp::UpdateRouting fields directly
    pub fn update_routing(
        &self,
        connection_id: &str,
        enabled: Option<bool>,
        auth_mode: Option<SlackAuthMode>,
        unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
        channel_scope: Option<SlackChannelScope>,
        allowed_channel_ids: Option<Vec<String>>,
        bot_bindings: Option<Vec<SlackBotBinding>>,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let bot_bindings = bot_bindings.map(canonicalize_slack_bot_bindings);
        let allowed_channel_ids = allowed_channel_ids.map(canonicalize_slack_channel_ids);
        if let Some(ref bindings) = bot_bindings {
            validate_bot_bindings(bindings)?;
        }
        let stored = {
            let mut map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = map
                .get_mut(connection_id)
                .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))?;
            if let Some(en) = enabled {
                entry.enabled = en;
                entry.status = if en {
                    SlackConnectionStatus::Connected
                } else {
                    SlackConnectionStatus::Disabled
                };
            }
            if let Some(mode) = auth_mode {
                entry.auth_mode = mode;
            }
            if let Some(ceiling) = unlinked_runtime_mode_ceiling {
                entry.unlinked_runtime_mode_ceiling = ceiling;
            }
            if let Some(allowed) = allowed_channel_ids {
                entry.allowed_channel_ids = allowed;
            }
            if let Some(scope) = channel_scope {
                entry.channel_scope = scope;
            }
            if let Some(bindings) = bot_bindings {
                entry.bot_bindings = bindings;
            }
            entry.clone()
        };
        self.persist_connection(&stored)?;
        self.build_public_config(&stored, now_ms)
    }

    /// Purges a Slack connection's local state, secrets, linked users, and persisted SQLite row.
    /// Returns the connection's prior `team_id` (if any) so callers can perform best-effort remote
    /// bridge unbinding.
    pub fn remove_connection(
        &self,
        connection_id: &str,
        machine_id: &str,
        now_ms: u64,
    ) -> Result<Option<String>, SlackManagerError> {
        // Exclude tool and credential writes until removal is complete.
        let mut map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
        let team_id = map
            .get(connection_id)
            .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))?
            .team_id
            .clone();
        if let Ok(Some(current)) = self.leases.state(connection_id, now_ms)
            && current.active
            && current.holder_machine_id.as_deref() == Some(machine_id)
        {
            let _ = self
                .leases
                .release(connection_id, machine_id, current.lease_seq, now_ms);
        }
        if let Ok(users) = self.auth.list_linked_users(connection_id) {
            for user in users {
                let _ = self.auth.unlink_user(
                    connection_id,
                    &user.team_id,
                    &user.slack_user_id,
                    now_ms,
                );
            }
        }
        self.auth.delete_link_codes_for_connection(connection_id)?;
        {
            let consume_lock = self.secret_store.consume_lock();
            let _lock = consume_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.secret_store
                .remove(&app_token_secret_name(connection_id))?;
            self.secret_store
                .remove(&bot_token_secret_name(connection_id))?;
            self.secret_store
                .remove(&user_token_secret_name(connection_id))?;
            self.secret_store
                .remove(&signing_secret_name(connection_id))?;
        }
        if let Some(store) = &self.config_store {
            store.delete(connection_id)?;
        }
        map.remove(connection_id);
        self.names
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .forget_connection(connection_id);
        Ok(team_id)
    }

    /// Lists all configured Slack connections (tokens never included).
    pub fn list_connections(
        &self,
        now_ms: u64,
    ) -> Result<Vec<SlackConnectionConfig>, SlackManagerError> {
        let stored: Vec<StoredSlackConnection> = {
            let map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.values().cloned().collect()
        };
        let mut out = Vec::with_capacity(stored.len());
        for conn in &stored {
            out.push(self.build_public_config(conn, now_ms)?);
        }
        Ok(out)
    }

    /// Validates stored credentials, acquires the `slack.socket/<connectionId>` lease, transitions
    /// `Connecting -> Connected`, advances the outbox fence, and requeues any stale in-flight
    /// outbox rows from older leases.
    ///
    /// If any post-acquire step (such as advancing the outbox fence) fails, the acquired lease is
    /// immediately released and the connection transitions to [`SlackConnectionStatus::Error`]
    /// with a redacted `last_error`.
    pub fn start_connection(
        &self,
        connection_id: &str,
        machine_id: &str,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.ensure_enabled(connection_id)?;
        self.ensure_required_credentials(connection_id)?;

        self.set_status(connection_id, SlackConnectionStatus::Connecting, None)?;

        match self.leases.acquire(connection_id, machine_id, now_ms) {
            Ok(lease) => {
                let post_acquire = (|| -> Result<SlackConnectionConfig, SlackManagerError> {
                    self.outbox
                        .advance_lease_fence(connection_id, lease.lease_seq)?;
                    let _ = self.outbox.mark_stale_in_flight_ambiguous(
                        connection_id,
                        lease.lease_seq,
                        now_ms,
                    )?;
                    let stored =
                        self.set_status(connection_id, SlackConnectionStatus::Connected, None)?;
                    self.maybe_prune_periodic(now_ms);
                    self.build_public_config(&stored, now_ms)
                })();
                match post_acquire {
                    Ok(cfg) => Ok(cfg),
                    Err(err) => {
                        let _ =
                            self.leases
                                .release(connection_id, machine_id, lease.lease_seq, now_ms);
                        let _ = self.record_error_with_status(
                            connection_id,
                            SlackConnectionStatus::Error,
                            &err.to_string(),
                        );
                        Err(err)
                    }
                }
            }
            Err(err) => {
                let status = match &err {
                    LeaseError::HeldByOther { .. } => SlackConnectionStatus::Reconnecting,
                    _ => SlackConnectionStatus::Error,
                };
                let _ = self.record_error_with_status(connection_id, status, &err.to_string());
                Err(SlackManagerError::Lease(err))
            }
        }
    }

    /// Renews the Socket Mode control lease. If the lease was lost or superseded by a higher
    /// fence, transitions status to `Reconnecting` and signals sidecar shutdown.
    pub fn renew_lease(
        &self,
        connection_id: &str,
        machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<SlackLeaseRenewOutcome, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        match self
            .leases
            .renew(connection_id, machine_id, lease_seq, now_ms)
        {
            Ok(state) => {
                self.set_status(connection_id, SlackConnectionStatus::Connected, None)?;
                self.maybe_prune_periodic(now_ms);
                Ok(SlackLeaseRenewOutcome::Renewed(state))
            }
            Err(err) => {
                let redacted = self.redact_for_connection(connection_id, &err.to_string());
                let _ = self.set_status(
                    connection_id,
                    SlackConnectionStatus::Reconnecting,
                    Some(redacted.clone()),
                );
                Ok(SlackLeaseRenewOutcome::Lost {
                    shutdown_sidecar: true,
                    reason: redacted,
                })
            }
        }
    }

    /// Releases the Socket Mode lease (when held by `machine_id`) and transitions to `Disabled`.
    pub fn stop_connection(
        &self,
        connection_id: &str,
        machine_id: &str,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        if let Some(current) = self.leases.state(connection_id, now_ms)?
            && current.active
            && current.holder_machine_id.as_deref() == Some(machine_id)
        {
            let _ = self
                .leases
                .release(connection_id, machine_id, current.lease_seq, now_ms);
        }
        let stored = self.set_status(connection_id, SlackConnectionStatus::Disabled, None)?;
        self.build_public_config(&stored, now_ms)
    }

    /// Reconnects a connection by releasing any lease held by `machine_id` (forcing a strictly
    /// monotonic `lease_seq` bump), clearing transient error state, and reacquiring the lease.
    pub fn reconnect_connection(
        &self,
        connection_id: &str,
        machine_id: &str,
        now_ms: u64,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.ensure_enabled(connection_id)?;
        self.ensure_required_credentials(connection_id)?;

        self.set_status(connection_id, SlackConnectionStatus::Reconnecting, None)?;
        let current = match self.leases.state(connection_id, now_ms) {
            Ok(state) => state,
            Err(err) => {
                let _ = self.record_error_with_status(
                    connection_id,
                    SlackConnectionStatus::Error,
                    &err.to_string(),
                );
                return Err(SlackManagerError::Lease(err));
            }
        };
        if let Some(current) = current
            && current.holder_machine_id.as_deref() == Some(machine_id)
        {
            let _ = self
                .leases
                .release(connection_id, machine_id, current.lease_seq, now_ms);
        }
        self.start_connection(connection_id, machine_id, now_ms)
    }

    /// Verifies credential presence (and invokes [`SlackTokenVerifier`] when installed) plus
    /// lease/connection readiness without ever exposing raw tokens.
    pub fn test_ping(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<SlackPingReport, SlackManagerError> {
        let mut stored = {
            let map = self
                .connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.get(connection_id)
                .cloned()
                .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))?
        };

        if let Some(verifier) = &self.token_verifier {
            let app_token = self.get_secret_string(&app_token_secret_name(connection_id))?;
            let bot_token = self.get_secret_string(&bot_token_secret_name(connection_id))?;
            if let (Some(app_token), Some(bot_token)) = (app_token, bot_token) {
                let identity = match self.verify_tokens_redacted(
                    verifier.as_ref(),
                    connection_id,
                    &app_token,
                    &bot_token,
                    None,
                ) {
                    Ok(identity) => identity,
                    Err(err) => {
                        let _ = self.record_error_with_status(
                            connection_id,
                            SlackConnectionStatus::Error,
                            &err.to_string(),
                        );
                        return Err(err);
                    }
                };
                if let Some(expected_team) = stored
                    .team_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && expected_team != identity.team_id
                {
                    let err = SlackManagerError::WorkspaceMismatch {
                        expected: expected_team.to_owned(),
                        actual: identity.team_id,
                    };
                    let _ = self.record_error_with_status(
                        connection_id,
                        SlackConnectionStatus::Error,
                        &err.to_string(),
                    );
                    return Err(err);
                }
                {
                    let mut map = self
                        .connections
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Some(conn) = map.get_mut(connection_id) {
                        if conn.team_id.is_some() {
                            conn.check_team(&identity.team_id)?;
                        }
                        if let Some(name) = &identity.team_name {
                            self.record_team_name(connection_id, &identity.team_id, name);
                        }
                        conn.team_id = Some(identity.team_id);
                        if identity.team_name.is_some() {
                            conn.team_name = identity.team_name;
                        }
                        conn.bot_user_id = Some(identity.bot_user_id);
                        stored = conn.clone();
                    }
                }
                self.persist_connection(&stored)?;
            }
        }

        let cfg = self.build_public_config(&stored, now_ms)?;
        let lease_active = cfg.lease.as_ref().is_some_and(|l| l.active);
        let lease_seq = cfg.lease.as_ref().map(|l| l.lease_seq);
        let ready = cfg.enabled
            && cfg.has_app_token
            && cfg.has_bot_token
            && lease_active
            && cfg.status == SlackConnectionStatus::Connected;
        let message = if !cfg.enabled {
            "connection is disabled".to_owned()
        } else if !cfg.has_app_token || !cfg.has_bot_token {
            "missing required Slack tokens".to_owned()
        } else if !lease_active {
            "control lease is not active".to_owned()
        } else if cfg.status != SlackConnectionStatus::Connected {
            format!("connection status is {:?}", cfg.status)
        } else {
            "ready".to_owned()
        };
        Ok(SlackPingReport {
            connection_id: cfg.connection_id,
            ready,
            status: cfg.status,
            has_app_token: cfg.has_app_token,
            has_bot_token: cfg.has_bot_token,
            has_signing_secret: cfg.has_signing_secret,
            lease_active,
            lease_seq,
            message,
        })
    }

    /// The two tokens the Socket Mode bridge needs, read from the write-only secret store. Only
    /// the host's bridge start uses this; the value never reaches a reply, a log or an error.
    pub fn socket_credentials(
        &self,
        connection_id: &str,
    ) -> Result<SlackSocketCredentials, SlackManagerError> {
        self.ensure_required_credentials(connection_id)?;
        let app_token = self
            .get_secret_string(&app_token_secret_name(connection_id))?
            .ok_or_else(|| SlackManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "app_token",
            })?;
        let bot_token = self
            .get_secret_string(&bot_token_secret_name(connection_id))?
            .ok_or_else(|| SlackManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "bot_token",
            })?;
        Ok(SlackSocketCredentials {
            app_token,
            bot_token,
        })
    }
}
