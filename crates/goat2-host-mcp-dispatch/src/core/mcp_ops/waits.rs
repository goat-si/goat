//! Host methods for waits: run ends, log baselines and reply waits.

use super::*;

impl McpSurface {
    /// `thread.wait` in reply mode: local, or on the peer that holds the thread.
    pub(super) async fn thread_wait_reply(
        &self,
        caller: &Caller,
        args: ThreadWaitArgs,
    ) -> SurfaceResult {
        let remote_host = match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(h) => h,
            Err(e) => return e,
        };
        let has_host = remote_host.is_some();
        let used_override = match crate::core::cross_thread_access::authorize_history_access(
            self,
            caller,
            &args.thread_id,
            has_host,
            true,
        )
        .await
        {
            Ok(used) => used,
            Err(denied) => return denied.into(),
        };
        // The result of a request to another bot goes to this wait and not to a wake.
        let (asker, asked) = (&caller.thread_id, args.input_id.clone());
        let awaited = (args.return_reply == Some(true))
            .then(|| {
                goat2_host_bot::bot::board_collab::expect_result_of(
                    self,
                    (asker, &caller.run_id),
                    &args.thread_id,
                    asked.as_ref(),
                )
            })
            .flatten();
        if let Some(peer_host) = remote_host {
            let mut res =
                crate::mcp::remote_dispatch::thread_wait_remote(self, caller, &peer_host, args)
                    .await;
            if let (Some(awaited), SurfaceResult::Ok { value, .. }) = (awaited, &mut res) {
                *value = awaited.hand_over_wait(value.take()).await;
            }
            return crate::core::cross_thread_access::gate_wait_result_if_override(
                self,
                caller,
                used_override,
                true,
                res,
            )
            .await;
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) if c.id != caller.thread_id => c,
            Ok(_) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "cannot wait on itself",
                );
            }
            Err(e) => return *e,
        };
        let is_child = card
            .parent
            .as_ref()
            .is_some_and(|parent| parent.thread_id == caller.thread_id);
        let covered = self.completion_wake_covered(asker, &card.id, None)
            || goat2_host_bot::bot::board_collab::returns_by_itself(
                self,
                asker,
                &card.id,
                asked.as_ref(),
            );
        let wait_mode_child =
            is_child || self.wait_mode_children(&caller.run_id).contains(&card.id);
        // Give up the run slot before the wait: the watched thread may need it to start.
        let (_guard, promotion) = self.register_inflight_wait(
            &caller.thread_id,
            &caller.run_id,
            crate::core::wait_promotion::InflightWaitKind::Reply,
            wait_mode_child.then_some(&card.id),
        );
        let parked = self.park_caller(caller);
        let timeout = args.timeout_ms.map_or(self.options().max_wait, |ms| {
            Duration::from_millis(ms).min(self.options().max_wait)
        });
        let deadline = tokio::time::Instant::now() + timeout;
        let watch_host = self.clone();
        let watch_card = card.clone();
        let watch_args = args.clone();
        let mut wait =
            Box::pin(async move { watch_host.reply_wait_on(&watch_card, &watch_args).await });
        let mut promoted = None;
        let result = tokio::select! {
            biased;
            result = &mut wait => Some(result),
            signal = promotion => match signal {
                Ok(signal) => { promoted = Some(signal); None },
                Err(_) => Some((&mut wait).await),
            },
        };
        if promoted.is_some() && !covered {
            let waits = self.background_wait(&caller.thread_id, &caller.run_id);
            let target_id = card.id.clone();
            self.spawn_background_wait(async move {
                if let SurfaceResult::Ok { value, .. } = wait.await {
                    let outcome = value.get("outcome").and_then(|v| v.as_str());
                    if matches!(outcome, Some("replied" | "needs_human"))
                        || (outcome == Some("failed")
                            && value.get("runOutcome").and_then(|v| v.as_str()) == Some("failed"))
                    {
                        waits.wake(&target_id, value).await;
                    }
                }
            });
        }
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promoted {
            let mut value = json!({
                "released": "promoted_to_background",
                "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id,
                "threadId": card.id,
                "childStillRunning": self.runtime_of(&card.id).is_some_and(|rt| rt.busy),
                "next": "A new message from the person arrived, so this wait moved to the background while the child keeps running. Answer the person's new message now; the child's result will wake this thread when it finishes.",
            });
            value["wakesOnCompletion"] = json!(true);
            if !covered {
                value["wakesOnCompletion"] = json!(true);
                value["backgroundDeadlineMs"] = json!(
                    deadline
                        .saturating_duration_since(tokio::time::Instant::now())
                        .as_millis() as u64
                );
                value["next"] = json!(
                    "Answer the person's new message now; this thread will be woken with the result if it arrives within the original wait window."
                );
            } else {
                value["next"] = json!(
                    "Answer the person's new message now; its result will wake this thread when it finishes."
                );
            }
            return SurfaceResult::ok(value);
        }
        let mut result = result.expect("promotion returned above");
        if let (Some(awaited), SurfaceResult::Ok { value, .. }) = (awaited, &mut result) {
            *value = awaited.hand_over_wait(value.take()).await;
        }
        crate::core::cross_thread_access::gate_wait_result_if_override(
            self,
            caller,
            used_override,
            false,
            result,
        )
        .await
    }

    /// The reply inbox's clock: milliseconds since this host started.
    pub(super) fn inbox_now(&self) -> u64 {
        self.mcp_state().reply_inbox_clock().elapsed().as_millis() as u64
    }
}
