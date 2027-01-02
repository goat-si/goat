//! Browser tab calls routed through the desktop relay, with emergency-stop and vault gates.
use super::*;
use crate::screen;
use goat2_host_kit::locked::Locked as _;

pub(in crate::screen) fn clipboard_paste_blocked_error() -> Value {
    json!({
        "code": "permission_denied",
        "detail": "clipboard_paste_blocked",
        "message": "Paste would insert the person's clipboard. Copy within this cell first, or use type() to insert text.",
        "effectStarted": false,
        "nothingSent": true,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::screen) enum TabClipboardChord {
    Copy,
    Paste,
}

/// Classifies a `press_key` argument object (`{ key: "c", modifiers: ["meta"] }` or `{ key: "cmd+c" }`)
/// into a clipboard copy/cut or paste intent. Shared by `tab_call.rs` and `tabs/batch.rs`.
pub(in crate::screen) fn classify_tab_press_key_clipboard_chord(
    args: &serde_json::Map<String, Value>,
) -> Option<TabClipboardChord> {
    let raw_key = args.get("key").and_then(Value::as_str)?.trim();
    if raw_key.is_empty() {
        return None;
    }
    let mut mods = std::collections::HashSet::<&'static str>::new();
    let normalize_mod = |m: &str| -> Option<&'static str> {
        match m.trim().to_ascii_lowercase().as_str() {
            "meta" | "cmd" | "command" | "super" => Some("cmd"),
            "control" | "ctrl" => Some("ctrl"),
            "alt" | "option" => Some("alt"),
            "shift" => Some("shift"),
            _ => None,
        }
    };
    if let Some(arr) = args.get("modifiers").and_then(Value::as_array) {
        for item in arr {
            if let Some(m) = item.as_str().and_then(normalize_mod) {
                mods.insert(m);
            }
        }
    }
    let key = if raw_key.contains('+') {
        let mut parts: Vec<&str> = raw_key
            .split('+')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let last = parts.pop()?;
        for part in parts {
            if let Some(m) = normalize_mod(part) {
                mods.insert(m);
            } else {
                return None;
            }
        }
        last.to_ascii_lowercase()
    } else {
        raw_key.to_ascii_lowercase()
    };

    let exactly = |set: &[&str]| mods.len() == set.len() && set.iter().all(|m| mods.contains(*m));
    if ((key == "c" || key == "x")
        && (exactly(&["cmd"]) || exactly(&["ctrl"]) || exactly(&["ctrl", "shift"])))
        || (key == "insert" && exactly(&["ctrl"]))
        || ((key == "delete" || key == "forward_delete") && exactly(&["shift"]))
    {
        return Some(TabClipboardChord::Copy);
    }
    if (key == "v" && (mods.contains("cmd") || mods.contains("ctrl")))
        || (key == "insert" && mods.contains("shift"))
    {
        return Some(TabClipboardChord::Paste);
    }
    None
}

/// Normalizes a tab `press_key` payload (`{ key: "c", modifiers: ["meta"] }` or `{ key: "cmd+c" }`)
/// into a clipboard copy/cut or paste intent so `screen.tab()` and `screen.app()` share the cell's
/// `CellClipboard` provenance ledger.
fn classify_tab_clipboard_chord(
    method: screen::tabs::TabMethod,
    frame: &Value,
) -> Option<TabClipboardChord> {
    if method != screen::tabs::TabMethod::PressKey {
        return None;
    }
    let args = frame
        .get("args")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_object)?;
    classify_tab_press_key_clipboard_chord(args)
}

/// Whether the call, or the step a batch stopped at, was refused because the person has the tab.
fn person_took_over(body: &Value) -> bool {
    let code = body
        .pointer("/error/code")
        .or_else(|| body.pointer("/result/v/haltReason"));
    matches!(
        code.and_then(Value::as_str),
        Some("user_in_control" | "not_in_control" | "browser_control_paused")
    )
}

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
            engine,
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
        let thread_id = goat2_contracts::ThreadId::new(thread);
        let CellState {
            input,
            call_budget,
            cell_halted_by,
            halt_lift,
            ..
        } = self;
        let input = &mut **input;
        let effecting = method.effecting()
            || (method == screen::tabs::TabMethod::Screenshot
                && frame.pointer("/args/0/path").is_some());
        if effecting && let Some(halted_id) = *cell_halted_by {
            actions.locked().note_tab(method);
            let response =
                not_run_response(halted_id, halts_for_good(halted_id, halt_lift.as_ref()));
            let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
            reply
                .as_object_mut()
                .unwrap()
                .extend(response.as_object().unwrap().clone());
            send_frame(input, &reply).await?;
            record_screen_call(actions, &frame, &response, call_started);
            return Ok(Flow::Continue);
        }
        let start_stop_gen = emergency_stop
            .as_ref()
            .map(|estop| *estop.generation.borrow());
        if emergency_stop.as_ref().is_some_and(|estop| {
            estop
                .state
                .as_ref()
                .is_some_and(|rx| rx.borrow().emergency_stopped)
        }) {
            actions.locked().note_tab(method);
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
        // Charge additional per-step call slots atomically for `tab_batch` (1..=25) AFTER
        // `cell_halted_by`, `emergency_stop`, and structural batch preflight so invalid
        // batches never burn extra call slots or falsely mark `actions.open`.
        if method == screen::tabs::TabMethod::Batch
            && let Some((extra, has_open)) =
                screen::tabs::preflight_batch_budget_info(turn_id, &frame, bindings)
        {
            if extra > 0 && !call_budget.admit_n(extra) {
                actions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .note_tab(method);
                let err_obj = json!({
                    "code": "call_limit",
                    "message": "The screen cell call limit would be exceeded by this tab.batch; nothing was sent.",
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
            if has_open {
                actions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .note_tab_open();
            }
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
        let clipboard_chord = classify_tab_clipboard_chord(method, &frame);
        let is_clipboard_paste = clipboard_chord == Some(TabClipboardChord::Paste);
        if is_clipboard_paste {
            let owns_clipboard = match engine.as_ref() {
                Some(app_engine) => app_engine.cell_owns_clipboard(&thread_id, cell_id).await,
                None => false,
            };
            if !owns_clipboard {
                actions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .note_tab(method);
                let err_obj = json!({
                    "code": "permission_denied",
                    "detail": "clipboard_paste_blocked",
                    "message": "Paste would insert the person's clipboard. Copy within this cell first, or use type() to insert text.",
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
        }
        let call_id = frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
        let copy_before = if clipboard_chord == Some(TabClipboardChord::Copy) {
            if let Some(app_engine) = engine.as_ref() {
                app_engine
                    .begin_cell_clipboard_copy(&thread_id, cell_id)
                    .await
            } else {
                None
            }
        } else {
            None
        };
        // Only a call that can change the tab can have landed; a read that is
        // stopped mid-wait is never counted.
        if effecting {
            landed.locked().insert(call_id);
        }
        actions.locked().note_tab(method);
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
                // and `HeadlessBrowser::PendingGuard` (`cancel`).
                let may_have_landed = effecting;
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
                    mutation: None,
                    body: json!({"error": err_obj}),
                    may_have_landed,
                    delivered_site_note_origins: Vec::new(),
                }
            }
            outcome = screen::tabs::call_with_delivery(
                tab_port.as_deref(),
                &ctx,
                method,
                &frame,
                bindings,
                images,
                if is_clipboard_paste {
                    screen::tabs::TabClipboardPaste::Paste(engine.as_deref())
                } else {
                    screen::tabs::TabClipboardPaste::NotPaste
                },
            ) => outcome,
        };
        drop(vault_permit);
        let mut body = reply_outcome.body;
        if person_took_over(&body)
            && let Some(lanes) = env.lanes
            && let Some(tab) = screen::tabs::named_tab(&frame, env.thread, bindings)
        {
            lanes.leave(&screen::lanes::Surface::Tab(tab));
        }
        if let Some(value) = body.get_mut("result").and_then(|r| r.get_mut("v")) {
            let mut held = images.lock().unwrap_or_else(|e| e.into_inner());
            let mut table = bindings.lock().unwrap_or_else(|e| e.into_inner());
            table.settle_shot(
                value,
                &mut held,
                shot_dedupe::wants_dedupe(frame.get("args")),
            );
        }
        if clipboard_chord == Some(TabClipboardChord::Copy)
            && let Some(app_engine) = engine.as_ref()
        {
            app_engine
                .finish_cell_clipboard_copy(
                    &thread_id,
                    cell_id,
                    copy_before,
                    body.get("error").is_none(),
                )
                .await;
        }
        let may_have_landed = reply_outcome.may_have_landed;
        let mut delivery_guard = DeliveryGuard {
            store: site_notes,
            thread,
            origins: reply_outcome.delivered_site_note_origins,
        };
        if !may_have_landed {
            landed.locked().remove(&call_id);
        } else if effecting && body.get("error").is_some() {
            // 3-surface cell halt interlock (G-06): an effecting tab call that fails after
            // effect may have landed halts subsequent effecting calls across App, Tab, and Phone.
            // Successful committed writes and `nothingSent` refusals do not halt.
            *cell_halted_by = Some(call_id);
            *halt_lift = None;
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
                .locked()
                .tab_ids
                .insert(minted_id.to_owned(), tid.to_owned());
        }
        let tab_id = reply_tab_id.or_else(|| {
            let target_id = frame
                .get("targetRef")
                .and_then(|t| t.get("id"))
                .and_then(Value::as_str)?;
            bindings.locked().tab_ids.get(target_id).cloned()
        });
        if body.get("error").is_none()
            && let Some(url) = tab_url
        {
            let icon_hash = tab_id.as_deref().and_then(|tid| {
                tab_port
                    .as_deref()?
                    .favicon_hash_for_tab(&thread_id, tid, url)
            });
            actions
                .locked()
                .note_tab_url(url, tab_id.as_deref(), icon_hash);
        }
        let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
        reply
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().cloned().unwrap_or_default());
        send_frame(input, &reply).await?;
        if let Some(mutation) = reply_outcome.mutation {
            mutation.delivered();
        }
        delivery_guard.commit();
        record_screen_call(actions, &frame, &body, call_started);
        Ok(Flow::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_split_and_combined_tab_clipboard_chords() {
        for frame in [
            json!({"args": [{"key": "c", "modifiers": ["meta"]}]}),
            json!({"args": [{"key": "C", "modifiers": ["Control"]}]}),
            json!({"args": [{"key": "x", "modifiers": ["cmd"]}]}),
            json!({"args": [{"key": "c", "modifiers": ["ctrl", "shift"]}]}),
            json!({"args": [{"key": "Insert", "modifiers": ["ctrl"]}]}),
            json!({"args": [{"key": "Delete", "modifiers": ["shift"]}]}),
            json!({"args": [{"key": "cmd+c"}]}),
            json!({"args": [{"key": "ctrl+x"}]}),
        ] {
            assert_eq!(
                classify_tab_clipboard_chord(screen::tabs::TabMethod::PressKey, &frame),
                Some(TabClipboardChord::Copy),
                "expected Copy for {frame}"
            );
        }
        for frame in [
            json!({"args": [{"key": "v", "modifiers": ["meta"]}]}),
            json!({"args": [{"key": "V", "modifiers": ["ctrl"]}]}),
            json!({"args": [{"key": "Insert", "modifiers": ["shift"]}]}),
            json!({"args": [{"key": "cmd+v"}]}),
            json!({"args": [{"key": "ctrl+v"}]}),
            json!({"args": [{"key": "shift+insert"}]}),
        ] {
            assert_eq!(
                classify_tab_clipboard_chord(screen::tabs::TabMethod::PressKey, &frame),
                Some(TabClipboardChord::Paste),
                "expected Paste for {frame}"
            );
        }
        for frame in [
            json!({"args": [{"key": "c"}]}),
            json!({"args": [{"key": "c", "modifiers": ["alt", "cmd"]}]}),
            json!({"args": [{"key": "Enter"}]}),
            json!({"args": [{"key": "v", "modifiers": ["alt"]}]}),
        ] {
            assert_eq!(
                classify_tab_clipboard_chord(screen::tabs::TabMethod::PressKey, &frame),
                None,
                "expected None for {frame}"
            );
        }
        assert_eq!(
            classify_tab_clipboard_chord(
                screen::tabs::TabMethod::TypeText,
                &json!({"args": [{"key": "cmd+c"}]})
            ),
            None
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn d2_tab_call_wires_copy_and_paste_chords_into_app_engine_clipboard_ownership() {
        use goat2_contracts::screen_relay::{ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest};
        use screen::relay::{
            TabPort as _, TabRelay,
            fake::{FakeDesktop, tab},
        };
        use std::os::unix::fs::PermissionsExt as _;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let relay = Arc::new(TabRelay::with_credential(screen::relay::new_credential()));
        relay.set_environment("env".into());
        let thread = "thread-clip";
        let thread_key = relay
            .thread_key(&goat2_contracts::ThreadId::new(thread))
            .unwrap();
        let tab_ref_wire = tab(thread_key.as_str(), "tab-clip", 1);
        let sent = Arc::new(AtomicUsize::new(0));
        let sent_for_desktop = sent.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::PressKey { tab_ref, .. } => {
                sent_for_desktop.fetch_add(1, Ordering::SeqCst);
                Some(ScreenTabOutcome::Ok {
                    tab_ref: Some(tab_ref.clone()),
                    value: ScreenRelayValue::new(json!({ "ok": true })),
                    truncated: false,
                    receipt: None,
                })
            }
            // A key press may move the page, so the next one reads the tab's status first (Part 4-2).
            ScreenTabRequest::Status { tab_ref } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab_ref.clone()),
                value: ScreenRelayValue::new(json!({ "url": "https://example.com/" })),
                truncated: false,
                receipt: None,
            }),
            _ => None,
        });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tab-clipboard-child.sh");
        static HINTS: screen::ScreenBindingHints = screen::ScreenBindingHints::EMPTY;
        let app = Arc::new(screen::app_port::fake::FakeApp::new());
        let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
        let minted_ref = screen::tabs::seed_tab_for_child_test(
            &bindings,
            thread,
            "run",
            "turn",
            "tab-clip",
            tab_ref_wire,
            Some("https://example.com"),
        );
        let script = format!(
            "#!/bin/sh\n\
             echo '{{\"t\":\"hello\",\"version\":1}}'\n\
             read boot\n\
             echo '{{\"t\":\"ready\",\"version\":1}}'\n\
             read cell\n\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"press_key\",\"targetRef\":{minted_ref},\"args\":[{{\"targetRef\":{minted_ref},\"key\":\"v\",\"modifiers\":[\"meta\"]}}]}}'\n\
             IFS= read -r r1\n\
             printf '%s\\n' \"$r1\" >> \"$0.replies\"\n\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"press_key\",\"targetRef\":{minted_ref},\"args\":[{{\"targetRef\":{minted_ref},\"key\":\"c\",\"modifiers\":[\"meta\"]}}]}}'\n\
             IFS= read -r r2\n\
             printf '%s\\n' \"$r2\" >> \"$0.replies\"\n\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":3,\"method\":\"press_key\",\"targetRef\":{minted_ref},\"args\":[{{\"targetRef\":{minted_ref},\"key\":\"v\",\"modifiers\":[\"meta\"]}}]}}'\n\
             IFS= read -r r3\n\
             printf '%s\\n' \"$r3\" >> \"$0.replies\"\n\
             echo '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":null}}'\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        child.set_browser_policy(Arc::new(screen::browser_policy::AllowAllBrowserPolicy));
        let tab_port: Arc<dyn screen::relay::TabPort> = relay;
        let out = child
            .run_with_engine(
                CellRequest {
                    brain_deadline: None,
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "cell",
                    code: "",
                    reset: false,
                    limits: json!({}),
                    wall_ms: 10_000,
                    mode: screen::goat_port::CellMode::Screen,
                    code_ctx: None,
                    binding_hints: &HINTS,
                    upload_roots: &[],
                },
                thread,
                Some(app.clone()),
                Some(tab_port),
                None,
                bindings,
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(out.frame["status"], "completed");
        assert_eq!(
            sent.load(Ordering::SeqCst),
            2,
            "only copy + post-copy paste must reach TabPort (unowned paste blocked); replies={replies:?}"
        );
        assert_eq!(
            app.clipboard_copy_events(),
            vec![("thread-clip".to_owned(), "cell".to_owned(), true)]
        );
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0]["error"]["code"], "permission_denied");
        assert_eq!(replies[0]["error"]["detail"], "clipboard_paste_blocked");
        assert_eq!(replies[0]["error"]["nothingSent"], true);
        assert!(
            replies[1].get("error").is_none(),
            "copy reply: {}",
            replies[1]
        );
        assert!(
            replies[2].get("error").is_none(),
            "owned paste reply: {}",
            replies[2]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn d2_tab_call_refuses_paste_when_app_engine_is_missing() {
        use goat2_contracts::screen_relay::{ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest};
        use screen::relay::{
            TabPort as _, TabRelay,
            fake::{FakeDesktop, tab},
        };
        use std::os::unix::fs::PermissionsExt as _;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let relay = Arc::new(TabRelay::with_credential(screen::relay::new_credential()));
        relay.set_environment("env".into());
        let thread = "thread-no-engine";
        let thread_key = relay
            .thread_key(&goat2_contracts::ThreadId::new(thread))
            .unwrap();
        let tab_ref_wire = tab(thread_key.as_str(), "tab-no-engine", 1);
        let sent = Arc::new(AtomicUsize::new(0));
        let sent_for_desktop = sent.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::PressKey { tab_ref, .. } => {
                sent_for_desktop.fetch_add(1, Ordering::SeqCst);
                Some(ScreenTabOutcome::Ok {
                    tab_ref: Some(tab_ref.clone()),
                    value: ScreenRelayValue::new(json!({ "ok": true })),
                    truncated: false,
                    receipt: None,
                })
            }
            _ => None,
        });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tab-clipboard-no-engine.sh");
        static HINTS: screen::ScreenBindingHints = screen::ScreenBindingHints::EMPTY;
        let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
        let minted_ref = screen::tabs::seed_tab_for_child_test(
            &bindings,
            thread,
            "run",
            "turn",
            "tab-no-engine",
            tab_ref_wire,
            Some("https://example.com"),
        );
        let script = format!(
            "#!/bin/sh\n\
             echo '{{\"t\":\"hello\",\"version\":1}}'\n\
             read boot\n\
             echo '{{\"t\":\"ready\",\"version\":1}}'\n\
             read cell\n\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"press_key\",\"targetRef\":{minted_ref},\"args\":[{{\"targetRef\":{minted_ref},\"key\":\"v\",\"modifiers\":[\"ctrl\"]}}]}}'\n\
             IFS= read -r r1\n\
             printf '%s\\n' \"$r1\" >> \"$0.replies\"\n\
             echo '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":null}}'\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        child.set_browser_policy(Arc::new(screen::browser_policy::AllowAllBrowserPolicy));
        let tab_port: Arc<dyn screen::relay::TabPort> = relay;
        let out = child
            .run_with_engine(
                CellRequest {
                    brain_deadline: None,
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "cell",
                    code: "",
                    reset: false,
                    limits: json!({}),
                    wall_ms: 10_000,
                    mode: screen::goat_port::CellMode::Screen,
                    code_ctx: None,
                    binding_hints: &HINTS,
                    upload_roots: &[],
                },
                thread,
                None,
                Some(tab_port),
                None,
                bindings,
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(out.frame["status"], "completed");
        assert_eq!(
            sent.load(Ordering::SeqCst),
            0,
            "missing AppEngine must fail closed and never dispatch paste"
        );
        assert_eq!(replies[0]["error"]["code"], "permission_denied");
        assert_eq!(replies[0]["error"]["detail"], "clipboard_paste_blocked");
        assert_eq!(replies[0]["error"]["nothingSent"], true);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn d2_tab_call_rechecks_clipboard_ownership_right_before_relay_dispatch() {
        use goat2_contracts::screen_relay::{ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest};
        use screen::relay::{
            TabPort as _, TabRelay,
            fake::{FakeDesktop, tab},
        };
        use std::os::unix::fs::PermissionsExt as _;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct FlippingOwnershipEngine {
            checks: AtomicUsize,
        }

        #[async_trait::async_trait]
        impl screen::app_port::AppEngine for FlippingOwnershipEngine {
            async fn readiness(
                &self,
                _thread: &goat2_contracts::ThreadId,
            ) -> screen::app_port::AppReadiness {
                screen::app_port::AppReadiness::Ready
            }
            async fn call(
                &self,
                _ctx: screen::app_port::AppCallCtx,
                _method: screen::app_port::AppMethod,
                _args: Value,
            ) -> Result<screen::app_port::AppReply, screen::app_port::AppError> {
                unreachable!("only tab paste is exercised")
            }
            async fn cell_owns_clipboard(
                &self,
                _thread: &goat2_contracts::ThreadId,
                _cell_id: &str,
            ) -> bool {
                // First check (admission) sees owned=true; second check (pre-dispatch) sees
                // an external clipboard write revoked ownership.
                self.checks.fetch_add(1, Ordering::SeqCst) == 0
            }
        }

        let relay = Arc::new(TabRelay::with_credential(screen::relay::new_credential()));
        relay.set_environment("env".into());
        let thread = "thread-toctou";
        let thread_key = relay
            .thread_key(&goat2_contracts::ThreadId::new(thread))
            .unwrap();
        let tab_ref_wire = tab(thread_key.as_str(), "tab-toctou", 1);
        let sent = Arc::new(AtomicUsize::new(0));
        let sent_for_desktop = sent.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::PressKey { tab_ref, .. } => {
                sent_for_desktop.fetch_add(1, Ordering::SeqCst);
                Some(ScreenTabOutcome::Ok {
                    tab_ref: Some(tab_ref.clone()),
                    value: ScreenRelayValue::new(json!({ "ok": true })),
                    truncated: false,
                    receipt: None,
                })
            }
            _ => None,
        });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tab-clipboard-toctou.sh");
        static HINTS: screen::ScreenBindingHints = screen::ScreenBindingHints::EMPTY;
        let engine = Arc::new(FlippingOwnershipEngine {
            checks: AtomicUsize::new(0),
        });
        let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
        let minted_ref = screen::tabs::seed_tab_for_child_test(
            &bindings,
            thread,
            "run",
            "turn",
            "tab-toctou",
            tab_ref_wire,
            Some("https://example.com"),
        );
        let script = format!(
            "#!/bin/sh\n\
             echo '{{\"t\":\"hello\",\"version\":1}}'\n\
             read boot\n\
             echo '{{\"t\":\"ready\",\"version\":1}}'\n\
             read cell\n\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"press_key\",\"targetRef\":{minted_ref},\"args\":[{{\"targetRef\":{minted_ref},\"key\":\"v\",\"modifiers\":[\"meta\"]}}]}}'\n\
             IFS= read -r r1\n\
             printf '%s\\n' \"$r1\" >> \"$0.replies\"\n\
             echo '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":null}}'\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        child.set_browser_policy(Arc::new(screen::browser_policy::AllowAllBrowserPolicy));
        let tab_port: Arc<dyn screen::relay::TabPort> = relay;
        let out = child
            .run_with_engine(
                CellRequest {
                    brain_deadline: None,
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "cell",
                    code: "",
                    reset: false,
                    limits: json!({}),
                    wall_ms: 10_000,
                    mode: screen::goat_port::CellMode::Screen,
                    code_ctx: None,
                    binding_hints: &HINTS,
                    upload_roots: &[],
                },
                thread,
                Some(engine.clone()),
                Some(tab_port),
                None,
                bindings,
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await
            .unwrap();
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(out.frame["status"], "completed");
        assert_eq!(
            engine.checks.load(Ordering::SeqCst),
            2,
            "both admission and pre-dispatch checks must run"
        );
        assert_eq!(
            sent.load(Ordering::SeqCst),
            0,
            "lost ownership before dispatch must send nothing to TabPort"
        );
        assert_eq!(replies[0]["error"]["code"], "permission_denied");
        assert_eq!(replies[0]["error"]["detail"], "clipboard_paste_blocked");
        assert_eq!(replies[0]["error"]["nothingSent"], true);
    }
}
