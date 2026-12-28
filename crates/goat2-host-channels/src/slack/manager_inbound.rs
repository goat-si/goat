//! [SlackChannelManager]: inbound Slack events (lease fence, `linked` auth, dedup) into
//! accepted GOAT input.

// discipline-allow: suppression-reason split out of slack/mod.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;

impl SlackChannelManager {
    /// Authorizes an app-event-only message or reaction without consuming chat dedup keys or a
    /// DM link code. `false` covers stale leases, bot messages, denied senders and link-code DMs.
    pub fn authorize_app_event(
        &self,
        event: &SlackInboundEvent,
        now_ms: u64,
    ) -> Result<bool, SlackManagerError> {
        let cfg = self
            .get_connection(&event.connection_id, now_ms)?
            .ok_or_else(|| SlackManagerError::ConnectionNotFound(event.connection_id.clone()))?;
        if self
            .leases
            .verify_fence(
                &event.connection_id,
                &event.holder_machine_id,
                event.lease_seq,
                now_ms,
            )
            .is_err()
            || is_own_or_app_message(&cfg, event)
            || (event.is_direct_message && parse_dm_link_code(&event.text).is_some())
        {
            return Ok(false);
        }
        let auth_req = SlackAuthRequest {
            team_id: &event.team_id,
            channel_id: &event.channel_id,
            slack_user_id: &event.user_id,
            is_direct_message: event.is_direct_message,
            requested_runtime_mode: event.requested_runtime_mode.clone(),
        };
        Ok(matches!(
            self.auth.authorize(&cfg, &auth_req)?,
            SlackAuthDecision::Allowed { .. }
        ))
    }

    /// Processes an inbound Slack event through:
    /// 1. Monotonic lease fencing (`verify_fence`)
    /// 2. DM `link <CODE>` redemption OR read-only `SlackAuthGuard::authorize`
    /// 3. ONLY after authorization succeeds, 24-hour multi-key deduplication
    ///    (`event_id`, `client_msg_id`, and `team_id:channel_id:message_ts`)
    /// 4. Validated `InputSource::Slack` emission
    pub fn ingest_event(
        &self,
        event: SlackInboundEvent,
        now_ms: u64,
    ) -> Result<SlackIngestOutcome, SlackManagerError> {
        let outcome = self.admit_event(event, now_ms)?;
        if let SlackIngestOutcome::Accepted(accepted) = &outcome {
            self.commit_admitted(&accepted.dedup_keys, now_ms)?;
        }
        Ok(outcome)
    }

    /// Records the dedup keys of an input the host has committed to its log. Until this runs, a
    /// redelivery of the same Slack message is admitted again (the host's own input id keeps the
    /// log from taking it twice).
    pub fn commit_admitted(
        &self,
        keys: &SlackDedupKeys,
        now_ms: u64,
    ) -> Result<(), SlackManagerError> {
        if keys.event_id.is_none() && keys.client_msg_id.is_none() && keys.message_key.is_none() {
            return Ok(());
        }
        self.dedup.check_and_record_with_message_key(
            &keys.connection_id,
            keys.event_id.as_deref(),
            keys.client_msg_id.as_deref(),
            keys.message_key.as_deref(),
            now_ms,
        )?;
        Ok(())
    }

    /// [Self::ingest_event] without recording dedup keys for an accepted message: the host
    /// commits them with [Self::commit_admitted] after the input is on disk.
    pub fn admit_event(
        &self,
        event: SlackInboundEvent,
        now_ms: u64,
    ) -> Result<SlackIngestOutcome, SlackManagerError> {
        let cfg = self
            .get_connection(&event.connection_id, now_ms)?
            .ok_or_else(|| SlackManagerError::ConnectionNotFound(event.connection_id.clone()))?;

        // 1. Fence check first so a stale zombie holder never poisons auth or dedup state.
        if let Err(error) = self.leases.verify_fence(
            &event.connection_id,
            &event.holder_machine_id,
            event.lease_seq,
            now_ms,
        ) {
            return Ok(SlackIngestOutcome::RejectedStaleLease { error });
        }

        // 1b. The bot's own messages (and any bot or app post) never become input: this is the
        // loop guard behind the native routing filter.
        if is_own_or_app_message(&cfg, &event) {
            return Ok(SlackIngestOutcome::OwnMessage);
        }

        let message_key =
            build_message_dedup_key(&event.team_id, &event.channel_id, &event.message_ts);

        // 2a. Direct-message `link <CODE>` redemption flow.
        if event.is_direct_message
            && let Some(code) = parse_dm_link_code(&event.text)
        {
            if !cfg.enabled {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::ConnectionDisabled,
                });
            }
            let team_id = event.team_id.trim();
            let channel_id = event.channel_id.trim();
            let user_id = event.user_id.trim();
            if channel_id.is_empty() {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::EmptyChannelId,
                });
            }
            if user_id.is_empty() {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::EmptyUserId,
                });
            }
            let Some(expected_team) = cfg
                .team_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::WorkspaceNotVerified,
                });
            };
            if team_id.is_empty() || expected_team != team_id {
                return Ok(SlackIngestOutcome::Denied {
                    reason: SlackAuthDenyReason::WorkspaceMismatch {
                        expected: expected_team.to_owned(),
                        actual: team_id.to_owned(),
                    },
                });
            }

            if let Some(matched_by) = self.dedup.check_duplicate(
                &event.connection_id,
                event.event_id.as_deref(),
                event.client_msg_id.as_deref(),
                message_key.as_deref(),
                now_ms,
            )? {
                return Ok(SlackIngestOutcome::Duplicate { matched_by });
            }

            let reply_address = ReplyAddress {
                channel_id: event.channel_id.clone(),
                thread_ts: event.thread_ts.clone(),
                team_id: Some(event.team_id.clone()),
                reply_broadcast: false,
            };
            return match self.auth.redeem_link_code(
                &event.connection_id,
                team_id,
                user_id,
                code,
                now_ms,
            )? {
                RedeemLinkOutcome::Linked { goat_account_id } => {
                    if event
                        .event_id
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                        || event
                            .client_msg_id
                            .as_deref()
                            .is_some_and(|s| !s.trim().is_empty())
                        || message_key.is_some()
                    {
                        let _ = self.dedup.check_and_record_with_message_key(
                            &event.connection_id,
                            event.event_id.as_deref(),
                            event.client_msg_id.as_deref(),
                            message_key.as_deref(),
                            now_ms,
                        )?;
                    }
                    Ok(SlackIngestOutcome::AccountLinked {
                        goat_account_id,
                        slack_user_id: event.user_id,
                        reply_address,
                    })
                }
                RedeemLinkOutcome::InvalidOrExpired => {
                    Ok(SlackIngestOutcome::LinkCodeRejected { reply_address })
                }
            };
        }

        // 2b. Read-only authorization BEFORE recording dedup keys so denied events or transient
        // auth-store errors never poison deduplication.
        let auth_req = SlackAuthRequest {
            team_id: &event.team_id,
            channel_id: &event.channel_id,
            slack_user_id: &event.user_id,
            is_direct_message: event.is_direct_message,
            requested_runtime_mode: event.requested_runtime_mode.clone(),
        };
        let (goat_account_id, linked, effective_runtime_mode, bound_bot_id) =
            match self.auth.authorize(&cfg, &auth_req)? {
                SlackAuthDecision::Denied { reason } => {
                    return Ok(SlackIngestOutcome::Denied { reason });
                }
                SlackAuthDecision::Allowed {
                    goat_account_id,
                    linked,
                    effective_runtime_mode,
                    bound_bot_id,
                } => (
                    goat_account_id,
                    linked,
                    effective_runtime_mode,
                    bound_bot_id,
                ),
            };

        // 3. 24-hour multi-key deduplication (event_id + client_msg_id + team:channel:ts). Only
        // checked here: the keys are recorded by [Self::commit_admitted] once the host has the
        // input on disk, so a failed handoff never drops Slack's redelivery.
        if let Some(matched_by) = self.dedup.check_duplicate(
            &event.connection_id,
            event.event_id.as_deref(),
            event.client_msg_id.as_deref(),
            message_key.as_deref(),
            now_ms,
        )? {
            return Ok(SlackIngestOutcome::Duplicate { matched_by });
        }

        // 4. Emit validated InputSource::Slack + AcceptedSlackInput.
        let (_, mut reply_address) = crate::slack_bridge::conversation_of(&event);
        reply_address.reply_broadcast = event.reply_broadcast;
        if let Some(name) = event.channel_name.as_deref() {
            self.record_channel_name(&event.connection_id, &event.channel_id, name);
        }
        if let Some(name) = event.user_name.as_deref() {
            self.record_user_name(&event.connection_id, &event.user_id, name);
        }
        let team_name = event
            .team_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                self.tool_team(&event.connection_id)
                    .filter(|t| t == &event.team_id)
                    .and_then(|_| self.tool_team_name(&event.connection_id))
            });
        let channel_name = event
            .channel_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.cached_channel_name(&event.connection_id, &event.channel_id));
        let user_name = event
            .user_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.cached_user_name(&event.connection_id, &event.user_id));
        let dedup_keys = SlackDedupKeys {
            connection_id: event.connection_id.clone(),
            event_id: event.event_id.clone(),
            client_msg_id: event.client_msg_id.clone(),
            message_key: message_key.clone(),
        };
        let input_source = InputSource::Slack {
            connection_id: event.connection_id.clone(),
            team_id: event.team_id,
            team_name,
            channel_id: event.channel_id,
            channel_name,
            user_id: event.user_id,
            user_name,
            is_direct_message: Some(event.is_direct_message),
            thread_ts: event.thread_ts,
            message_ts: event.message_ts,
            reply_address,
        };
        Ok(SlackIngestOutcome::Accepted(Box::new(AcceptedSlackInput {
            connection_id: event.connection_id,
            input_source,
            text: event.text,
            goat_account_id,
            linked,
            effective_runtime_mode,
            bound_bot_id,
            dedup_keys,
        })))
    }
}
