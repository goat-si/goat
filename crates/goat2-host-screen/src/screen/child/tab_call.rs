//! Browser tab calls routed through the desktop relay, with emergency-stop and vault gates.
use super::*;
use crate::screen;

impl CellState<'_> {
    /// A routed tab method: emergency stop, vault permit, relay call and reply bookkeeping.
    pub(super) async fn on_tab_call(
        &mut self,
        env: &CellEnv<'_>,
        frame: Value,
        method: screen::tabs::TabMethod,
        call_started: std::time::Instant,
    ) -> Result<Flow, ChildError> {
        let CellEnv {
            thread,
            run_id,
            turn_id,
            cell_id,
            tab_port,
            cursor_phases,
            secret_requests,
            vault_policy,
            emergency_stop,
            bindings,
            landed,
            images,
            actions,
            binding_hints,
            upload_roots,
            site_notes,
            browser_policy,
            app_limits,
            deadline,
            ..
        } = *env;
        let CellState { input, .. } = self;
        let input = &mut **input;
        let start_stop_gen = emergency_stop
            .as_ref()
            .map(|estop| *estop.generation.borrow());
        if emergency_stop.as_ref().is_some_and(|estop| {
            estop
                .state
                .as_ref()
                .is_some_and(|rx| rx.borrow().emergency_stopped)
        }) {
            actions.lock().unwrap().note_tab(method);
            let err_obj = json!({
                "code": "computer_use_emergency_stopped",
                "message": "Computer use emergency stop is active; nothing was sent.",
                "nextStep": "Resume computer use explicitly before using browser automation.",
                "effectStarted": false,
                "nothingSent": true,
            });
            record_screen_call(actions, &frame, &json!({"error": err_obj}), call_started);
            send_frame(
                input,
                &json!({
                    "t": "reply",
                    "cellId": cell_id,
                    "callId": frame["callId"],
                    "error": err_obj,
                }),
            )
            .await?;
            return Ok(Flow::Continue);
        }
        let vault_permit = if matches!(
            method,
            screen::tabs::TabMethod::FillSecret
                | screen::tabs::TabMethod::FillLogin
                | screen::tabs::TabMethod::FillCard
                | screen::tabs::TabMethod::FillOneTimeCode
        ) {
            if let Some(policy) = vault_policy.as_ref() {
                match policy(thread) {
                    screen::supervisor::VaultAccess::Granted(permit) => Some(permit),
                    screen::supervisor::VaultAccess::Denied => {
                        send_frame(input, &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":{"code":"capability_denied", "message":"This thread cannot access personal vaults.", "effectStarted":false, "nothingSent":true}})).await?;
                        return Ok(Flow::Continue);
                    }
                    screen::supervisor::VaultAccess::Busy => {
                        send_frame(input, &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":{"code":"policy_busy", "message":"A capability update is in progress; retry after it finishes.", "effectStarted":false, "nothingSent":true, "retryable":true}})).await?;
                        return Ok(Flow::Continue);
                    }
                }
            } else {
                None
            }
        } else {
            None
        };
        let call_id = frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
        // Only a call that can change the tab can have landed; a read that is
        // stopped mid-wait is never counted.
        if method.effecting() {
            landed.lock().unwrap().insert(call_id);
        }
        actions.lock().unwrap().note_tab(method);
        let ctx = screen::tabs::TabCallCtx {
            thread,
            run_id,
            turn_id,
            cell_id,
            call_id,
            deadline,
            return_bytes: app_limits.return_bytes as usize,
            image_bytes: app_limits.image_bytes as usize,
            cursor_phases: cursor_phases.as_ref(),
            secret_requests: secret_requests.as_deref(),
            binding_hints,
            upload_roots,
            site_notes,
            browser_policy,
        };
        let mut estop_watch = emergency_stop.clone();
        let wait_estop = async {
            let Some(estop) = estop_watch.as_mut() else {
                return std::future::pending::<()>().await;
            };
            let start_gen = start_stop_gen.unwrap_or(0);
            let mut state_rx = estop.state.take();
            let gen_rx = &mut estop.generation;
            let wait_gen = async {
                if *gen_rx.borrow_and_update() != start_gen {
                    return;
                }
                while gen_rx.changed().await.is_ok() {
                    if *gen_rx.borrow() != start_gen {
                        return;
                    }
                }
                std::future::pending::<()>().await
            };
            let wait_state = async {
                match state_rx.as_mut() {
                    Some(rx) => {
                        if rx.borrow_and_update().emergency_stopped {
                            return;
                        }
                        while rx.changed().await.is_ok() {
                            if rx.borrow().emergency_stopped {
                                return;
                            }
                        }
                        std::future::pending::<()>().await
                    }
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                biased;
                _ = wait_gen => {}
                _ = wait_state => {}
            }
        };
        let reply_outcome = tokio::select! {
            biased;
            _ = wait_estop => {
                // Dropping the in-flight tab future immediately runs
                // `TabRelay::PendingGuard` (`HostFrame::ScreenTabCancel`)
                // and `BrowserHelperClient::PendingGuard` (`cancel`).
                let may_have_landed = method.effecting();
                let err_obj = if may_have_landed {
                    json!({
                        "code": "computer_use_emergency_stopped",
                        "message": "Computer use emergency stop interrupted this browser call; inspect the target before retrying.",
                        "nextStep": "Resume computer use explicitly and inspect the page before retrying.",
                        "effectStarted": true,
                        "nothingSent": false,
                    })
                } else {
                    json!({
                        "code": "computer_use_emergency_stopped",
                        "message": "Computer use emergency stop interrupted this browser call.",
                        "nextStep": "Resume computer use explicitly before using browser automation.",
                        "effectStarted": false,
                        "nothingSent": false,
                    })
                };
                screen::tabs::TabCallReply {
                    body: json!({"error": err_obj}),
                    may_have_landed,
                    delivered_site_note_origin: None,
                }
            }
            outcome = screen::tabs::call_with_delivery(
                tab_port.as_deref(),
                &ctx,
                method,
                &frame,
                bindings,
                images,
            ) => outcome,
        };
        drop(vault_permit);
        let body = reply_outcome.body;
        let may_have_landed = reply_outcome.may_have_landed;
        let mut delivery_guard = DeliveryGuard {
            store: site_notes,
            thread,
            origin: reply_outcome.delivered_site_note_origin,
        };
        if !may_have_landed {
            landed.lock().unwrap().remove(&call_id);
        }
        let tab_url = body
            .get("result")
            .and_then(|r| r.get("v"))
            .and_then(|v| {
                v.get("url")
                    .or_else(|| v.get("tab").and_then(|t| t.get("url")))
            })
            .and_then(Value::as_str)
            .or_else(|| body.get("url").and_then(Value::as_str))
            .or_else(|| {
                frame
                    .get("args")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(|a| a.get("url"))
                    .and_then(Value::as_str)
            });
        let reply_tab_id = body
            .get("result")
            .and_then(|r| r.get("v"))
            .and_then(|v| {
                v.get("tab")
                    .and_then(|t| t.get("tabId"))
                    .or_else(|| v.get("tabId"))
            })
            .and_then(Value::as_str)
            .map(str::to_owned);
        if body.get("error").is_none()
            && let (Some(minted_id), Some(tid)) = (
                body.get("result")
                    .and_then(|r| r.get("v"))
                    .and_then(|v| v.get("targetRef"))
                    .and_then(|t| t.get("id"))
                    .and_then(Value::as_str),
                reply_tab_id.as_deref(),
            )
        {
            bindings
                .lock()
                .unwrap()
                .tab_ids
                .insert(minted_id.to_owned(), tid.to_owned());
        }
        let tab_id = reply_tab_id.or_else(|| {
            let target_id = frame
                .get("targetRef")
                .and_then(|t| t.get("id"))
                .and_then(Value::as_str)?;
            bindings.lock().unwrap().tab_ids.get(target_id).cloned()
        });
        if body.get("error").is_none()
            && let Some(url) = tab_url
        {
            let thread_id = goat2_contracts::ThreadId::new(thread);
            let icon_hash = tab_id.as_deref().and_then(|tid| {
                tab_port
                    .as_deref()?
                    .favicon_hash_for_tab(&thread_id, tid, url)
            });
            actions
                .lock()
                .unwrap()
                .note_tab_url(url, tab_id.as_deref(), icon_hash);
        }
        let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
        reply
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().cloned().unwrap_or_default());
        send_frame(input, &reply).await?;
        delivery_guard.commit();
        record_screen_call(actions, &frame, &body, call_started);
        Ok(Flow::Continue)
    }
}
