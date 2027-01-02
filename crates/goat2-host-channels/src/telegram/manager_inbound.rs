//! [`TelegramChannelManager`] two-phase inbound admission (`admit_event` + `commit_admitted`)
//! and lease-fenced outbox flushing (`enqueue_reply` + `flush_outbox`).

use std::collections::BTreeSet;

use goat2_contracts::{
    BotId, ChannelAuthMode, ChannelBotBinding, ChannelConnectionMode, ChannelLinkCodeView,
    ChannelScope, ChannelScopeOption, InputSource, RuntimeMode,
    TELEGRAM_CONVERSATION_THREAD_PREFIX, TELEGRAM_UNLINKED_THREAD_PREFIX,
};

use crate::app_links::app_links_to_titles;
use crate::slack::auth::cap_runtime_mode;
use crate::slack::lease::LeaseError;

use super::InboundOrigin;
use super::bot_api::{SendMessageOutcome, SendMessageRequest};
use super::config_store::{
    RedeemTelegramLinkOutcome, TELEGRAM_LINK_CODE_TTL_MS, TelegramOutboxEnqueueOutcome,
    TelegramOutboxEnqueueRequest, TelegramOutboxStatus,
};
use super::format::{
    build_conversation_key, markdown_to_telegram_html, normalize_message_thread_id, parse_chat_id,
    parse_createbot_command, parse_link_command, parse_new_command, parse_start_payload,
};
use super::manager::{
    MANAGED_ATTACHMENT_INBOUND_NOTICE, TelegramChannelManager, TelegramManagerError,
    TelegramUnlinkResult, ms_to_rfc3339,
};
use super::rate_limit::is_group_chat_id;

/// Metadata for a single inbound Telegram file/document/photo attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramInboundAttachmentMeta {
    pub file_id: String,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: Option<u64>,
}

/// Structured metadata-only attachment notice emitted in `OAuthManaged` mode (0 token leak).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramManagedAttachmentNotice {
    pub file_id: String,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: Option<u64>,
    pub notice: String,
}

/// Normalized inbound Telegram update/message ready for two-phase admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramInboundEvent {
    pub connection_id: String,
    pub holder_machine_id: String,
    pub lease_seq: u64,
    pub update_id: Option<i64>,
    /// The updates of the album's other parts.
    pub album_update_ids: Vec<i64>,
    pub callback_query_id: Option<String>,
    pub chat_id: String,
    pub chat_title: Option<String>,
    pub message_thread_id: Option<i64>,
    pub is_direct_message: bool,
    pub user_id: String,
    pub user_display_name: Option<String>,
    pub is_bot: bool,
    pub message_id: String,
    pub text: String,
    pub requested_runtime_mode: Option<RuntimeMode>,
    pub attachments: Vec<TelegramInboundAttachmentMeta>,
    /// Active, non-deleted GOAT bot IDs for checking pinned-conversation bot availability.
    pub active_bot_ids: Option<Vec<BotId>>,
}

/// Dedup keys committed via [`TelegramChannelManager::commit_admitted`] after durable ingestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramDedupKeys {
    pub connection_id: String,
    pub update_id: Option<i64>,
    pub album_update_ids: Vec<i64>,
    pub callback_query_id: Option<String>,
}

/// Authorized inbound Telegram message ready to enter a GOAT thread mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedTelegramInput {
    pub(super) tool_session_id: uuid::Uuid,
    pub connection_id: String,
    pub conversation_key: String,
    pub suggested_thread_id_prefix: &'static str,
    pub input_source: InputSource,
    pub text: String,
    pub goat_account_id: Option<String>,
    pub linked: bool,
    pub effective_runtime_mode: RuntimeMode,
    pub bound_bot_id: Option<BotId>,
    pub normalized_message_thread_id: Option<i64>,
    /// Populated ONLY in BYOB mode so the host can call `getFile` + direct CDN download.
    pub byob_attachments: Vec<TelegramInboundAttachmentMeta>,
    /// Populated ONLY in Managed mode (structured metadata-only notice; zero token exposure).
    pub managed_attachment_notices: Vec<TelegramManagedAttachmentNotice>,
    pub dedup_keys: TelegramDedupKeys,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelegramAuthDenyReason {
    ConnectionDisabled,
    EmptyChatId,
    EmptyUserId,
    ChatNotAllowed { chat_id: String },
    AccountNotLinked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelegramIngestOutcome {
    Accepted(Box<AcceptedTelegramInput>),
    AccountLinked {
        goat_account_id: String,
        external_user_id: String,
        reply_chat_id: String,
        reply_message_thread_id: Option<i64>,
    },
    LinkCodeRejected {
        attempts_remaining: u32,
        reply_chat_id: String,
        reply_message_thread_id: Option<i64>,
    },
    LinkCodeLockedOut {
        retry_after_ms: u64,
        reply_chat_id: String,
        reply_message_thread_id: Option<i64>,
    },
    PinnedBotDeleted {
        bot_id: BotId,
        notice: String,
        reply_chat_id: String,
        reply_message_thread_id: Option<i64>,
    },
    ConversationReset {
        reply_chat_id: String,
        reply_message_thread_id: Option<i64>,
    },
    ManagedBotRequested {
        reply_chat_id: String,
        suggested_name: Option<String>,
        suggested_username: Option<String>,
    },
    EmptyMessage,
    Duplicate,
    Denied {
        reason: TelegramAuthDenyReason,
    },
    RejectedStaleLease {
        error: LeaseError,
    },
    OwnMessage,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelegramOutboxFlushReport {
    pub claimed: usize,
    pub delivered: usize,
    pub retried: usize,
    pub ambiguous: usize,
    pub dead_lettered: usize,
    pub fell_back_to_plain_text: usize,
}

impl TelegramChannelManager {
    pub fn issue_link_code(
        &self,
        connection_id: &str,
        account_id: &str,
        now_ms: u64,
    ) -> Result<ChannelLinkCodeView, TelegramManagerError> {
        let bot_username = {
            let map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            map.get(connection_id)
                .ok_or_else(|| TelegramManagerError::ConnectionNotFound(connection_id.to_owned()))?
                .persisted
                .bot_username
                .clone()
        };
        let issued = self.store.issue_link_code(
            connection_id,
            account_id,
            RuntimeMode::FullAccess,
            now_ms,
            TELEGRAM_LINK_CODE_TTL_MS,
        )?;
        let deep_link_url = bot_username
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(|u| {
                format!(
                    "https://t.me/{}?start={}",
                    u.trim_start_matches('@'),
                    issued.code
                )
            });
        Ok(ChannelLinkCodeView {
            code: issued.code,
            expires_at: ms_to_rfc3339(issued.expires_at_ms),
            deep_link_url,
        })
    }

    pub fn redeem_link_code(
        &self,
        connection_id: &str,
        external_user_id: &str,
        display_name: Option<&str>,
        code: &str,
        now_ms: u64,
    ) -> Result<RedeemTelegramLinkOutcome, TelegramManagerError> {
        self.ensure_exists(connection_id)?;
        Ok(self.store.redeem_link_code(
            connection_id,
            external_user_id,
            display_name,
            code,
            now_ms,
        )?)
    }

    pub fn unlink_user(
        &self,
        connection_id: &str,
        external_user_id: &str,
    ) -> Result<TelegramUnlinkResult, TelegramManagerError> {
        self.ensure_exists(connection_id)?;
        let (unlinked, purged_outbox_count) = self.store.unlink_user_and_purge_outbox(
            connection_id,
            external_user_id,
            crate::unified_manager::now_ms(),
        )?;
        Ok(TelegramUnlinkResult {
            unlinked,
            purged_outbox_count,
        })
    }

    pub fn list_scopes(
        &self,
        connection_id: &str,
    ) -> Result<Vec<ChannelScopeOption>, TelegramManagerError> {
        let persisted = {
            let map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
            map.get(connection_id)
                .map(|c| c.persisted.clone())
                .ok_or_else(|| TelegramManagerError::ConnectionNotFound(connection_id.to_owned()))?
        };
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        if let Some(chat_id) = persisted.chat_id.as_deref()
            && seen.insert(chat_id.to_owned())
        {
            out.push(ChannelScopeOption {
                id: chat_id.to_owned(),
                name: persisted
                    .chat_title
                    .clone()
                    .unwrap_or_else(|| format!("Chat {chat_id}")),
                is_private: parse_chat_id(chat_id).is_ok_and(|id| id > 0),
                is_member: true,
                kind: Some(if parse_chat_id(chat_id).is_ok_and(is_group_chat_id) {
                    "group".into()
                } else {
                    "dm".into()
                }),
            });
        }
        for conv in self.store.list_conversations(connection_id)? {
            if seen.insert(conv.conversation_key.clone()) {
                let kind = if conv.message_thread_id.is_some() {
                    "topic"
                } else if parse_chat_id(&conv.chat_id).is_ok_and(is_group_chat_id) {
                    "group"
                } else {
                    "dm"
                };
                out.push(ChannelScopeOption {
                    id: conv.conversation_key.clone(),
                    name: conv.conversation_key,
                    is_private: kind == "dm",
                    is_member: true,
                    kind: Some(kind.into()),
                });
            }
        }
        for scope_id in persisted
            .allowed_scope_ids
            .iter()
            .chain(persisted.bot_bindings.iter().map(|b| &b.scope_id))
        {
            if seen.insert(scope_id.clone()) {
                out.push(ChannelScopeOption {
                    id: scope_id.clone(),
                    name: scope_id.clone(),
                    is_private: false,
                    is_member: true,
                    kind: Some("chat".into()),
                });
            }
        }
        Ok(out)
    }

    pub(crate) fn poll_origin(&self, cid: &str) -> Option<InboundOrigin> {
        let connections = self.connections.lock().ok()?;
        let row = connections.get(cid)?;
        (row.persisted.enabled && row.persisted.mode == ChannelConnectionMode::Byob)
            .then_some(InboundOrigin::Poll(row.poll_generation))
    }

    /// Phase 1: validates lease fence, bot-loop guard, dedup (read-only), `/start <CODE>` or
    /// `link <CODE>` redemption, scope, `Linked`/`Workspace` auth + runtime-mode ceiling,
    /// forum-topic `(chat_id, message_thread_id)` pinned-bot routing, and Managed-mode
    /// metadata-only attachment isolation.
    pub fn admit_event(
        &self,
        event: TelegramInboundEvent,
        now_ms: u64,
    ) -> Result<TelegramIngestOutcome, TelegramManagerError> {
        self.admit_from_transport(event, now_ms, None)
    }

    /// Runtime origin is host-provided. Check it on the very snapshot whose
    /// generation accompanies the accepted input, before link codes or dedup.
    pub(crate) fn admit_from_transport(
        &self,
        event: TelegramInboundEvent,
        now_ms: u64,
        origin: Option<InboundOrigin>,
    ) -> Result<TelegramIngestOutcome, TelegramManagerError> {
        let stored = self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&event.connection_id)
            .cloned()
            .ok_or_else(|| TelegramManagerError::ConnectionNotFound(event.connection_id.clone()))?;

        let mismatched = match origin {
            Some(InboundOrigin::Managed) => {
                stored.persisted.mode != ChannelConnectionMode::OAuthManaged
                    || stored.persisted.chat_id.as_ref() != Some(&event.chat_id)
            }
            Some(InboundOrigin::Poll(generation)) => {
                stored.persisted.mode != ChannelConnectionMode::Byob
                    || generation != stored.poll_generation
            }
            None => false,
        };
        if mismatched {
            return Ok(TelegramIngestOutcome::Denied {
                reason: TelegramAuthDenyReason::ChatNotAllowed {
                    chat_id: event.chat_id,
                },
            });
        }

        if let Err(error) = self.leases.verify_fence(
            &event.connection_id,
            &event.holder_machine_id,
            event.lease_seq,
            now_ms,
        ) {
            return Ok(TelegramIngestOutcome::RejectedStaleLease { error });
        }

        let is_own_bot = stored
            .persisted
            .bot_id
            .as_deref()
            .is_some_and(|bid| bid.trim() == event.user_id.trim());
        if event.is_bot || is_own_bot {
            return Ok(TelegramIngestOutcome::OwnMessage);
        }

        if !stored.persisted.enabled {
            return Ok(TelegramIngestOutcome::Denied {
                reason: TelegramAuthDenyReason::ConnectionDisabled,
            });
        }
        let chat_id = event.chat_id.trim();
        let user_id = event.user_id.trim();
        if chat_id.is_empty() {
            return Ok(TelegramIngestOutcome::Denied {
                reason: TelegramAuthDenyReason::EmptyChatId,
            });
        }
        if user_id.is_empty() {
            return Ok(TelegramIngestOutcome::Denied {
                reason: TelegramAuthDenyReason::EmptyUserId,
            });
        }

        let normalized_thread_id = normalize_message_thread_id(event.message_thread_id);

        if self.store.is_duplicate_event(
            &event.connection_id,
            event.update_id,
            event.callback_query_id.as_deref(),
            now_ms,
        )? {
            return Ok(TelegramIngestOutcome::Duplicate);
        }

        if event.is_direct_message
            && let Some(code) =
                parse_start_payload(&event.text).or_else(|| parse_link_command(&event.text))
        {
            return match self.store.redeem_link_code(
                &event.connection_id,
                user_id,
                event.user_display_name.as_deref(),
                code,
                now_ms,
            )? {
                RedeemTelegramLinkOutcome::Linked { account_id } => {
                    self.store.record_dedup_keys(
                        &event.connection_id,
                        event.update_id,
                        event.callback_query_id.as_deref(),
                        now_ms,
                    )?;
                    Ok(TelegramIngestOutcome::AccountLinked {
                        goat_account_id: account_id,
                        external_user_id: user_id.to_owned(),
                        reply_chat_id: chat_id.to_owned(),
                        reply_message_thread_id: normalized_thread_id,
                    })
                }
                RedeemTelegramLinkOutcome::InvalidOrExpired { attempts_remaining } => {
                    Ok(TelegramIngestOutcome::LinkCodeRejected {
                        attempts_remaining,
                        reply_chat_id: chat_id.to_owned(),
                        reply_message_thread_id: normalized_thread_id,
                    })
                }
                RedeemTelegramLinkOutcome::LockedOut { retry_after_ms } => {
                    Ok(TelegramIngestOutcome::LinkCodeLockedOut {
                        retry_after_ms,
                        reply_chat_id: chat_id.to_owned(),
                        reply_message_thread_id: normalized_thread_id,
                    })
                }
            };
        }

        if event.text.trim().is_empty() && event.attachments.is_empty() {
            return Ok(TelegramIngestOutcome::EmptyMessage);
        }

        let conversation_key = build_conversation_key(chat_id, normalized_thread_id);
        if !event.is_direct_message
            && stored.persisted.channel_scope == ChannelScope::Listed
            && !stored
                .persisted
                .allowed_scope_ids
                .iter()
                .any(|s| s.trim() == chat_id || s.trim() == conversation_key)
        {
            return Ok(TelegramIngestOutcome::Denied {
                reason: TelegramAuthDenyReason::ChatNotAllowed {
                    chat_id: chat_id.to_owned(),
                },
            });
        }

        let requested_mode = event
            .requested_runtime_mode
            .clone()
            .unwrap_or(RuntimeMode::FullAccess);
        let linked_row = self
            .store
            .lookup_linked_user(&event.connection_id, user_id)?;
        let (goat_account_id, linked, linked_display_name, effective_runtime_mode) =
            match (stored.persisted.auth_mode, linked_row) {
                (_, Some(link)) => (
                    Some(link.account_id),
                    true,
                    link.display_name,
                    cap_runtime_mode(&requested_mode, &link.runtime_mode_ceiling),
                ),
                (ChannelAuthMode::Linked, None) => {
                    return Ok(TelegramIngestOutcome::Denied {
                        reason: TelegramAuthDenyReason::AccountNotLinked,
                    });
                }
                (ChannelAuthMode::Workspace, None) => (
                    None,
                    false,
                    None,
                    cap_runtime_mode(
                        &requested_mode,
                        &stored.persisted.unlinked_runtime_mode_ceiling,
                    ),
                ),
            };

        let bot_username = stored.persisted.bot_username.as_deref();
        let mut effective_text = event.text;
        if (event.is_direct_message || linked)
            && let Some(trailing) = parse_new_command(&effective_text, bot_username)
        {
            self.store
                .delete_conversation_by_key(&event.connection_id, &conversation_key)?;
            stored.forget_tool_conversation(&conversation_key);
            if trailing.is_empty() && event.attachments.is_empty() {
                self.store.record_dedup_keys(
                    &event.connection_id,
                    event.update_id,
                    event.callback_query_id.as_deref(),
                    now_ms,
                )?;
                return Ok(TelegramIngestOutcome::ConversationReset {
                    reply_chat_id: chat_id.to_owned(),
                    reply_message_thread_id: normalized_thread_id,
                });
            }
            effective_text = trailing.to_owned();
        }

        if event.is_direct_message
            && linked
            && effective_runtime_mode == RuntimeMode::FullAccess
            && let Some((suggested_name, suggested_username)) =
                parse_createbot_command(&effective_text, bot_username)
        {
            self.store.record_dedup_keys(
                &event.connection_id,
                event.update_id,
                event.callback_query_id.as_deref(),
                now_ms,
            )?;
            return Ok(TelegramIngestOutcome::ManagedBotRequested {
                reply_chat_id: chat_id.to_owned(),
                suggested_name,
                suggested_username,
            });
        }

        let existing_conv = self
            .store
            .get_conversation_by_key(&event.connection_id, &conversation_key)?;
        let bound_bot_id = if let Some(pinned) = existing_conv.and_then(|c| c.pinned_bot_id) {
            if let Some(ref active) = event.active_bot_ids
                && !active.contains(&pinned)
            {
                let notice = format!(
                    "{} was deleted. Restore it in GOAT or start a new Telegram chat/topic.",
                    pinned.as_str()
                );
                return Ok(TelegramIngestOutcome::PinnedBotDeleted {
                    bot_id: pinned,
                    notice,
                    reply_chat_id: chat_id.to_owned(),
                    reply_message_thread_id: normalized_thread_id,
                });
            }
            Some(pinned)
        } else {
            resolve_telegram_bot_binding(&stored.persisted.bot_bindings, &conversation_key, chat_id)
        };

        let (byob_attachments, managed_attachment_notices) = match stored.persisted.mode {
            ChannelConnectionMode::Byob => (event.attachments, Vec::new()),
            ChannelConnectionMode::OAuthManaged => {
                let notices = event
                    .attachments
                    .into_iter()
                    .map(|att| TelegramManagedAttachmentNotice {
                        file_id: att.file_id,
                        file_name: att.file_name,
                        mime_type: att.mime_type,
                        file_size: att.file_size,
                        notice: MANAGED_ATTACHMENT_INBOUND_NOTICE.to_owned(),
                    })
                    .collect();
                (Vec::new(), notices)
            }
        };

        let suggested_thread_id_prefix = if linked {
            TELEGRAM_CONVERSATION_THREAD_PREFIX
        } else {
            TELEGRAM_UNLINKED_THREAD_PREFIX
        };
        let resolved_chat_title = event
            .chat_title
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                if stored.persisted.chat_id.as_deref() == Some(chat_id) {
                    stored
                        .persisted
                        .chat_title
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                } else {
                    None
                }
            });
        let resolved_user_name = event
            .user_display_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| linked_display_name.filter(|s| !s.trim().is_empty()));
        let input_source = InputSource::Telegram {
            connection_id: event.connection_id.clone(),
            chat_id: chat_id.to_owned(),
            chat_title: resolved_chat_title,
            message_thread_id: normalized_thread_id.map(|t| t.to_string()),
            user_id: user_id.to_owned(),
            user_name: resolved_user_name,
            is_direct_message: Some(event.is_direct_message),
            message_id: event.message_id,
        };
        let dedup_keys = TelegramDedupKeys {
            connection_id: event.connection_id.clone(),
            update_id: event.update_id,
            album_update_ids: event.album_update_ids,
            callback_query_id: event.callback_query_id,
        };

        Ok(TelegramIngestOutcome::Accepted(Box::new(
            AcceptedTelegramInput {
                tool_session_id: stored.tools.id,
                connection_id: event.connection_id,
                conversation_key,
                suggested_thread_id_prefix,
                input_source,
                text: effective_text,
                goat_account_id,
                linked,
                effective_runtime_mode,
                bound_bot_id,
                normalized_message_thread_id: normalized_thread_id,
                byob_attachments,
                managed_attachment_notices,
                dedup_keys,
            },
        )))
    }

    /// Phase 2: records dedup keys ONLY after the host durably persisted the admitted turn.
    pub fn commit_admitted(
        &self,
        keys: &TelegramDedupKeys,
        now_ms: u64,
    ) -> Result<(), TelegramManagerError> {
        if keys.update_id.is_none() && keys.callback_query_id.is_none() {
            return Ok(());
        }
        self.store.record_dedup_keys(
            &keys.connection_id,
            keys.update_id
                .into_iter()
                .chain(keys.album_update_ids.iter().copied()),
            keys.callback_query_id.as_deref(),
            now_ms,
        )?;
        Ok(())
    }

    pub fn enqueue_reply(
        &self,
        req: TelegramOutboxEnqueueRequest,
        now_ms: u64,
    ) -> Result<TelegramOutboxEnqueueOutcome, TelegramManagerError> {
        self.ensure_exists(&req.connection_id)?;
        Ok(self.store.enqueue_outbox(req, now_ms)?)
    }

    /// Claims due `pending` outbox rows one at a time under `(holder_machine_id, lease_seq)` and
    /// delivers them via `TelegramBotApiClient::send_message` (BYOB mode), honoring rate limits,
    /// plain-text fallback on 400 entity errors, and `ambiguous` non-retry semantics on timeout/5xx.
    pub async fn flush_outbox(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
        limit: usize,
    ) -> Result<TelegramOutboxFlushReport, TelegramManagerError> {
        self.flush_outbox_with_clock(connection_id, holder_machine_id, lease_seq, limit, || {
            now_ms
        })
        .await
    }

    /// Claims due `pending` outbox rows one at a time, querying `clock` for fresh timestamps
    /// before each fence check/claim and after each HTTP send so mid-batch lease expiry and
    /// `Retry-After` deadlines are evaluated accurately.
    pub async fn flush_outbox_with_clock<C>(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        limit: usize,
        mut clock: C,
    ) -> Result<TelegramOutboxFlushReport, TelegramManagerError>
    where
        C: FnMut() -> u64,
    {
        self.leases
            .verify_fence(connection_id, holder_machine_id, lease_seq, clock())?;
        let token = self
            .load_bot_token(connection_id)?
            .ok_or_else(|| TelegramManagerError::MissingBotToken(connection_id.to_owned()))?;
        let mut report = TelegramOutboxFlushReport::default();

        // One row is claimed right before it is sent: a stop (task abort, crash, or lease loss)
        // between sends leaves unsent rows `pending` (retryable) rather than `in_flight` ->
        // `ambiguous`.
        for _ in 0..limit {
            let claim_now = clock();
            self.leases
                .verify_fence(connection_id, holder_machine_id, lease_seq, claim_now)?;
            let Some(entry) = self
                .store
                .claim_due_outbox(connection_id, lease_seq, claim_now, 1)?
                .pop()
            else {
                break;
            };
            report.claimed += 1;

            let chat_id = match parse_chat_id(&entry.chat_id) {
                Ok(id) => id,
                Err(err) => {
                    self.store.mark_outbox_permanent_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &err.to_string(),
                        &[&token],
                        claim_now,
                    )?;
                    report.dead_lettered += 1;
                    continue;
                }
            };
            if let Err(wait_ms) =
                self.rate_limiter
                    .try_acquire(chat_id, is_group_chat_id(chat_id), claim_now)
            {
                let until = claim_now.saturating_add(wait_ms.max(1));
                self.store
                    .defer_outbox(&entry.outbox_id, lease_seq, until, claim_now)?;
                report.retried += 1;
                continue;
            }

            let is_html = entry
                .parse_mode
                .as_deref()
                .is_some_and(|pm| pm.eq_ignore_ascii_case("HTML"));
            let send_req = SendMessageRequest {
                chat_id,
                text: if is_html {
                    markdown_to_telegram_html(&entry.text)
                } else {
                    entry.text.clone()
                },
                parse_mode: entry.parse_mode.clone(),
                plain_text_fallback: Some(app_links_to_titles(&entry.text).into_owned()),
                message_thread_id: entry.message_thread_id,
                reply_to_message_id: entry.reply_to_message_id,
                reply_markup: None,
            };
            if let Err(hold) = crate::unified_runtime::check_channel_egress(
                "telegram",
                connection_id,
                &entry.idempotency_key,
                &entry.text,
            )
            .and_then(|()| {
                crate::unified_runtime::check_channel_egress(
                    "telegram",
                    connection_id,
                    &entry.idempotency_key,
                    &send_req.text,
                )
            }) {
                self.store.mark_outbox_permanent_failure(
                    &entry.outbox_id,
                    lease_seq,
                    &hold.confirmation_prompt,
                    &[&token],
                    clock(),
                )?;
                report.dead_lettered += 1;
                continue;
            }
            let outcome = self.api.send_message(&token, &send_req).await;
            let outcome_now = clock();
            match outcome {
                SendMessageOutcome::Delivered {
                    message_id,
                    fell_back_to_plain_text,
                } => {
                    self.store.mark_outbox_delivered(
                        &entry.outbox_id,
                        lease_seq,
                        message_id,
                        outcome_now,
                    )?;
                    report.delivered += 1;
                    if fell_back_to_plain_text {
                        report.fell_back_to_plain_text += 1;
                    }
                }
                SendMessageOutcome::RateLimited {
                    retry_after_secs,
                    message,
                } => {
                    if goat2_host_secrets::has_outbound_secret(entry.text.as_bytes())
                        || goat2_host_secrets::has_outbound_secret(send_req.text.as_bytes())
                    {
                        let target = format!("{connection_id}/{}", entry.idempotency_key);
                        goat2_host_secrets::grant_approved_egress_once(
                            "telegram",
                            &target,
                            entry.text.as_bytes(),
                        );
                        goat2_host_secrets::grant_approved_egress_once(
                            "telegram",
                            &target,
                            send_req.text.as_bytes(),
                        );
                    }
                    let blocked_until = self.rate_limiter.record_retry_after(
                        Some(chat_id),
                        retry_after_secs,
                        outcome_now,
                    );
                    let wait_ms = blocked_until.saturating_sub(outcome_now).max(1_000);
                    let updated = self.store.mark_outbox_retryable_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        Some(wait_ms),
                        &[&token],
                        outcome_now,
                    )?;
                    if updated.status == TelegramOutboxStatus::DeadLetter {
                        report.dead_lettered += 1;
                    } else {
                        report.retried += 1;
                    }
                }
                SendMessageOutcome::Ambiguous { message } => {
                    self.store.mark_outbox_ambiguous(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &[&token],
                        outcome_now,
                    )?;
                    report.ambiguous += 1;
                }
                SendMessageOutcome::PermanentError { message, .. } => {
                    self.store.mark_outbox_permanent_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &[&token],
                        outcome_now,
                    )?;
                    report.dead_lettered += 1;
                }
            }
        }
        Ok(report)
    }
}

fn resolve_telegram_bot_binding(
    bindings: &[ChannelBotBinding],
    conversation_key: &str,
    chat_id: &str,
) -> Option<BotId> {
    bindings
        .iter()
        .find(|b| b.scope_id.trim() == conversation_key)
        .or_else(|| bindings.iter().find(|b| b.scope_id.trim() == chat_id))
        .map(|b| b.bot_id.clone())
}
