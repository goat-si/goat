//! Mirrors the answer to a remote `thread.send` with `replyTo` into this machine's external mailbox.

use goat2_contracts::ThreadId;

use super::*;

/// Mirrors a remote `thread.send { host, replyTo }` final answer into the origin host's
/// durable SQLite `external_mailboxes` store (closes G4 even during mixed-version rollouts).
pub fn watch_remote_for_external_mailbox(
    host: &Host,
    caller: Caller,
    peer_host: String,
    peer_id: String,
    remote_thread: ThreadId,
    remote_input: goat2_contracts::InputId,
    after_seq: u64,
) {
    if host.is_shutting_down() {
        return;
    }
    let watcher_guard = match host.mcp_state().external_mailboxes().acquire_watcher(
        peer_id.clone(),
        peer_host.clone(),
        remote_thread.as_str(),
        remote_input.as_str(),
    ) {
        Ok(guard) => guard,
        Err(crate::core::external_mailbox::WatcherAcquireRejection::Duplicate) => return,
        Err(crate::core::external_mailbox::WatcherAcquireRejection::CapacityReached) => {
            tracing::warn!(target: "goat2_host_core::core::mcp_ops",
                peer_id = %peer_id,
                peer_host = %peer_host,
                thread_id = remote_thread.as_str(),
                input_id = remote_input.as_str(),
                max = crate::core::external_mailbox::MAX_ACTIVE_MAILBOX_WATCHERS,
                "external mailbox watcher cap reached; skipping remote auto-mirror watch"
            );
            return;
        }
    };
    let owner = host;
    let host = owner.clone();
    let outside_grant = crate::auth::active_outside_client();
    let task = tokio::spawn(
        crate::auth::ACTIVE_OUTSIDE_CLIENT.scope(outside_grant, async move {
            let _watcher_guard = watcher_guard;
            let cfg = RemoteMailboxWatchConfig {
                max_total: Duration::from_secs(30 * 60),
                needs_human_initial_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL,
                needs_human_max_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX,
            };
            run_remote_external_mailbox_watch_loop(
                &host,
                RemoteMailboxWatchTarget {
                    peer_host: &peer_host,
                    peer_id: &peer_id,
                    remote_thread: &remote_thread,
                    remote_input: &remote_input,
                    after_seq,
                    cfg,
                },
                |cursor_seq| {
                    let host = host.clone();
                    let caller = caller.clone();
                    let peer_host = peer_host.clone();
                    let remote_thread = remote_thread.clone();
                    let remote_input = remote_input.clone();
                    async move {
                        let args = crate::api::ThreadWaitArgs {
                            thread_id: remote_thread,
                            host: Some(peer_host.clone()),
                            run_id: None,
                            timeout_ms: Some(25_000),
                            after_seq: Some(cursor_seq),
                            input_id: Some(remote_input),
                            return_reply: Some(true),
                            until_delegated_work_settled: None,
                        };
                        crate::mcp::remote_dispatch::thread_wait_remote(
                            &host, &caller, &peer_host, args,
                        )
                        .await
                    }
                },
            )
            .await;
        }),
    );
    owner.track(&task);
    if owner.is_shutting_down() {
        task.abort();
    }
}

/// Initial and capped exponential backoff between remote Pen 2 `thread.wait` retries while a
/// remote thread is waiting in `needs_human`, preventing zero-backoff WS handshake hot-loops.
pub const REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL: Duration = Duration::from_secs(2);

pub const REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
pub struct RemoteMailboxWatchConfig {
    pub max_total: Duration,
    pub needs_human_initial_backoff: Duration,
    pub needs_human_max_backoff: Duration,
}

pub struct RemoteMailboxWatchTarget<'a> {
    pub peer_host: &'a str,
    pub peer_id: &'a str,
    pub remote_thread: &'a ThreadId,
    pub remote_input: &'a goat2_contracts::InputId,
    pub after_seq: u64,
    pub cfg: RemoteMailboxWatchConfig,
}

pub async fn run_remote_external_mailbox_watch_loop<F, Fut>(
    host: &Host,
    target: RemoteMailboxWatchTarget<'_>,
    mut poll_once: F,
) where
    F: FnMut(u64) -> Fut,
    Fut: std::future::Future<Output = SurfaceResult>,
{
    let started = tokio::time::Instant::now();
    let mut cursor_seq = target.after_seq;
    let initial_backoff = target
        .cfg
        .needs_human_initial_backoff
        .min(target.cfg.needs_human_max_backoff);
    let max_backoff = target.cfg.needs_human_max_backoff.max(initial_backoff);
    let mut needs_human_backoff = initial_backoff;

    while started.elapsed() < target.cfg.max_total {
        if host.is_shutting_down() {
            break;
        }
        if !host
            .mcp_state()
            .external_mailboxes()
            .has_live_peer_async(
                target.peer_id.to_owned(),
                crate::core::external_mailbox::now_unix_ms(),
            )
            .await
            .unwrap_or(false)
        {
            break;
        }
        let result = poll_once(cursor_seq).await;
        match result {
            SurfaceResult::Ok { value, .. } => {
                let outcome = value["outcome"].as_str().unwrap_or("");
                if let Some(next) = value["nextAfterSeq"].as_u64() {
                    cursor_seq = cursor_seq.max(next);
                }
                match outcome {
                    "replied" | "failed" => {
                        let kind = if outcome == "failed" {
                            crate::api::MailboxMessageKind::Error
                        } else {
                            crate::api::MailboxMessageKind::Reply
                        };
                        let raw_text = value["replyText"]
                            .as_str()
                            .or_else(|| value["reason"].as_str())
                            .unwrap_or("");
                        let text = crate::core::external_mailbox::truncate_utf8(
                            if raw_text.is_empty() {
                                "(empty reply)"
                            } else {
                                raw_text
                            },
                            crate::core::external_mailbox::MAILBOX_MAX_MESSAGE_BYTES,
                        );
                        let dedup_key = crate::core::external_mailbox::auto_reply_dedup_key(
                            target.peer_host,
                            target.remote_thread.as_str(),
                            target.remote_input.as_str(),
                        );
                        match host
                            .mcp_state()
                            .external_mailboxes()
                            .send_async(
                                target.peer_id.to_owned(),
                                target.remote_thread.as_str().to_owned(),
                                target.peer_host.to_owned(),
                                kind,
                                text,
                                Some(target.remote_input.as_str().to_owned()),
                                Some(dedup_key),
                                None,
                                crate::core::external_mailbox::now_unix_ms(),
                            )
                            .await
                        {
                            Ok(_)
                            | Err(crate::core::external_mailbox::MailboxError::NotFound(_)) => {}
                            Err(err) => {
                                tracing::warn!(target: "goat2_host_core::core::mcp_ops",
                                    peer_id = %target.peer_id,
                                    peer_host = %target.peer_host,
                                    thread_id = target.remote_thread.as_str(),
                                    input_id = target.remote_input.as_str(),
                                    error = ?err,
                                    "failed to auto-mirror remote reply into external mailbox"
                                );
                            }
                        }
                        break;
                    }
                    "still_running" => {
                        needs_human_backoff = initial_backoff;
                    }
                    "needs_human" => {
                        let remaining = target.cfg.max_total.saturating_sub(started.elapsed());
                        if remaining.is_zero() || host.is_shutting_down() {
                            break;
                        }
                        let sleep_for = needs_human_backoff.min(remaining);
                        if !sleep_for.is_zero() {
                            tokio::time::sleep(sleep_for).await;
                        }
                        needs_human_backoff =
                            needs_human_backoff.saturating_mul(2).min(max_backoff);
                    }
                    _ => break,
                }
            }
            SurfaceResult::NeedsHuman { .. } => {
                let remaining = target.cfg.max_total.saturating_sub(started.elapsed());
                if remaining.is_zero() || host.is_shutting_down() {
                    break;
                }
                let sleep_for = needs_human_backoff.min(remaining);
                if !sleep_for.is_zero() {
                    tokio::time::sleep(sleep_for).await;
                }
                needs_human_backoff = needs_human_backoff.saturating_mul(2).min(max_backoff);
            }
            SurfaceResult::Error { .. } => break,
        }
    }
}
