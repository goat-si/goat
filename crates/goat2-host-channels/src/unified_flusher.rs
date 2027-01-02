//! The timer of a channel outbox worker: how long it waits between two looks, and what wakes it.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use goat2_host_secrets::{OutboundEgressHold, scan_outbound_egress};
use tokio::sync::{Notify, watch};

/// Scans an outbound channel message before network transmission against active live Vault
/// secret fingerprints and high-confidence secret patterns. On match, holds transmission, logs a
/// redacted audit event, and returns an [`OutboundEgressHold`] carrying an explicit human-review
/// confirmation prompt.
pub(crate) fn check_channel_egress(
    platform: &str,
    connection_id: &str,
    outbox_id: &str,
    payload: &str,
) -> Result<(), Box<OutboundEgressHold>> {
    let target = format!("{connection_id}/{outbox_id}");
    scan_outbound_egress(platform, &target, payload.as_bytes())
}

/// Re-arms a single-use approval receipt when a previously approved outbound row hits a transient
/// retryable failure (e.g. HTTP 429 or timeout) so the retry is not falsely re-held.
pub(crate) fn rearm_approved_egress(
    platform: &str,
    connection_id: &str,
    idempotency_key: &str,
    payloads: &[&str],
) {
    if !payloads
        .iter()
        .any(|p| goat2_host_secrets::has_outbound_secret(p.as_bytes()))
    {
        return;
    }
    let target = format!("{connection_id}/{idempotency_key}");
    for payload in payloads {
        goat2_host_secrets::grant_approved_egress_once(platform, &target, payload.as_bytes());
    }
}

/// Scans each full un-chunked reply BEFORE splitting into platform chunks so a multi-chunk secret
/// (e.g. a private key crossing a 2,000-character Discord boundary) cannot leak its tail chunks.
pub(crate) fn filter_whole_replies(
    platform: &str,
    connection_id: &str,
    thread_id: &str,
    replies: Vec<(u64, String)>,
    mut on_hold: impl FnMut(u64, String, &OutboundEgressHold),
) -> Vec<(u64, String)> {
    let mut allowed = Vec::with_capacity(replies.len());
    for (seq, text) in replies {
        match check_channel_egress(
            platform,
            connection_id,
            &format!("{thread_id}:{seq}"),
            &text,
        ) {
            Ok(()) => allowed.push((seq, text)),
            Err(hold) => on_hold(seq, text, &hold),
        }
    }
    allowed
}

/// Attaches a one-shot replay callback for a held Discord reply so explicit human approval in GOAT
/// grants chunk-level receipts, enqueues the chunks, and wakes the outbox flusher.
pub(super) fn attach_discord_egress_replay(
    deps: &super::RuntimeDeps,
    conv: &crate::discord::config_store::DiscordConversation,
    tid_str: &str,
    managed: bool,
    seq: u64,
    text: String,
    hold_id: &str,
) {
    let (deps_r, conv_r, tid_r) = (deps.clone(), conv.clone(), tid_str.to_owned());
    goat2_host_secrets::attach_egress_hold_replay(
        hold_id,
        Box::new(move || {
            if let Some(lease) = super::ensure_discord_lease(&deps_r, &conv_r.connection_id) {
                let chunks = crate::discord::format::format_and_chunk_discord_message(
                    &text,
                    crate::discord::format::DISCORD_MAX_MESSAGE_CHARS,
                );
                let (now, total) = (super::now_ms(), chunks.len());
                for (idx, chunk) in chunks.into_iter().enumerate() {
                    let key = format!("reply:{tid_r}:{seq}#{idx}");
                    goat2_host_secrets::grant_approved_egress_once(
                        "discord",
                        &format!("{}/{key}", conv_r.connection_id),
                        chunk.as_bytes(),
                    );
                    let ts = now.saturating_sub((total - 1 - idx) as u64);
                    let req = crate::discord::config_store::DiscordOutboxEnqueueRequest {
                        connection_id: conv_r.connection_id.clone(),
                        idempotency_key: key,
                        lease_seq: lease,
                        channel_id: conv_r.channel_id.clone(),
                        discord_thread_id: conv_r.discord_thread_id.clone(),
                        reply_to_message_id: None,
                        target_external_user_id: None,
                        text: chunk,
                        max_attempts: None,
                    };
                    if let Err(err) =
                        deps_r
                            .discord
                            .enqueue_outbox_reply(req, &deps_r.holder_id, ts)
                    {
                        tracing::warn!(connection_id = %conv_r.connection_id, error = %err, "approved Discord egress replay failed to enqueue");
                    }
                }
                if managed {
                    deps_r.managed_outbox_notify.notify_one();
                } else {
                    deps_r.outbox_notify.notify_waiters();
                }
            } else {
                tracing::warn!(connection_id = %conv_r.connection_id, "approved Discord egress replay skipped: no active lease");
            }
        }),
    );
}

/// Attaches a one-shot replay callback for a held Telegram reply so explicit human approval in
/// GOAT grants raw+HTML chunk receipts, enqueues the chunks, and wakes the outbox flusher.
pub(super) fn attach_telegram_egress_replay(
    deps: &super::RuntimeDeps,
    conv: &crate::telegram::config_store::TelegramConversation,
    tid_str: &str,
    managed: bool,
    seq: u64,
    text: String,
    hold_id: &str,
) {
    let (deps_r, conv_r, tid_r) = (deps.clone(), conv.clone(), tid_str.to_owned());
    goat2_host_secrets::attach_egress_hold_replay(
        hold_id,
        Box::new(move || {
            if let Some(lease) = super::ensure_telegram_lease(&deps_r, &conv_r.connection_id) {
                let chunks = crate::telegram::format::chunk_telegram_html_safe(&text);
                let (now, total) = (super::now_ms(), chunks.len());
                for (idx, chunk) in chunks.into_iter().enumerate() {
                    let key = format!("reply:{tid_r}:{seq}#{idx}");
                    let target = format!("{}/{key}", conv_r.connection_id);
                    let html = crate::telegram::format::markdown_to_telegram_html(&chunk);
                    goat2_host_secrets::grant_approved_egress_once(
                        "telegram",
                        &target,
                        chunk.as_bytes(),
                    );
                    goat2_host_secrets::grant_approved_egress_once(
                        "telegram",
                        &target,
                        html.as_bytes(),
                    );
                    let ts = now.saturating_sub((total - 1 - idx) as u64);
                    let req = crate::telegram::config_store::TelegramOutboxEnqueueRequest {
                        connection_id: conv_r.connection_id.clone(),
                        idempotency_key: key,
                        lease_seq: lease,
                        chat_id: conv_r.chat_id.clone(),
                        message_thread_id: conv_r.message_thread_id,
                        reply_to_message_id: None,
                        target_external_user_id: None,
                        text: chunk,
                        parse_mode: Some("HTML".into()),
                        max_attempts: None,
                    };
                    let res = if managed {
                        deps_r
                            .telegram
                            .store()
                            .enqueue_outbox(req, ts)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    } else {
                        deps_r
                            .telegram
                            .enqueue_reply(req, ts)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    };
                    if let Err(err) = res {
                        tracing::warn!(connection_id = %conv_r.connection_id, error = %err, "approved Telegram egress replay failed to enqueue");
                    }
                }
                if managed {
                    deps_r.managed_outbox_notify.notify_one();
                } else {
                    deps_r.outbox_notify.notify_waiters();
                }
            } else {
                tracing::warn!(connection_id = %conv_r.connection_id, "approved Telegram egress replay skipped: no active lease");
            }
        }),
    );
}

/// Longest time between two looks at an outbox nobody woke the worker for.
const FLUSH_DELAY_MAX: Duration = Duration::from_secs(30);
const LEASE_RENEW_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FlushCadence {
    /// Outbox had rows or pending acks/retries; keep responsive base cadence.
    ActiveOrPending,
    /// Outbox and pending acks are completely empty; back off adaptively.
    Idle,
    /// Empty, and no connection to serve either: rest until a wake-up. Leases are not renewed meanwhile.
    Unused,
}

/// Adaptive flush delay: stays at `base` while work or retryable rows exist, and doubles up to
/// `min(base * 8, 30s)` while completely idle (cutting idle wakeups ~85% without starving
/// retryable 429 rows or short test windows), and up to 30 s while there is nothing to serve.
fn next_flush_delay(base: Duration, current: Duration, cadence: FlushCadence) -> Duration {
    let min_base = base.max(Duration::from_millis(10));
    match cadence {
        FlushCadence::ActiveOrPending => min_base,
        FlushCadence::Idle => {
            let max_idle = min_base
                .saturating_mul(8)
                .min(FLUSH_DELAY_MAX)
                .max(min_base);
            current.saturating_mul(2).clamp(min_base, max_idle)
        }
        FlushCadence::Unused => current
            .saturating_mul(2)
            .clamp(min_base, FLUSH_DELAY_MAX.max(min_base)),
    }
}

/// Flushes an outbox when woken and on an adaptive timer, and renews its leases in between.
pub(super) async fn run_periodic_flusher<R, F, Fut>(
    flush_every: Duration,
    notify: Arc<Notify>,
    mut shutdown_rx: watch::Receiver<bool>,
    mut on_renew: R,
    mut on_flush: F,
) where
    R: FnMut(),
    F: FnMut() -> Fut,
    Fut: Future<Output = FlushCadence>,
{
    let base = flush_every.max(Duration::from_millis(10));
    let mut current_delay = base;
    let mut cadence = FlushCadence::Idle;
    let mut next_flush_at = tokio::time::Instant::now();
    let mut renew_tick = tokio::time::interval(LEASE_RENEW_INTERVAL);
    renew_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Keep one pinned `notified` armed across `renew_tick` AND across `on_flush().await` so
    // `notify_waiters()` can never be dropped in any select/poll gap.
    let mut notified = Box::pin(notify.notified());
    notified.as_mut().enable();
    loop {
        tokio::select! {
            biased;
            _ = shutdown_rx.changed() => if *shutdown_rx.borrow() { break; },
            _ = renew_tick.tick(), if cadence != FlushCadence::Unused => on_renew(),
            _ = tokio::time::sleep_until(next_flush_at) => {
                cadence = on_flush().await;
                let woken_during_flush = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(notified.as_mut().poll(cx).is_ready())
                })
                .await;
                if woken_during_flush {
                    notified = Box::pin(notify.notified());
                    notified.as_mut().enable();
                    current_delay = base;
                    next_flush_at = tokio::time::Instant::now();
                } else {
                    current_delay = next_flush_delay(base, current_delay, cadence);
                    next_flush_at = tokio::time::Instant::now() + current_delay;
                }
            }
            () = &mut notified => {
                notified = Box::pin(notify.notified());
                notified.as_mut().enable();
                current_delay = base;
                cadence = on_flush().await;
                let woken_during_flush = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(notified.as_mut().poll(cx).is_ready())
                })
                .await;
                if woken_during_flush {
                    notified = Box::pin(notify.notified());
                    notified.as_mut().enable();
                    next_flush_at = tokio::time::Instant::now();
                } else {
                    current_delay = next_flush_delay(base, current_delay, cadence);
                    next_flush_at = tokio::time::Instant::now() + current_delay;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn adaptive_flush_delay_backs_off_when_idle_and_resets_when_pending() {
        let base = Duration::from_secs(1);
        let d1 = next_flush_delay(base, base, FlushCadence::Idle);
        assert_eq!(d1, Duration::from_secs(2));
        let d2 = next_flush_delay(base, d1, FlushCadence::Idle);
        assert_eq!(d2, Duration::from_secs(4));
        let d3 = next_flush_delay(base, d2, FlushCadence::Idle);
        assert_eq!(d3, Duration::from_secs(8));
        let d4 = next_flush_delay(base, d3, FlushCadence::Idle);
        assert_eq!(d4, Duration::from_secs(8));
        assert_eq!(
            next_flush_delay(base, d4, FlushCadence::ActiveOrPending),
            base
        );
        // base > 30s must never panic in clamp().
        let large = Duration::from_secs(45);
        assert_eq!(next_flush_delay(large, large, FlushCadence::Idle), large);
    }

    #[tokio::test(start_paused = true)]
    async fn adaptive_flusher_cuts_idle_wakeups_and_never_loses_notify_waiters() {
        let notify = Arc::new(Notify::new());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let flushes = Arc::new(AtomicUsize::new(0));
        let flushes_bg = Arc::clone(&flushes);
        let notify_bg = Arc::clone(&notify);
        let task = tokio::spawn(run_periodic_flusher(
            Duration::from_secs(1),
            notify_bg,
            shutdown_rx,
            || {},
            move || {
                let count = flushes_bg.fetch_add(1, Ordering::SeqCst);
                let notify_inner = Arc::clone(&notify);
                async move {
                    if count == 0 {
                        // Fire notify_waiters() MID-FLUSH; pinned enable() must capture it!
                        tokio::task::yield_now().await;
                        notify_inner.notify_waiters();
                    }
                    FlushCadence::Idle
                }
            },
        ));

        // First flush + captured mid-flush notify_waiters() run immediately at t=0.
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        assert!(
            flushes.load(Ordering::SeqCst) >= 2,
            "mid-flush notify_waiters() must not be lost"
        );

        // Over 64s of idle time: fixed 1s loop would wake 64 times; adaptive (8s cap) <= 12 times!
        let before = flushes.load(Ordering::SeqCst);
        for _ in 0..64 {
            tokio::time::advance(Duration::from_secs(1)).await;
            tokio::task::yield_now().await;
        }
        let delta = flushes.load(Ordering::SeqCst) - before;
        assert!(
            delta <= 14,
            "expected adaptive idle backoff (<= 14 flushes in 64s vs 64 fixed), got {delta}"
        );
        let _ = shutdown_tx.send(true);
        let _ = task.await;
    }

    #[test]
    fn channel_egress_hold_gate_blocks_live_vault_and_pattern_secrets_across_platforms() {
        let canary = "vault-chan-canary-7788aabb";
        let _guard = goat2_host_secrets::register_vault_secret_fingerprint(canary).unwrap();
        let gh = format!("ghp_{}", "Z9y8X7w6V5".repeat(4));
        for platform in ["slack", "discord", "telegram"] {
            for (payload, s) in [(format!("k={canary}"), canary), (gh.clone(), gh.as_str())] {
                let e = check_channel_egress(platform, "c1", "o1", &payload).unwrap_err();
                assert_eq!(e.code, goat2_host_secrets::ERR_OUTBOUND_SECRET_EGRESS_HELD);
                assert!(e.confirmation_prompt.contains("confirm or discard in GOAT"));
                assert!(!format!("{e:?}").contains(s));
            }
        }
        // Whole-reply pre-chunk scan drops all chunks when a private key spans > 2,000 chars.
        let big_key = format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----",
            "K".repeat(2400)
        );
        let mut held = 0;
        let allowed = filter_whole_replies(
            "discord",
            "c1",
            "thr_1",
            vec![(1, big_key), (2, "all clear".into())],
            |_, _, _| held += 1,
        );
        assert_eq!(held, 1);
        assert_eq!(allowed, vec![(2, "all clear".into())]);
    }
}
