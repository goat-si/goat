//! The per-cell frame loop: the cell's borrowed inputs, its mutable state and frame dispatch.
use super::*;
use crate::screen;

/// What the cell loop does after one event.
pub(super) enum Flow {
    /// Keep reading frames.
    Continue,
    /// The cell ended with this output.
    Finish(ChildRunOutput),
}

/// The cell's inputs, borrowed for the whole run.
#[derive(Clone, Copy)]
pub(super) struct CellEnv<'a> {
    pub(super) thread: &'a str,
    pub(super) run_id: &'a str,
    pub(super) turn_id: &'a str,
    pub(super) cell_id: &'a str,
    pub(super) mode: screen::goat_port::CellMode,
    pub(super) code_ctx: &'a Option<screen::goat_port::CodeCellRunContext>,
    pub(super) engine: &'a Option<Arc<dyn screen::app_port::AppEngine>>,
    pub(super) tab_port: &'a Option<Arc<dyn screen::relay::TabPort>>,
    pub(super) cursor_phases: &'a Option<crate::cursor::ScreenCursorPhases>,
    pub(super) secret_requests: &'a Option<Arc<crate::secrets::SecretRequests>>,
    pub(super) secret_policy: SecretVaultPolicy,
    pub(super) vault_policy: &'a Option<screen::supervisor::VaultPolicy>,
    pub(super) emergency_stop: &'a Option<EmergencyStopWatch>,
    pub(super) bindings: &'a Arc<std::sync::Mutex<Bindings>>,
    pub(super) landed: &'a Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
    pub(super) images: &'a Arc<std::sync::Mutex<Vec<screen::app_port::AppImage>>>,
    pub(super) actions: &'a Arc<std::sync::Mutex<screen::supervisor::CellActions>>,
    pub(super) binding_hints: &'a screen::ScreenBindingHints,
    pub(super) upload_roots: &'a [PathBuf],
    pub(super) site_notes: Option<&'a screen::site_notes::SiteNotesStore>,
    pub(super) browser_policy: &'a dyn screen::browser_policy::BrowserPolicySource,
    pub(super) phone_engine: &'a Option<Arc<dyn screen::phone_port::PhoneEngine>>,
    pub(super) lanes: Option<&'a screen::lanes::CellLanes>,
    pub(super) surface_policy: &'a Option<screen::supervisor::SurfacePolicy>,
    pub(super) code_limits: screen::goat_port::CodeCellLimits,
    pub(super) app_limits: screen::app_port::AppLimits,
    pub(super) read_sem: &'a Arc<Semaphore>,
    pub(super) deadline: tokio::time::Instant,
    pub(super) brain_deadline: Option<(std::time::Instant, u64)>,
}

impl CellEnv<'_> {
    /// Takes a surface for this cell's input, waiting a bounded time for another cell's.
    pub(super) async fn enter_lane(&self, surface: screen::lanes::Surface) -> bool {
        match self.lanes {
            Some(lanes) => lanes.enter(surface, self.deadline).await,
            None => true,
        }
    }

    /// Past the Pool brain permit (this machine paused or slept, or the cell started late).
    pub(super) fn brain_passed(&self) -> bool {
        self.brain_deadline.is_some_and(|(until, until_wall_ms)| {
            std::time::Instant::now() >= until
                || SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(u64::MAX, |d| d.as_millis().min(u64::MAX as u128) as u64)
                    >= until_wall_ms
        })
    }
}

/// One member of a grouped desktop batch, held until the whole group arrives.
pub(super) struct PendingBatchCall {
    pub(super) frame: Value,
    pub(super) method: screen::app_port::AppMethod,
    pub(super) started: std::time::Instant,
}

/// The cell's mutable loop state. Fields drop in declaration order, which keeps the drop order
/// the loop's locals had (last declared first).
pub(super) struct CellState<'a> {
    pub(super) cell_halted_by: Option<u64>,
    /// The halting call and the app target whose own fresh read may lift that halt: set only by
    /// a single app call. A halt from any other call (a batch, a phone) has no entry here, or a
    /// stale one whose call id no longer matches `cell_halted_by`, so nothing lifts it.
    pub(super) halt_lift: Option<(u64, String)>,
    pub(super) pending_batch_size: usize,
    pub(super) pending_batch: Vec<PendingBatchCall>,
    pub(super) windows_opened: OpenedWindowsTracker,
    pub(super) write_inflight: Option<InFlightWrite>,
    pub(super) write_queue: VecDeque<PendingWrite>,
    pub(super) read_set: JoinSet<GoatDone>,
    pub(super) read_buf: Vec<u8>,
    pub(super) input: &'a mut ChildInput,
    pub(super) output: &'a mut BufReader<ChildOutput>,
    pub(super) call_budget: CallBudget,
    pub(super) per_tool_counts: HashMap<String, u32>,
    pub(super) cell_task_count: u32,
    pub(super) next_step_index: u32,
    pub(super) notify_count: u32,
    pub(super) notify_bytes: usize,
    pub(super) notifications_truncated: bool,
    pub(super) last_call_id: u64,
    pub(super) readiness: Option<screen::app_port::AppReadiness>,
    pub(super) phone_readiness: Option<screen::phone_port::PhoneReadiness>,
}

impl CellState<'_> {
    /// Reads frames and finished `goat.*` calls until the cell ends.
    pub(super) async fn run(&mut self, env: &CellEnv<'_>) -> Result<ChildRunOutput, ChildError> {
        loop {
            enum Event {
                Frame(Result<Value, ChildError>),
                ReadDone(Result<GoatDone, tokio::task::JoinError>),
                WriteDone(Result<GoatDone, tokio::task::JoinError>),
            }

            let event = {
                let CellState {
                    output,
                    read_buf,
                    read_set,
                    write_inflight,
                    ..
                } = &mut *self;
                let output = &mut **output;
                tokio::select! {
                    frame = read_frame_cancel_safe(output, read_buf) => Event::Frame(frame),
                    Some(res) = read_set.join_next(), if !read_set.is_empty() => Event::ReadDone(res),
                    res = async { (&mut write_inflight.as_mut().unwrap().handle).await }, if write_inflight.is_some() => {
                        if let Some(mut w) = write_inflight.take()
                            && res.is_ok()
                        {
                            w.mark_settled();
                        }
                        Event::WriteDone(res)
                    }
                }
            };

            let flow = match event {
                Event::ReadDone(res) => match res {
                    Ok(done) => self.on_goat_done(env, done).await?,
                    Err(_) => return Err(ChildError::Protocol),
                },
                Event::WriteDone(res) => match res {
                    Ok(done) => self.on_goat_done(env, done).await?,
                    Err(_) => return Err(ChildError::Protocol),
                },
                Event::Frame(frame_res) => Box::pin(self.on_frame(env, frame_res?)).await?,
            };
            if let Flow::Finish(output) = flow {
                return Ok(output);
            }
        }
    }

    /// One frame from the child: its result, a notification or a call.
    async fn on_frame(&mut self, env: &CellEnv<'_>, mut frame: Value) -> Result<Flow, ChildError> {
        let CellEnv {
            run_id,
            turn_id,
            cell_id,
            mode,
            code_ctx,
            ..
        } = *env;
        let CellState {
            read_set,
            write_inflight,
            windows_opened,
            notify_count,
            notify_bytes,
            notifications_truncated,
            ..
        } = self;
        if frame["cellId"] != cell_id {
            read_set.abort_all();
            if let Some(w) = write_inflight.take() {
                w.handle.abort();
            }
            return Err(ChildError::Protocol);
        }
        match frame["t"].as_str() {
            Some("result") => {
                if *notifications_truncated {
                    frame["notificationsTruncated"] = json!(true);
                }
                read_set.abort_all();
                if let Some(w) = write_inflight.take() {
                    w.handle.abort();
                }
                let mut frame = frame;
                windows_opened.apply_to_frame(&mut frame);
                classify_script_error_frame(&mut frame);
                let poisoned = frame
                    .get("poisoned")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || matches!(
                        frame["status"].as_str(),
                        Some("deadline" | "stopped" | "aborted")
                    );
                Ok(Flow::Finish(ChildRunOutput {
                    frame,
                    needs_human: None,
                    unknown_outcome: None,
                    poisoned,
                }))
            }
            Some("notify") if frame["runId"] == run_id && frame["turnId"] == turn_id => {
                if mode == screen::goat_port::CellMode::Code
                    && let Some(ctx) = code_ctx.as_ref()
                {
                    let seq = frame["seq"].as_u64().ok_or(ChildError::Protocol)?;
                    if seq != u64::from(*notify_count) + 1 {
                        return Err(ChildError::Protocol);
                    }
                    *notify_count += 1;
                    let raw = frame["message"].as_str().ok_or(ChildError::Protocol)?;
                    let redacted = ctx.port.redact_text(raw);
                    let message = screen::journal::truncate_utf8_bytes(&redacted, 1024);
                    if redacted.len() > message.len() {
                        *notifications_truncated = true;
                    }
                    if *notify_count > 32 || message.len() > 16 * 1024usize - *notify_bytes {
                        *notifications_truncated = true;
                    } else if !message.is_empty() {
                        *notify_bytes += message.len();
                        ctx.port.notify(*notify_count, message).await;
                    }
                }
                Ok(Flow::Continue)
            }
            Some("call")
                if frame["callId"].as_u64().is_some()
                    && frame["runId"] == run_id
                    && frame["turnId"] == turn_id =>
            {
                self.on_call(env, frame).await
            }
            _ => {
                read_set.abort_all();
                if let Some(w) = write_inflight.take() {
                    w.handle.abort();
                }
                Err(ChildError::Protocol)
            }
        }
    }

    /// One call from the child: admission, then the host bridge, tab, phone or app route.
    async fn on_call(&mut self, env: &CellEnv<'_>, frame: Value) -> Result<Flow, ChildError> {
        let CellEnv {
            thread,
            run_id,
            cell_id,
            code_ctx,
            engine,
            cursor_phases,
            secret_policy,
            actions,
            ..
        } = *env;
        let CellState {
            input,
            read_set,
            write_inflight,
            last_call_id,
            call_budget,
            ..
        } = self;
        let input = &mut **input;
        let id = frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
        if id <= *last_call_id {
            read_set.abort_all();
            if let Some(w) = write_inflight.take() {
                w.handle.abort();
            }
            return Err(ChildError::Protocol);
        }
        *last_call_id = id;
        if !call_budget.admit() {
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"call_limit","message":"The screen cell call limit was reached.","effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }
        // Past the brain permit (this machine paused or slept, or the cell
        // started late): another machine may answer for the main bot now.
        if env.brain_passed() {
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"brain_fenced","message":"Not sent: this machine's Pool brain permit ran out.","effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }

        let method_name = frame["method"].as_str().unwrap_or_default();
        let call_started = std::time::Instant::now();
        if matches!(method_name, "goat.store" | "goat.load" | "goat.delete") {
            return self.on_kv_call(env, frame, id).await;
        }

        // Universal Code Mode (`goat.call`, `goat.describe`, `goat.task`).
        if let Some(parsed) = parse_goat_call(method_name, &frame) {
            return self.on_goat_call(env, parsed, id).await;
        }

        // Plan mode is strictly read-only: refuse all browser tab, cursor,
        // and desktop app calls from inside `code.run` (`goat_run`) or
        // `screen.run` before touching `tab_port`, `landed`, or `engine`.
        if cell_in_plan_mode(code_ctx.as_ref(), engine.as_deref(), thread).await {
            record_screen_call(
                actions,
                &frame,
                &json!({"error":{"code":"plan_mode_read_only","effectStarted":false}}),
                call_started,
            );
            send_frame(
                input,
                &json!({
                    "t": "reply",
                    "cellId": cell_id,
                    "callId": frame["callId"],
                    "error": {
                        "code": "plan_mode_read_only",
                        "message": format!(
                            "{method_name} is refused while this thread is in Plan mode (read-only)."
                        ),
                        "effectStarted": false,
                        "nothingSent": true
                    }
                }),
            )
            .await?;
            return Ok(Flow::Continue);
        }

        // Structural zero-vault enforcement for direct CLI REPL runs:
        // refuse every secret-vault/credential-autofill method at dispatch
        // regardless of global `secret_requests` state or JS obfuscation.
        if let SecretVaultPolicy::Disabled { next_step } = secret_policy
            && matches!(
                method_name,
                "tab_fill_secret"
                    | "tab_fill_login"
                    | "tab_fill_card"
                    | "tab_fill_one_time_code"
                    | "app_fill_secret"
                    | "app_fill_login"
                    | "phone_fill_secret"
                    | "phone_fill_login"
            )
        {
            let err_obj = json!({
                "code": "secret_vault_unavailable",
                "message": "Secret-vault and credential-autofill APIs are unavailable in direct CLI REPL sessions.",
                "effectStarted": false,
                "nothingSent": true,
                "nextStep": next_step,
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

        // Host-owned cursor state / native overlay toggle (`screen.cursor.*`).
        if matches!(method_name, "cursor_state" | "cursor_set_enabled") {
            let response = handle_cursor_call(
                method_name,
                &frame,
                run_id,
                engine.as_deref(),
                cursor_phases.as_ref(),
            )
            .await;
            let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
            reply
                .as_object_mut()
                .unwrap()
                .extend(response.as_object().cloned().unwrap_or_default());
            send_frame(input, &reply).await?;
            return Ok(Flow::Continue);
        }

        // Several held pictures on one sheet (`screen.contactSheet`): nothing is sent anywhere.
        if method_name == "contact_sheet" {
            let response = {
                let mut held = env.images.lock().unwrap_or_else(|e| e.into_inner());
                let args = frame.get("args").and_then(|a| a.get(0));
                screen::contact_sheet::call(args, &mut held, env.app_limits.image_bytes as usize)
            };
            let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
            if let (Some(reply), Some(response)) = (reply.as_object_mut(), response.as_object()) {
                reply.extend(response.clone());
            }
            send_frame(input, &reply).await?;
            return Ok(Flow::Continue);
        }

        // A screen surface whose built-in skill is turned off in Settings (browser, phone-use,
        // computer-use) refuses its calls before anything is sent; the other surfaces go on.
        if let Some(error) = disabled_surface_refusal(env, &frame, method_name) {
            record_screen_call(actions, &frame, &json!({"error": error}), call_started);
            send_frame(
                input,
                &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":error}),
            )
            .await?;
            return Ok(Flow::Continue);
        }

        // Tab calls go through the desktop relay; any other method on a tab
        // target is not connected yet (never the app engine's).
        let tab_target = screen::tabs::is_tab_target(&frame);
        // Input waits for its surface. A group of app calls does so once it is whole, and a halted
        // cell answers without it.
        if self.cell_halted_by.is_none()
            && let Some(surface) = screen::lanes::input_surface(method_name, tab_target, || {
                screen::tabs::named_tab(&frame, env.thread, env.bindings)
            })
            && (surface != screen::lanes::Surface::Desktop || extract_batch_meta(&frame).is_none())
            && !env.enter_lane(surface.clone()).await
        {
            let response = screen::lanes::busy_response(&surface);
            note_input(actions, method_name, tab_target);
            record_screen_call(actions, &frame, &response, call_started);
            let input = &mut *self.input;
            send_frame(
                input,
                &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":response["error"]}),
            )
            .await?;
            return Ok(Flow::Continue);
        }
        if let Some(method) = screen::tabs::TabMethod::route(method_name, tab_target) {
            return self.on_tab_call(env, frame, method, call_started).await;
        }
        if tab_target {
            record_screen_call(
                actions,
                &frame,
                &json!({"error":{"code":"unsupported","effectStarted":false}}),
                call_started,
            );
            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"unsupported","message":"This tab method is not connected yet; nothing was sent.","nextStep":"Use goto, back, forward, observe, logs or close on a tab for now.","effectStarted":false}})).await?;
            return Ok(Flow::Continue);
        }
        let phone = frame["method"]
            .as_str()
            .and_then(screen::phone_port::PhoneMethod::from_wire);
        if let Some(method) = phone {
            return self.on_phone_call(env, frame, method, call_started).await;
        }
        let app = frame["method"]
            .as_str()
            .and_then(screen::app_port::AppMethod::from_wire);
        if let (Some(method), Some(engine)) = (app, engine.as_ref()) {
            return self
                .on_app_call(env, frame, method, engine, call_started)
                .await;
        }
        let error = if app.is_some() {
            json!({"code":"computer_use_unavailable", "message":"Computer use is not available on this device yet", "effectStarted":false, "nextStep":"Computer use is not available on this device yet"})
        } else {
            json!({"code":"unavailable", "message":"screen targets are not connected yet", "effectStarted":false, "nextStep":"Connect a screen target."})
        };
        let response = json!({"error":error});
        send_frame(
            input,
            &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":error}),
        )
        .await?;
        record_screen_call(actions, &frame, &response, call_started);
        Ok(Flow::Continue)
    }
}

/// Counts an input that never reached its route, as the route would have.
fn note_input(
    actions: &std::sync::Mutex<screen::supervisor::CellActions>,
    method: &str,
    tab_target: bool,
) {
    let mut actions = actions.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(method) = screen::tabs::TabMethod::route(method, tab_target) {
        actions.note_tab(method);
    } else if let Some(method) = screen::phone_port::PhoneMethod::from_wire(method) {
        actions.note_phone(method);
    } else if let Some(method) = screen::app_port::AppMethod::from_wire(method) {
        actions.note_app(method);
    }
}

/// The structured refusal for a call on a screen surface whose built-in skill is turned off, or
/// `None` when the call goes on. Routes exactly as `on_call` does: a tab method or any call on
/// a tab target is the tab surface, then phone methods, then app methods.
fn disabled_surface_refusal(env: &CellEnv<'_>, frame: &Value, method: &str) -> Option<Value> {
    let policy = env.surface_policy.as_ref()?;
    let tab_target = screen::tabs::is_tab_target(frame);
    let (skill, surface) =
        if tab_target || screen::tabs::TabMethod::route(method, tab_target).is_some() {
            ("browser", "screen.tab() and screen.openTab() calls")
        } else if screen::phone_port::PhoneMethod::from_wire(method).is_some() {
            ("phone-use", "screen.phone() calls")
        } else if screen::app_port::AppMethod::from_wire(method).is_some() {
            ("computer-use", "screen.app() and desktop app calls")
        } else {
            return None;
        };
    let off = policy(env.thread);
    let disabled = match skill {
        "browser" => off.tab,
        "phone-use" => off.phone,
        _ => off.app,
    };
    disabled.then(|| {
        json!({
            "code": "skill_disabled",
            "skill": skill,
            "message": format!("{surface} are off: the {skill} built-in skill is turned off in Settings. Nothing was sent."),
            "effectStarted": false,
            "nothingSent": true,
            "nextStep": format!("Turn the {skill} skill back on in Settings > Skills, or use another screen surface."),
        })
    })
}
