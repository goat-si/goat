//! Human-confirmed 1-click Draft Reply dispatch with server-minted `approval_nonce`,
//! live channel allowlist + Pool brain fence re-verification, and one-shot spent-send ledger
//! reconciliation across Slack (`SlackOutboxLedger`) and Discord (`discord_passive`).

use goat2_contracts::{
    ProactiveBotSettings, ProactiveDraft, ProactiveDraftApprovalChallenge, ProactiveDraftPlatform,
    ProactiveDraftStatus, ReplyAddress, SlackOutboxStatus, ThreadId,
};
use goat2_host_channels::discord_passive::{
    DISCORD_PASSIVE_TOKEN_SECRET_KEY, DiscordPassiveClient, DiscordPassiveError,
    DiscordPassiveToken,
};
use goat2_host_core::channels::slack_runtime;
use goat2_host_core::core::Host;
use goat2_host_secrets::{FileSecretStore, SecretStore};

use super::checkpoint::verify_fence_now;
use super::store::{DraftRecord, ProactiveStore};
use crate::bot::pool_brain;

/// Reads the write-only Discord passive reader token from `<dataDir>/secrets`.
pub fn load_discord_passive_token(host: &Host) -> Result<Option<DiscordPassiveToken>, String> {
    let store = FileSecretStore::open(host.options().data_dir.join("secrets"))
        .map_err(|e| format!("open secret store failed: {e}"))?;
    match store.get(DISCORD_PASSIVE_TOKEN_SECRET_KEY) {
        Ok(Some(bytes)) => {
            let raw = String::from_utf8(bytes)
                .map_err(|_| "stored discord passive token is not valid utf-8".to_owned())?;
            if raw.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(DiscordPassiveToken::new(raw)))
            }
        }
        Ok(None) => Ok(None),
        Err(e) => Err(format!("read discord passive token failed: {e}")),
    }
}

/// Returns whether a non-empty Discord passive token is currently stored (never returns the token).
pub fn is_discord_token_configured(host: &Host) -> bool {
    load_discord_passive_token(host).ok().flatten().is_some()
}

/// Persists or clears the write-only Discord passive reader token in `<dataDir>/secrets`.
pub fn update_discord_passive_token(host: &Host, token: Option<String>) -> Result<bool, String> {
    let store = FileSecretStore::open(host.options().data_dir.join("secrets"))
        .map_err(|e| format!("open secret store failed: {e}"))?;
    match token.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()) {
        Some(secret) => {
            store
                .set(DISCORD_PASSIVE_TOKEN_SECRET_KEY, secret.as_bytes())
                .map_err(|e| format!("save discord passive token failed: {e}"))?;
            Ok(true)
        }
        None => {
            store
                .remove(DISCORD_PASSIVE_TOKEN_SECRET_KEY)
                .map_err(|e| format!("remove discord passive token failed: {e}"))?;
            Ok(false)
        }
    }
}

/// Validates that a channel target is still actively opted-in and not muted right now.
pub fn validate_live_channel_policy(
    settings: &ProactiveBotSettings,
    platform: ProactiveDraftPlatform,
    channel_id: &str,
) -> Result<(), String> {
    if !settings.enabled {
        return Err("channel_policy_revoked: proactive bot is disabled".into());
    }
    let mute_key = match platform {
        ProactiveDraftPlatform::Slack => {
            if !settings.sources.slack_enabled {
                return Err("channel_policy_revoked: Slack passive source is disabled".into());
            }
            if !settings
                .sources
                .slack_channel_ids
                .iter()
                .any(|id| id == channel_id)
            {
                return Err(
                    "channel_policy_revoked: Slack channel is no longer in the opted-in list"
                        .into(),
                );
            }
            format!("slack:{channel_id}")
        }
        ProactiveDraftPlatform::Discord => {
            if !settings.sources.discord_enabled {
                return Err("channel_policy_revoked: Discord passive source is disabled".into());
            }
            if !settings
                .sources
                .discord_channel_ids
                .iter()
                .any(|id| id == channel_id)
            {
                return Err(
                    "channel_policy_revoked: Discord channel is no longer in the opted-in list"
                        .into(),
                );
            }
            format!("discord:{channel_id}")
        }
    };
    if settings.muted_channels.iter().any(|m| m == &mute_key) {
        return Err("channel_policy_revoked: target channel is muted".into());
    }
    Ok(())
}

/// Mints a short-lived single-use approval challenge for a pending draft.
pub fn prepare_draft_send(
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    draft_id: &str,
    now_ms: i64,
) -> Result<ProactiveDraftApprovalChallenge, String> {
    let rec = store
        .get_draft_record(draft_id)?
        .ok_or_else(|| "draft_not_found".to_owned())?;
    if rec.draft.status != ProactiveDraftStatus::Pending {
        return Err(format!(
            "draft_already_spent: draft is {:?}",
            rec.draft.status
        ));
    }
    validate_live_channel_policy(settings, rec.draft.platform, &rec.draft.channel_id)?;
    store.prepare_draft_send(draft_id, now_ms)
}

/// Executes a human-confirmed one-shot draft reply after re-verifying Pool brain fence,
/// approval nonce, target binding, SHA-256 payload digest, and live channel allowlist.
// discipline-allow: suppression-reason explicit confirmation fields prevent positional or implicit target substitution
#[allow(clippy::too_many_arguments)]
pub async fn send_confirmed_draft(
    host: &Host,
    store: &ProactiveStore,
    main_bot_thread: Option<&ThreadId>,
    draft_id: &str,
    approval_nonce: &str,
    expected_channel_id: &str,
    expected_thread_ts: Option<&str>,
    text: &str,
    approved_text_sha256: &str,
    now_ms: i64,
) -> Result<ProactiveDraft, String> {
    if let Some(tid) = main_bot_thread {
        pool_brain::output_allowed(host, tid)
            .await
            .map_err(|r| format!("pool_not_primary: {r:?}"))?;
    }

    let settings = host.settings_store().get().proactive_bot;
    let existing = store
        .get_draft_record(draft_id)?
        .ok_or_else(|| "draft_not_found".to_owned())?;
    validate_live_channel_policy(
        &settings,
        existing.draft.platform,
        &existing.draft.channel_id,
    )?;
    verify_fence_now(host, main_bot_thread)?;

    let batch_key = format!("proactive-draft:{draft_id}");
    let claimed = store.claim_draft_for_send(
        draft_id,
        approval_nonce,
        expected_channel_id,
        expected_thread_ts,
        text,
        approved_text_sha256,
        &batch_key,
        now_ms,
    )?;

    // Re-check write fence right before external side effect.
    if let Err(err) = verify_fence_now(host, main_bot_thread) {
        let _ = store.update_draft_delivery(
            draft_id,
            ProactiveDraftStatus::Failed,
            None,
            None,
            None,
            Some(&err),
        );
        return Err(err);
    }

    match claimed.draft.platform {
        ProactiveDraftPlatform::Slack => {
            dispatch_slack_draft(host, store, &claimed, text, &batch_key, now_ms).await
        }
        ProactiveDraftPlatform::Discord => {
            dispatch_discord_draft(host, store, &claimed, text).await
        }
    }
}

async fn dispatch_slack_draft(
    host: &Host,
    store: &ProactiveStore,
    claimed: &DraftRecord,
    text: &str,
    batch_key: &str,
    now_ms: i64,
) -> Result<ProactiveDraft, String> {
    let Some(rt) = slack_runtime::runtime(host) else {
        let err = "Slack runtime is not active on this host";
        let _ = store.update_draft_delivery(
            &claimed.draft.id,
            ProactiveDraftStatus::Failed,
            None,
            None,
            None,
            Some(err),
        );
        return Err(err.to_owned());
    };
    let Some(lease_seq) = rt.tools().default_running().map(|c| c.lease_seq) else {
        let err = "Slack bridge is not connected (no active lease)";
        let _ = store.update_draft_delivery(
            &claimed.draft.id,
            ProactiveDraftStatus::Failed,
            None,
            None,
            None,
            Some(err),
        );
        return Err(err.to_owned());
    };
    let address = ReplyAddress {
        channel_id: claimed.draft.channel_id.clone(),
        thread_ts: claimed.draft.thread_ts.clone(),
        team_id: None,
        reply_broadcast: false,
    };
    let enqueued = rt.manager().enqueue_reply(
        &claimed.draft.connection_id,
        rt.holder(),
        lease_seq,
        batch_key,
        address,
        text,
        now_ms.max(0) as u64,
    );
    match enqueued {
        Ok(entries) => {
            let chunk_count = entries.len() as u32;
            store.update_draft_delivery(
                &claimed.draft.id,
                ProactiveDraftStatus::Enqueued,
                Some(chunk_count),
                Some(0),
                None,
                None,
            )?;
            reconcile_slack_draft(host, store, &claimed.draft.id)?;
            store
                .get_draft_record(&claimed.draft.id)?
                .map(|r| r.draft)
                .ok_or_else(|| "draft missing after slack enqueue".to_owned())
        }
        Err(err) => {
            let msg = format!("Slack enqueue failed: {err}");
            let _ = store.update_draft_delivery(
                &claimed.draft.id,
                ProactiveDraftStatus::Failed,
                None,
                None,
                None,
                Some(&msg),
            );
            Err(msg)
        }
    }
}

async fn dispatch_discord_draft(
    host: &Host,
    store: &ProactiveStore,
    claimed: &DraftRecord,
    text: &str,
) -> Result<ProactiveDraft, String> {
    let Some(token) = load_discord_passive_token(host)? else {
        let err = "Discord passive bot token is not configured";
        let _ = store.update_draft_delivery(
            &claimed.draft.id,
            ProactiveDraftStatus::Failed,
            None,
            None,
            None,
            Some(err),
        );
        return Err(err.to_owned());
    };
    let client =
        DiscordPassiveClient::new().map_err(|e| format!("create discord client failed: {e}"))?;
    match client
        .post_confirmed_reply(
            token.expose(),
            &claimed.draft.channel_id,
            claimed.draft.reply_to_message_id.as_deref(),
            text,
        )
        .await
    {
        Ok(posted) => {
            store.update_draft_delivery(
                &claimed.draft.id,
                ProactiveDraftStatus::Sent,
                Some(1),
                Some(1),
                Some(&posted.id),
                None,
            )?;
        }
        Err(DiscordPassiveError::Ambiguous { message: reason }) => {
            let msg =
                format!("Delivery uncertain ({reason}); verify Discord channel before resending.");
            store.update_draft_delivery(
                &claimed.draft.id,
                ProactiveDraftStatus::Ambiguous,
                Some(1),
                Some(0),
                None,
                Some(&msg),
            )?;
        }
        Err(err) => {
            let msg = format!("Discord reply rejected: {err}");
            store.update_draft_delivery(
                &claimed.draft.id,
                ProactiveDraftStatus::Failed,
                Some(1),
                Some(0),
                None,
                Some(&msg),
            )?;
            return Err(msg);
        }
    }
    store
        .get_draft_record(&claimed.draft.id)?
        .map(|r| r.draft)
        .ok_or_else(|| "draft missing after discord send".to_owned())
}

/// Reconciles an in-flight Slack draft against `SlackOutboxLedger` (never marks `Sent` on enqueue;
/// marks `Ambiguous` on partial send or ambiguous outbox chunk).
pub fn reconcile_slack_draft(
    host: &Host,
    store: &ProactiveStore,
    draft_id: &str,
) -> Result<(), String> {
    let Some(rec) = store.get_draft_record(draft_id)? else {
        return Ok(());
    };
    if rec.draft.platform != ProactiveDraftPlatform::Slack
        || !matches!(
            rec.draft.status,
            ProactiveDraftStatus::Sending | ProactiveDraftStatus::Enqueued
        )
    {
        return Ok(());
    }
    let Some(rt) = slack_runtime::runtime(host) else {
        return Ok(());
    };
    let batch_key = rec
        .outbox_batch_key
        .unwrap_or_else(|| format!("proactive-draft:{draft_id}"));
    let prefix = format!("{batch_key}#");
    let rows = rt
        .manager()
        .outbox()
        .list_by_connection(&rec.draft.connection_id)
        .unwrap_or_default();
    let matching: Vec<_> = rows
        .into_iter()
        .filter(|e| e.idempotency_key == batch_key || e.idempotency_key.starts_with(&prefix))
        .collect();
    if matching.is_empty() {
        if rec.draft.status == ProactiveDraftStatus::Sending {
            store.update_draft_delivery(
                draft_id,
                ProactiveDraftStatus::Failed,
                Some(0),
                Some(0),
                None,
                Some("Crash occurred before Slack outbox enqueue; safe to create a new approval."),
            )?;
        }
        return Ok(());
    }
    let total = matching.len() as u32;
    let sent_count = matching
        .iter()
        .filter(|e| e.status == SlackOutboxStatus::Delivered)
        .count() as u32;
    let any_ambiguous = matching
        .iter()
        .any(|e| e.status == SlackOutboxStatus::Ambiguous);
    let any_failed = matching.iter().any(|e| {
        matches!(
            e.status,
            SlackOutboxStatus::Failed | SlackOutboxStatus::DeadLetter
        )
    });
    let last_ts = matching
        .iter()
        .filter_map(|e| e.slack_message_ts.as_deref())
        .next_back();

    if any_ambiguous || (any_failed && sent_count > 0) {
        store.update_draft_delivery(
            draft_id,
            ProactiveDraftStatus::Ambiguous,
            Some(total),
            Some(sent_count),
            last_ts,
            Some("Slack delivery outcome is uncertain; check channel before resending."),
        )?;
    } else if sent_count == total {
        store.update_draft_delivery(
            draft_id,
            ProactiveDraftStatus::Sent,
            Some(total),
            Some(sent_count),
            last_ts,
            None,
        )?;
    } else if any_failed {
        store.update_draft_delivery(
            draft_id,
            ProactiveDraftStatus::Failed,
            Some(total),
            Some(0),
            None,
            Some("Slack outbox delivery failed before sending."),
        )?;
    } else {
        store.update_draft_delivery(
            draft_id,
            ProactiveDraftStatus::Enqueued,
            Some(total),
            Some(sent_count),
            last_ts,
            None,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_channel_policy_blocks_disabled_unlisted_and_muted_channels() {
        let mut settings = ProactiveBotSettings::default();
        assert!(
            validate_live_channel_policy(&settings, ProactiveDraftPlatform::Slack, "C1").is_err()
        );

        settings.enabled = true;
        assert!(
            validate_live_channel_policy(&settings, ProactiveDraftPlatform::Slack, "C1").is_err()
        );

        settings.sources.slack_enabled = true;
        settings.sources.slack_channel_ids = vec!["C1".into()];
        assert!(
            validate_live_channel_policy(&settings, ProactiveDraftPlatform::Slack, "C1").is_ok()
        );
        assert!(
            validate_live_channel_policy(&settings, ProactiveDraftPlatform::Slack, "C2").is_err()
        );

        settings.muted_channels = vec!["slack:C1".into()];
        assert!(
            validate_live_channel_policy(&settings, ProactiveDraftPlatform::Slack, "C1").is_err()
        );
    }
}
