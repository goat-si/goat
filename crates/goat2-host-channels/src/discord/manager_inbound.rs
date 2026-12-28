//! Two-phase inbound Discord event admission (`admit_event` + `commit_admitted`), pinned and
//! deleted-bot routing, and fenced outbox delivery for [`DiscordChannelManager`].

use std::collections::BTreeMap;

use goat2_contracts::{
    BotId, ChannelAuthMode, ChannelBotBinding, ChannelConnectionMode, ChannelLinkCodeView,
    ChannelScope, ChannelScopeOption, DISCORD_CONVERSATION_THREAD_PREFIX,
    DISCORD_UNLINKED_THREAD_PREFIX, InputSource, RuntimeMode,
};

use super::config_store::{
    DISCORD_LINK_CODE_TTL_MS, DiscordDedupKeyKind, DiscordOutboxEnqueueOutcome,
    DiscordOutboxEnqueueRequest, DiscordOutboxEntry, RedeemLinkOutcome,
};
use super::manager::{
    DiscordChannelManager, DiscordManagerError, DiscordUnlinkResult, format_epoch_ms_rfc3339,
};
use super::rest::{DiscordSendMessageRequest, SendOutcome};
use super::{DiscordLeaseError, redact_discord_error};
use crate::slack_bridge::short_hash;

const MAX_REACHABLE_BOT_SUGGESTIONS: usize = 12;

/// Live bot catalog passed into [`DiscordChannelManager::admit_event`] for pinned/deleted-bot
/// routing parity with GOAT 1.
#[derive(Debug, Clone, Default)]
pub struct DiscordBotCatalog {
    /// Active, ready bots (`bot_id -> display_name`).
    pub active_bots: BTreeMap<String, String>,
    /// Deleted bots (`bot_id -> last_known_name`) so pinned conversations get deterministic notices.
    pub deleted_bots: BTreeMap<String, String>,
}

/// Normalized inbound Discord event evaluated by two-phase admission (`admit_event`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordInboundEvent {
    pub connection_id: String,
    pub holder_machine_id: String,
    pub lease_seq: u64,
    pub message_id: Option<String>,
    pub interaction_id: Option<String>,
    pub guild_id: Option<String>,
    pub guild_name: Option<String>,
    pub channel_id: String,
    pub channel_name: Option<String>,
    pub discord_thread_id: Option<String>,
    pub is_direct_message: bool,
    pub user_id: String,
    pub username: Option<String>,
    pub author_is_bot: bool,
    pub text: String,
    pub has_attachments: bool,
    pub requested_runtime_mode: Option<RuntimeMode>,
}

/// Dedup keys returned by [`DiscordChannelManager::admit_event`] and committed only after the
/// host persists the accepted input (`commit_admitted`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordDedupKeys {
    pub connection_id: String,
    pub message_id: Option<String>,
    pub interaction_id: Option<String>,
}

/// Authorized, deduplicated Discord input ready for host thread dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedDiscordInput {
    pub connection_id: String,
    pub conversation_key: String,
    pub existing_thread_id: Option<String>,
    pub suggested_thread_id: String,
    pub start_new_conversation: bool,
    pub input_source: InputSource,
    pub text: String,
    pub goat_account_id: Option<String>,
    pub linked: bool,
    pub effective_runtime_mode: RuntimeMode,
    pub target_bot_id: Option<BotId>,
    pub dedup_keys: DiscordDedupKeys,
}

/// Reason an inbound Discord message was denied before reaching a GOAT thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscordAuthDenyReason {
    ConnectionDisabled,
    EmptyChannelId,
    EmptyUserId,
    GuildMismatch { expected: String, actual: String },
    ChannelNotAllowed { channel_id: String },
    AccountNotLinked,
}

/// Outcome of [`DiscordChannelManager::admit_event`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscordIngestOutcome {
    Accepted(Box<AcceptedDiscordInput>),
    AccountLinked {
        account_id: String,
        external_user_id: String,
    },
    LinkCodeRejected {
        remaining_attempts: u32,
    },
    LinkCodeLockedOut {
        locked_until_ms: u64,
    },
    Duplicate {
        key_kind: DiscordDedupKeyKind,
    },
    Denied {
        reason: DiscordAuthDenyReason,
    },
    RejectedStaleLease {
        error: DiscordLeaseError,
    },
    BotNotice {
        conversation_key: String,
        message: String,
    },
    OwnMessage,
}

impl DiscordChannelManager {
    pub fn issue_link_code(
        &self,
        connection_id: &str,
        account_id: &str,
        now_ms: u64,
    ) -> Result<ChannelLinkCodeView, DiscordManagerError> {
        self.issue_link_code_with_ceiling(
            connection_id,
            account_id,
            RuntimeMode::FullAccess,
            now_ms,
            DISCORD_LINK_CODE_TTL_MS,
        )
    }

    pub fn issue_link_code_with_ceiling(
        &self,
        connection_id: &str,
        account_id: &str,
        ceiling: RuntimeMode,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<ChannelLinkCodeView, DiscordManagerError> {
        self.require_connection(connection_id)?;
        let issued =
            self.store()
                .issue_link_code(connection_id, account_id, ceiling, now_ms, ttl_ms)?;
        Ok(ChannelLinkCodeView {
            code: issued.code,
            expires_at: format_epoch_ms_rfc3339(issued.expires_at_ms),
            deep_link_url: None,
        })
    }

    pub fn redeem_link_code(
        &self,
        connection_id: &str,
        external_user_id: &str,
        code: &str,
        display_name: Option<&str>,
        now_ms: u64,
    ) -> Result<RedeemLinkOutcome, DiscordManagerError> {
        self.require_connection(connection_id)?;
        Ok(self.store().redeem_link_code(
            connection_id,
            external_user_id,
            code,
            display_name,
            now_ms,
        )?)
    }

    /// Atomically unlinks an external Discord user AND purges their pending outbox replies.
    pub fn unlink_user(
        &self,
        connection_id: &str,
        external_user_id: &str,
    ) -> Result<DiscordUnlinkResult, DiscordManagerError> {
        self.require_connection(connection_id)?;
        let (removed, purged_outbox_rows) = self.store().unlink_user_and_purge_outbox(
            connection_id,
            external_user_id,
            crate::unified_manager::now_ms(),
        )?;
        Ok(DiscordUnlinkResult {
            removed,
            purged_outbox_rows,
        })
    }

    pub async fn list_scopes(
        &self,
        connection_id: &str,
    ) -> Result<Vec<ChannelScopeOption>, DiscordManagerError> {
        let record = self.require_connection(connection_id)?;
        let Some(guild_id) = record.guild_id.as_deref() else {
            return Ok(Vec::new());
        };
        if record.mode == ChannelConnectionMode::OAuthManaged {
            return Ok(Vec::new());
        }
        let Some(token) = self.load_bot_token(connection_id)? else {
            return Err(DiscordManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "bot_token",
            });
        };
        self.api()
            .list_guild_channels(&token, guild_id)
            .await
            .map_err(|err| {
                let secrets = self.collect_secrets_with(connection_id, Some(token.expose()));
                let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
                DiscordManagerError::Api(redact_discord_error(&err.to_string(), &refs))
            })
    }

    pub fn ingest_event(
        &self,
        event: DiscordInboundEvent,
        bot_catalog: Option<&DiscordBotCatalog>,
        now_ms: u64,
    ) -> Result<DiscordIngestOutcome, DiscordManagerError> {
        let outcome = self.admit_event(event, bot_catalog, now_ms)?;
        if let DiscordIngestOutcome::Accepted(accepted) = &outcome {
            self.commit_admitted(&accepted.dedup_keys, now_ms)?;
        }
        Ok(outcome)
    }

    pub fn admit_event(
        &self,
        event: DiscordInboundEvent,
        bot_catalog: Option<&DiscordBotCatalog>,
        now_ms: u64,
    ) -> Result<DiscordIngestOutcome, DiscordManagerError> {
        let record = self.require_connection(&event.connection_id)?;

        // 1. Strict monotonic lease fence check first.
        if let Err(error) = self.leases().verify_fence(
            &event.connection_id,
            &event.holder_machine_id,
            event.lease_seq,
            now_ms,
        ) {
            return Ok(DiscordIngestOutcome::RejectedStaleLease { error });
        }

        // 2. Drop bot / self-echo messages immediately.
        if event.author_is_bot
            || record
                .bot_user_id
                .as_deref()
                .is_some_and(|id| id == event.user_id)
        {
            return Ok(DiscordIngestOutcome::OwnMessage);
        }

        if !record.enabled {
            return Ok(DiscordIngestOutcome::Denied {
                reason: DiscordAuthDenyReason::ConnectionDisabled,
            });
        }

        let channel_id = event.channel_id.trim();
        let user_id = event.user_id.trim();
        if channel_id.is_empty() {
            return Ok(DiscordIngestOutcome::Denied {
                reason: DiscordAuthDenyReason::EmptyChannelId,
            });
        }
        if user_id.is_empty() {
            return Ok(DiscordIngestOutcome::Denied {
                reason: DiscordAuthDenyReason::EmptyUserId,
            });
        }

        if let (Some(expected_guild), Some(actual_guild)) =
            (record.guild_id.as_deref(), event.guild_id.as_deref())
            && !actual_guild.trim().is_empty()
            && expected_guild != actual_guild.trim()
        {
            return Ok(DiscordIngestOutcome::Denied {
                reason: DiscordAuthDenyReason::GuildMismatch {
                    expected: expected_guild.to_owned(),
                    actual: actual_guild.trim().to_owned(),
                },
            });
        }

        // 3. Link-code redemption (`/link <CODE>` in DM or slash interaction; bare `link <CODE>` DM-only).
        let is_interaction = event.interaction_id.is_some();
        match parse_link_command(&event.text, event.is_direct_message, is_interaction) {
            LinkCommandMatch::Code(code) => {
                if let Some(kind) = self.check_event_duplicate(&event, now_ms)? {
                    return Ok(DiscordIngestOutcome::Duplicate { key_kind: kind });
                }
                return match self.store().redeem_link_code(
                    &event.connection_id,
                    user_id,
                    code,
                    event.username.as_deref(),
                    now_ms,
                )? {
                    RedeemLinkOutcome::Linked { account_id } => {
                        self.record_event_dedup(&event, now_ms)?;
                        Ok(DiscordIngestOutcome::AccountLinked {
                            account_id,
                            external_user_id: user_id.to_owned(),
                        })
                    }
                    RedeemLinkOutcome::InvalidOrExpired { remaining_attempts } => {
                        Ok(DiscordIngestOutcome::LinkCodeRejected { remaining_attempts })
                    }
                    RedeemLinkOutcome::LockedOut { locked_until_ms } => {
                        Ok(DiscordIngestOutcome::LinkCodeLockedOut { locked_until_ms })
                    }
                };
            }
            LinkCommandMatch::Malformed => {
                let conversation_key = build_conversation_key(
                    event.guild_id.as_deref(),
                    channel_id,
                    event.discord_thread_id.as_deref(),
                    event.is_direct_message,
                );
                return Ok(DiscordIngestOutcome::BotNotice {
                    conversation_key,
                    message:
                        "Usage: /link <12-character code from GOAT Settings > Channels > Discord>"
                            .into(),
                });
            }
            LinkCommandMatch::None => {}
        }

        // 4. Channel scope enforcement (`Listed` restricts non-DM guild channels).
        if !crate::channel_scope::channel_in_scope(
            record.channel_scope == ChannelScope::Listed,
            &record.allowed_scope_ids,
            event.is_direct_message,
            channel_id,
            event.discord_thread_id.as_deref(),
        ) {
            return Ok(DiscordIngestOutcome::Denied {
                reason: DiscordAuthDenyReason::ChannelNotAllowed {
                    channel_id: channel_id.to_owned(),
                },
            });
        }

        // 5. Identity authorization (`Linked` default; `Workspace` never admits unlinked DMs because
        //    DMs carry no guild membership proof).
        let link = self
            .store()
            .lookup_user_link(&event.connection_id, user_id)?;
        let requested_mode = event
            .requested_runtime_mode
            .clone()
            .unwrap_or(RuntimeMode::FullAccess);
        let (goat_account_id, linked, linked_display_name, effective_runtime_mode) =
            match (record.auth_mode, link) {
                (_, Some(linked_user)) => (
                    Some(linked_user.account_id),
                    true,
                    linked_user.display_name,
                    cap_runtime_mode(&requested_mode, &linked_user.runtime_mode_ceiling),
                ),
                (_, None) if event.is_direct_message => {
                    return Ok(DiscordIngestOutcome::Denied {
                        reason: DiscordAuthDenyReason::AccountNotLinked,
                    });
                }
                (ChannelAuthMode::Linked, None) => {
                    return Ok(DiscordIngestOutcome::Denied {
                        reason: DiscordAuthDenyReason::AccountNotLinked,
                    });
                }
                (ChannelAuthMode::Workspace, None) => (
                    None,
                    false,
                    None,
                    cap_runtime_mode(&requested_mode, &record.unlinked_runtime_mode_ceiling),
                ),
            };

        // 6. Read-only dedup check (committed only via `commit_admitted`).
        if let Some(kind) = self.check_event_duplicate(&event, now_ms)? {
            return Ok(DiscordIngestOutcome::Duplicate { key_kind: kind });
        }

        // 7. Pinned-conversation / deleted-bot / `bot_bindings` routing + `/goat` & `/new` parsing.
        let conversation_key = build_conversation_key(
            event.guild_id.as_deref(),
            channel_id,
            event.discord_thread_id.as_deref(),
            event.is_direct_message,
        );
        let (normalized_text, start_new_conversation) = match parse_discord_prompt_command(
            &event.text,
        ) {
            PromptCommandMatch::Goat(rest) => {
                if rest.is_empty() && !event.has_attachments {
                    return Ok(DiscordIngestOutcome::BotNotice {
                            conversation_key,
                            message: "Please include a message after /goat (for example: /goat summarize today's updates).".into(),
                        });
                }
                (rest.to_owned(), false)
            }
            PromptCommandMatch::New(rest) => {
                if rest.is_empty() && !event.has_attachments {
                    return Ok(DiscordIngestOutcome::BotNotice {
                            conversation_key,
                            message: "Please include a message after /new to start a fresh GOAT conversation.".into(),
                        });
                }
                (rest.to_owned(), true)
            }
            PromptCommandMatch::Plain => (event.text.clone(), false),
        };

        let existing_conv = if start_new_conversation {
            None
        } else {
            self.store()
                .get_conversation_by_key(&event.connection_id, &conversation_key)?
        };

        let target_bot_id = if let Some(ref conv) = existing_conv {
            if let Some(ref pinned) = conv.pinned_bot_id {
                if let Some(catalog) = bot_catalog
                    && !catalog.active_bots.contains_key(pinned.as_str())
                {
                    let label = catalog
                        .deleted_bots
                        .get(pinned.as_str())
                        .map(String::as_str)
                        .unwrap_or(pinned.as_str());
                    return Ok(DiscordIngestOutcome::BotNotice {
                        conversation_key,
                        message: format!(
                            "{label} was deleted. Restore it in GOAT or start a new Discord thread."
                        ),
                    });
                }
                Some(pinned.clone())
            } else {
                None
            }
        } else {
            let bound = resolve_discord_bot_binding(
                &record.bot_bindings,
                event.discord_thread_id.as_deref(),
                channel_id,
                event.guild_id.as_deref(),
            );
            if let (Some(bot), Some(catalog)) = (&bound, bot_catalog)
                && !catalog.active_bots.contains_key(bot.as_str())
            {
                let reachable = format_reachable_bots(catalog);
                return Ok(DiscordIngestOutcome::BotNotice {
                    conversation_key,
                    message: format!(
                        "Bound bot {} is unavailable. Reachable bots: {reachable}",
                        bot.as_str()
                    ),
                });
            }
            bound
        };

        let prefix = if linked {
            DISCORD_CONVERSATION_THREAD_PREFIX
        } else {
            DISCORD_UNLINKED_THREAD_PREFIX
        };
        let suggested_thread_id = existing_conv
            .as_ref()
            .map(|c| c.thread_id.clone())
            .unwrap_or_else(
                || match event.interaction_id.as_ref().or(event.message_id.as_ref()) {
                    // No stored conversation leads a redelivered /new back to the thread it opened.
                    Some(id) if start_new_conversation => {
                        let parts = [event.connection_id.as_str(), conversation_key.as_str(), id];
                        format!("{prefix}{}", short_hash(&parts))
                    }
                    _ => format!("{prefix}{}", uuid::Uuid::new_v4().simple()),
                },
            );

        let dedup_keys = DiscordDedupKeys {
            connection_id: event.connection_id.clone(),
            message_id: event.message_id.clone(),
            interaction_id: event.interaction_id.clone(),
        };
        let message_id_str = event
            .message_id
            .clone()
            .or_else(|| event.interaction_id.clone())
            .unwrap_or_default();
        let guild_name = event
            .guild_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                if event.guild_id.is_some() && record.guild_id == event.guild_id {
                    record.guild_name.clone().filter(|s| !s.trim().is_empty())
                } else {
                    None
                }
            });
        let channel_name = event.channel_name.filter(|s| !s.trim().is_empty());
        let user_name = event
            .username
            .filter(|s| !s.trim().is_empty())
            .or_else(|| linked_display_name.filter(|s| !s.trim().is_empty()));
        let input_source = InputSource::Discord {
            connection_id: event.connection_id.clone(),
            guild_id: event.guild_id,
            guild_name,
            channel_id: event.channel_id,
            channel_name,
            thread_id: event.discord_thread_id,
            user_id: event.user_id,
            user_name,
            is_direct_message: Some(event.is_direct_message),
            message_id: message_id_str,
        };

        Ok(DiscordIngestOutcome::Accepted(Box::new(
            AcceptedDiscordInput {
                connection_id: event.connection_id,
                conversation_key,
                existing_thread_id: existing_conv.map(|c| c.thread_id),
                suggested_thread_id,
                start_new_conversation,
                input_source,
                text: normalized_text,
                goat_account_id,
                linked,
                effective_runtime_mode,
                target_bot_id,
                dedup_keys,
            },
        )))
    }

    pub fn commit_admitted(
        &self,
        keys: &DiscordDedupKeys,
        now_ms: u64,
    ) -> Result<(), DiscordManagerError> {
        if let Some(mid) = keys.message_id.as_deref() {
            self.store().record_dedup_key(
                &keys.connection_id,
                DiscordDedupKeyKind::MessageId,
                mid,
                now_ms,
            )?;
        }
        if let Some(iid) = keys.interaction_id.as_deref() {
            self.store().record_dedup_key(
                &keys.connection_id,
                DiscordDedupKeyKind::InteractionId,
                iid,
                now_ms,
            )?;
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Fenced outbox enqueue & flush
    // -------------------------------------------------------------------------

    pub fn enqueue_outbox_reply(
        &self,
        req: DiscordOutboxEnqueueRequest,
        holder_machine_id: &str,
        now_ms: u64,
    ) -> Result<DiscordOutboxEnqueueOutcome, DiscordManagerError> {
        self.leases()
            .verify_fence(&req.connection_id, holder_machine_id, req.lease_seq, now_ms)?;
        Ok(self.store().enqueue_outbox(req, now_ms)?)
    }

    /// Flushes due `pending` outbox rows under `lease_seq` via [`DiscordApiClient::send_message`].
    /// Never retries `ambiguous` or `dead_letter` rows.
    pub async fn flush_outbox(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<DiscordOutboxEntry>, DiscordManagerError> {
        self.leases()
            .verify_fence(connection_id, holder_machine_id, lease_seq, now_ms)?;
        let Some(token) = self.load_bot_token(connection_id)? else {
            return Err(DiscordManagerError::MissingCredentials {
                connection_id: connection_id.to_owned(),
                missing: "bot_token",
            });
        };

        let claimed = self
            .store()
            .claim_due_outbox(connection_id, lease_seq, now_ms, limit)?;
        let extra_secrets = self.collect_secrets_with(connection_id, Some(token.expose()));
        let secret_refs: Vec<&str> = extra_secrets.iter().map(String::as_str).collect();

        let mut results = Vec::with_capacity(claimed.len());
        for entry in claimed {
            let target_channel = entry
                .discord_thread_id
                .as_deref()
                .unwrap_or(&entry.channel_id)
                .to_owned();
            let outcome = self
                .api()
                .send_message(
                    &token,
                    &DiscordSendMessageRequest {
                        channel_id: target_channel,
                        content: entry.text.clone(),
                        reply_to_message_id: entry.reply_to_message_id.clone(),
                        components: None,
                    },
                )
                .await;
            let updated = match outcome {
                SendOutcome::Delivered { message_id } => self.store().mark_outbox_delivered(
                    &entry.outbox_id,
                    lease_seq,
                    &message_id,
                    now_ms,
                )?,
                SendOutcome::Retryable {
                    message,
                    retry_after_ms,
                } => self.store().mark_outbox_retryable(
                    &entry.outbox_id,
                    lease_seq,
                    &message,
                    Some(retry_after_ms),
                    &secret_refs,
                    now_ms,
                )?,
                SendOutcome::Permanent { message, .. } => {
                    self.store().mark_outbox_permanent_failed(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &secret_refs,
                        now_ms,
                    )?
                }
                SendOutcome::Ambiguous { message } => self.store().mark_outbox_ambiguous(
                    &entry.outbox_id,
                    lease_seq,
                    &message,
                    &secret_refs,
                    now_ms,
                )?,
            };
            results.push(updated);
        }
        Ok(results)
    }

    fn check_event_duplicate(
        &self,
        event: &DiscordInboundEvent,
        now_ms: u64,
    ) -> Result<Option<DiscordDedupKeyKind>, DiscordManagerError> {
        if let Some(mid) = event.message_id.as_deref()
            && self.store().is_duplicate_key(
                &event.connection_id,
                DiscordDedupKeyKind::MessageId,
                mid,
                now_ms,
            )?
        {
            return Ok(Some(DiscordDedupKeyKind::MessageId));
        }
        if let Some(iid) = event.interaction_id.as_deref()
            && self.store().is_duplicate_key(
                &event.connection_id,
                DiscordDedupKeyKind::InteractionId,
                iid,
                now_ms,
            )?
        {
            return Ok(Some(DiscordDedupKeyKind::InteractionId));
        }
        Ok(None)
    }

    fn record_event_dedup(
        &self,
        event: &DiscordInboundEvent,
        now_ms: u64,
    ) -> Result<(), DiscordManagerError> {
        if let Some(mid) = event.message_id.as_deref() {
            self.store().record_dedup_key(
                &event.connection_id,
                DiscordDedupKeyKind::MessageId,
                mid,
                now_ms,
            )?;
        }
        if let Some(iid) = event.interaction_id.as_deref() {
            self.store().record_dedup_key(
                &event.connection_id,
                DiscordDedupKeyKind::InteractionId,
                iid,
                now_ms,
            )?;
        }
        Ok(())
    }
}

pub fn build_conversation_key(
    guild_id: Option<&str>,
    channel_id: &str,
    discord_thread_id: Option<&str>,
    is_direct_message: bool,
) -> String {
    if is_direct_message {
        return format!("dm:{}", channel_id.trim());
    }
    let guild = guild_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("guild");
    match discord_thread_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(tid) => format!("{guild}:{}:{tid}", channel_id.trim()),
        None => format!("{guild}:{}", channel_id.trim()),
    }
}

fn resolve_discord_bot_binding(
    bindings: &[ChannelBotBinding],
    thread_id: Option<&str>,
    channel_id: &str,
    guild_id: Option<&str>,
) -> Option<BotId> {
    if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(b) = bindings.iter().find(|b| b.scope_id.trim() == tid)
    {
        return Some(b.bot_id.clone());
    }
    if let Some(b) = bindings
        .iter()
        .find(|b| b.scope_id.trim() == channel_id.trim())
    {
        return Some(b.bot_id.clone());
    }
    if let Some(gid) = guild_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(b) = bindings.iter().find(|b| b.scope_id.trim() == gid)
    {
        return Some(b.bot_id.clone());
    }
    None
}

fn format_reachable_bots(catalog: &DiscordBotCatalog) -> String {
    let names: Vec<&str> = catalog
        .active_bots
        .values()
        .map(String::as_str)
        .take(MAX_REACHABLE_BOT_SUGGESTIONS)
        .collect();
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

enum LinkCommandMatch<'a> {
    Code(&'a str),
    Malformed,
    None,
}

fn parse_link_command(text: &str, is_dm: bool, is_interaction: bool) -> LinkCommandMatch<'_> {
    let mut parts = text.split_whitespace();
    let Some(cmd) = parts.next() else {
        return LinkCommandMatch::None;
    };
    let is_slash_link = cmd.eq_ignore_ascii_case("/link");
    let is_bare_link = cmd.eq_ignore_ascii_case("link");
    if is_slash_link && (is_dm || is_interaction) {
        return match (parts.next(), parts.next()) {
            (Some(code), None) => LinkCommandMatch::Code(code),
            _ => LinkCommandMatch::Malformed,
        };
    }
    if is_bare_link && is_dm {
        return match (parts.next(), parts.next()) {
            (Some(code), None) => LinkCommandMatch::Code(code),
            _ => LinkCommandMatch::None,
        };
    }
    LinkCommandMatch::None
}

/// Extracts the code from a Discord `/link <code>` or `link <code>` command for connection routing.
pub(crate) fn extract_discord_link_code(text: &str) -> Option<&str> {
    match parse_link_command(text, true, true) {
        LinkCommandMatch::Code(code) => Some(code),
        LinkCommandMatch::Malformed | LinkCommandMatch::None => None,
    }
}

enum PromptCommandMatch<'a> {
    Goat(&'a str),
    New(&'a str),
    Plain,
}

fn parse_discord_prompt_command(text: &str) -> PromptCommandMatch<'_> {
    let trimmed = text.trim();
    if let Some(rest) = strip_command_word(trimmed, "/goat") {
        return PromptCommandMatch::Goat(rest);
    }
    if let Some(rest) = strip_command_word(trimmed, "/new") {
        return PromptCommandMatch::New(rest);
    }
    PromptCommandMatch::Plain
}

fn strip_command_word<'a>(trimmed: &'a str, cmd: &str) -> Option<&'a str> {
    let prefix = trimmed.get(..cmd.len())?;
    if !prefix.eq_ignore_ascii_case(cmd) {
        return None;
    }
    let after = &trimmed[cmd.len()..];
    if after.is_empty() {
        return Some("");
    }
    if after.chars().next().is_some_and(char::is_whitespace) {
        return Some(after.trim_start());
    }
    None
}

fn cap_runtime_mode(requested: &RuntimeMode, ceiling: &RuntimeMode) -> RuntimeMode {
    let rank = |m: &RuntimeMode| match m {
        RuntimeMode::ApprovalRequired => Some(0u8),
        RuntimeMode::AutoAcceptEdits => Some(1),
        RuntimeMode::Auto => Some(2),
        RuntimeMode::FullAccess => Some(3),
        RuntimeMode::Unknown(_) => None,
    };
    let (Some(req_r), Some(ceil_r)) = (rank(requested), rank(ceiling)) else {
        return RuntimeMode::ApprovalRequired;
    };
    if req_r <= ceil_r {
        requested.clone()
    } else {
        ceiling.clone()
    }
}
