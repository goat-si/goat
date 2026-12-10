//! Inbox and external mailbox watches.

use super::*;

impl Host {
    /// S3: watches for the reply to an outside client's message (the run that consumes `input`,
    /// by [crate::api::ReplyWatch]'s rules) and files it in that client's inbox, keyed by the
    /// caller identity its token gives (`client:<tokenId>`). Waits through open requests, at most
    /// the inbox's time to live. A message already watched or delivered (a retried send) is left
    /// as it is and only reported. The watch never ends silently while the client could still read
    /// it: a deleted thread, or a log that stays unreadable after [INBOX_WATCH_ATTEMPTS] tries,
    /// files a `failed` delivery saying why.
    pub(crate) fn watch_for_inbox(
        &self,
        owner: &ThreadId,
        thread: &ThreadId,
        input: &goat2_contracts::InputId,
        after: u64,
    ) -> Result<crate::api::InboxWatch, crate::api::InboxFull> {
        use goat2_contracts::ThreadReplyOutcome;
        if self.is_shutting_down() {
            return Err(crate::api::InboxFull::Pending);
        }
        let owner = owner.as_str().to_owned();
        let state = self
            .inner
            .mcp
            .with_reply_inbox(|inbox| inbox.watch(&owner, thread, input, self.inbox_now()))?;
        if state != crate::api::InboxWatch::Started {
            return Ok(state);
        }
        let host = self.clone();
        let owner_for_task = owner.clone();
        let (thread_for_task, input_for_task) = (thread.clone(), input.clone());
        let task = tokio::spawn(async move {
            let ttl = Duration::from_millis(crate::api::REPLY_INBOX_TTL_MS);
            let started = tokio::time::Instant::now();
            let deleted = || {
                (
                    ThreadReplyOutcome::Failed,
                    None,
                    None,
                    "The thread was deleted before the run that took this message ended."
                        .to_owned(),
                )
            };
            let mut failures = 0u32;
            // (outcome, run, reply seq, summary text), or None when the inbox's hour passed.
            let filed = loop {
                if host.is_shutting_down() {
                    break None;
                }
                let left = ttl.saturating_sub(started.elapsed());
                if left.is_zero() {
                    break None;
                }
                match host
                    .wait_reply_until(
                        &thread_for_task,
                        after,
                        Some(input_for_task.clone()),
                        true,
                        left,
                        true,
                    )
                    .await
                {
                    Ok(reply) => match reply.outcome {
                        ThreadReplyOutcome::Replied | ThreadReplyOutcome::Failed => {
                            let text = reply.reply_text.or(reply.reason).unwrap_or_default();
                            break Some((reply.outcome, reply.run_id, reply.reply_seq, text));
                        }
                        // A settle-only wait is idle only when the thread's feed closed: deleted.
                        ThreadReplyOutcome::Idle => break Some(deleted()),
                        _ => break None,
                    },
                    Err(_) if host.inner.store.card(&thread_for_task).is_none() => {
                        break Some(deleted());
                    }
                    Err(e) => {
                        if host.is_shutting_down() {
                            break None;
                        }
                        failures += 1;
                        if failures >= INBOX_WATCH_ATTEMPTS {
                            let why = match *e {
                                SurfaceResult::Error { error } => error.message,
                                _ => "the thread log could not be read".to_owned(),
                            };
                            break Some((
                                ThreadReplyOutcome::Failed,
                                None,
                                None,
                                format!(
                                    "GOAT could not follow the thread to find this reply ({why}); read the thread with thread.read."
                                ),
                            ));
                        }
                        tokio::time::sleep(Duration::from_secs(1 << failures)).await;
                        if host.is_shutting_down() {
                            break None;
                        }
                    }
                }
            };
            let now = host.inbox_now();
            host.inner.mcp.with_reply_inbox(|inbox| match filed {
                Some((outcome, run_id, reply_seq, text)) => {
                    let summary: String = text
                        .chars()
                        .take(goat2_contracts::THREAD_REPLY_SUMMARY_MAX_CHARS)
                        .collect();
                    inbox.deliver(
                        &owner_for_task,
                        goat2_contracts::ThreadReplyDelivery {
                            delivery_id: String::new(),
                            thread_id: thread_for_task.clone(),
                            in_reply_to_input_id: input_for_task.clone(),
                            outcome,
                            run_id,
                            reply_seq,
                            summary,
                        },
                        now,
                    );
                }
                // The inbox's hour passed or host is shutting down: forget the pending watch.
                None => inbox.forget(&owner_for_task, &thread_for_task, &input_for_task),
            })
        });
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
            self.inner
                .mcp
                .with_reply_inbox(|inbox| inbox.forget(&owner, thread, input));
            return Err(crate::api::InboxFull::Pending);
        }
        Ok(state)
    }

    /// Mirrors the final `RunFinished` answer for a local `thread.send { replyTo }` into the
    /// durable SQLite `external_mailboxes` store using a fixed-length deterministic SHA-256
    /// `clientRequestId` so retries never duplicate deliveries.
    pub(crate) fn watch_for_external_mailbox(
        &self,
        peer_id: String,
        thread: ThreadId,
        input: goat2_contracts::InputId,
        after: u64,
    ) {
        use goat2_contracts::ThreadReplyOutcome;
        if self.is_shutting_down() {
            return;
        }
        let watcher_guard = match self.inner.mcp.external_mailboxes().acquire_watcher(
            peer_id.clone(),
            "local",
            thread.as_str(),
            input.as_str(),
        ) {
            Ok(guard) => guard,
            Err(crate::core::external_mailbox::WatcherAcquireRejection::Duplicate) => return,
            Err(crate::core::external_mailbox::WatcherAcquireRejection::CapacityReached) => {
                tracing::warn!(target: "goat2_host_core::core::mcp_ops",
                    peer_id = %peer_id,
                    thread_id = thread.as_str(),
                    input_id = input.as_str(),
                    max = crate::core::external_mailbox::MAX_ACTIVE_MAILBOX_WATCHERS,
                    "external mailbox watcher cap reached; skipping local auto-mirror watch"
                );
                return;
            }
        };
        let host = self.clone();
        let task = tokio::spawn(async move {
            let _watcher_guard = watcher_guard;
            let ttl = Duration::from_millis(crate::api::REPLY_INBOX_TTL_MS);
            let started = tokio::time::Instant::now();
            let mut failures = 0u32;
            let filed = loop {
                if host.is_shutting_down() {
                    break None;
                }
                if !host
                    .inner
                    .mcp
                    .external_mailboxes()
                    .has_live_peer_async(
                        peer_id.clone(),
                        crate::core::external_mailbox::now_unix_ms(),
                    )
                    .await
                    .unwrap_or(false)
                {
                    break None;
                }
                let left = ttl.saturating_sub(started.elapsed());
                if left.is_zero() {
                    break None;
                }
                match host
                    .wait_reply_until(&thread, after, Some(input.clone()), true, left, true)
                    .await
                {
                    Ok(reply) => match reply.outcome {
                        ThreadReplyOutcome::Replied => {
                            let text = reply.reply_text.or(reply.reason).unwrap_or_default();
                            break Some((crate::api::MailboxMessageKind::Reply, text));
                        }
                        ThreadReplyOutcome::Failed => {
                            let text = reply
                                .reply_text
                                .or(reply.reason)
                                .unwrap_or_else(|| "Run failed.".to_owned());
                            break Some((crate::api::MailboxMessageKind::Error, text));
                        }
                        ThreadReplyOutcome::Idle => {
                            break Some((
                                crate::api::MailboxMessageKind::Error,
                                "The thread was deleted before the run that took this message ended."
                                    .to_owned(),
                            ));
                        }
                        _ => break None,
                    },
                    Err(_) if host.inner.store.card(&thread).is_none() => {
                        break Some((
                            crate::api::MailboxMessageKind::Error,
                            "The thread was deleted before the run that took this message ended."
                                .to_owned(),
                        ));
                    }
                    Err(_) => {
                        if host.is_shutting_down() {
                            break None;
                        }
                        failures += 1;
                        if failures >= INBOX_WATCH_ATTEMPTS {
                            break None;
                        }
                        tokio::time::sleep(Duration::from_secs(1 << failures)).await;
                        if host.is_shutting_down() {
                            break None;
                        }
                    }
                }
            };
            if let Some((kind, raw_text)) = filed {
                let text = crate::core::external_mailbox::truncate_utf8(
                    if raw_text.is_empty() {
                        "(empty reply)"
                    } else {
                        &raw_text
                    },
                    crate::core::external_mailbox::MAILBOX_MAX_MESSAGE_BYTES,
                );
                let dedup_key = crate::core::external_mailbox::auto_reply_dedup_key(
                    "local",
                    thread.as_str(),
                    input.as_str(),
                );
                match host
                    .inner
                    .mcp
                    .external_mailboxes()
                    .send_async(
                        peer_id.clone(),
                        thread.as_str().to_owned(),
                        "local".to_owned(),
                        kind,
                        text,
                        Some(input.as_str().to_owned()),
                        Some(dedup_key),
                        None,
                        crate::core::external_mailbox::now_unix_ms(),
                    )
                    .await
                {
                    Ok(_) | Err(crate::core::external_mailbox::MailboxError::NotFound(_)) => {}
                    Err(err) => {
                        tracing::warn!(target: "goat2_host_core::core::mcp_ops",
                            peer_id = %peer_id,
                            thread_id = thread.as_str(),
                            input_id = input.as_str(),
                            error = ?err,
                            "failed to auto-mirror local reply into external mailbox"
                        );
                    }
                }
            }
        });
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
        }
    }

    /// S3: the `inbox` field of an outside client's `thread.send` result: watches the message
    /// (once, also when a retried send finds it) from its `baselineSeq`.
    pub(super) fn inbox_state(
        &self,
        caller: &Caller,
        thread: &ThreadId,
        input: &goat2_contracts::InputId,
        value: &serde_json::Value,
    ) -> &'static str {
        if self.is_shutting_down() {
            return "unavailable";
        }
        let Some(after) = value["baselineSeq"].as_u64() else {
            return "unavailable";
        };
        match self.watch_for_inbox(&caller.thread_id, thread, input, after) {
            Ok(crate::api::InboxWatch::Started | crate::api::InboxWatch::Watching) => "watching",
            Ok(crate::api::InboxWatch::Delivered) => "delivered",
            Err(_) => "full",
        }
    }
}
