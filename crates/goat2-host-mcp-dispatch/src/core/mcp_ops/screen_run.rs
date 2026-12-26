//! Screen runs owned by a thread, screen thumbnails, images and provider redaction.

use super::*;

/// Availability entry for a screen surface turned off by its built-in skill.
fn skill_disabled_availability(kind: &str, skill: &str) -> serde_json::Value {
    json!({
        "kind": kind,
        "available": false,
        "reason": "no_host",
        "code": "skill_disabled",
        "nextStep": format!("Turn the {skill} skill back on in Settings > Skills."),
    })
}

impl McpSurface {
    pub(super) async fn screen_run_owned(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        let guard = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(error) => return *error,
        };
        // The Pool's main bot: the cell runs under the absolute end of the brain permit its fence
        // confirmed, so no input of it is sent after another machine may hold the brain, however
        // long the cell waits to start (GOAT2_POOL=1).
        let brain_deadline = if caller.kind == ThreadKind::Bot {
            match crate::bot::pool_brain::output_permit(self, &caller.thread_id) {
                Ok(permit) => permit.map(|p| (p.until, p.until_wall_ms)),
                Err(why) => {
                    return err(
                        ErrorCode::FailedPrecondition,
                        "brain_fenced",
                        why.to_string(),
                    );
                }
            }
        } else {
            None
        };
        if !screen_capable {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "screen_engine_not_ready",
                "This engine cannot run screen cells yet.",
                false,
            );
        }
        // The screen-code built-in skill turned off in Settings refuses screen cells live.
        if self
            .settings_store()
            .get()
            .disabled_built_in_skills
            .iter()
            .any(|s| s == "screen-code")
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "skill_disabled",
                "Screen cells are off: the screen-code built-in skill is turned off in Settings. Turn it back on in Settings > Skills.",
                false,
            );
        }
        // Invocation tokens require the separate binding/validation implementation. Never
        // treat a syntactically valid but unvalidated token as authority for a cell.
        if args.invocation_token.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "screen_invocation_token_unvalidated",
                "Screen invocation tokens cannot be validated by this host yet.",
            );
        }
        let Some(runtime) = self.runtime_of(&caller.thread_id) else {
            return err(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "The run has ended.",
            );
        };
        if runtime.stopping {
            return err(
                ErrorCode::FailedPrecondition,
                "screen_stopped",
                "The run is stopping.",
            );
        }
        if self.is_computer_use_emergency_stopped() {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "computer_use_emergency_stopped",
                "Computer use is halted by an emergency stop; resume computer use explicitly before running screen automation.",
                false,
            );
        }
        // Some engines allow MCP calls before start_turn answers. The run id is a stable,
        // host-issued fallback until the native turn id becomes available; it is never supplied
        // by the caller and does not grant authority.
        let turn_id = runtime
            .screen_turn_id
            .clone()
            .unwrap_or_else(|| caller.run_id.to_string());
        let ticket = match self
            .screen_state()
            .supervisor()
            .admit(caller.thread_id.as_str())
        {
            Ok(ticket) => ticket,
            Err(error) => {
                return err(
                    ErrorCode::FailedPrecondition,
                    "screen_pending_limit",
                    error.to_string(),
                );
            }
        };
        // Run termination marks stopping before signalling cancellation. If that signal
        // preceded admission, do not start a ticket that missed it while holding the fence.
        if self
            .runtime_of(&caller.thread_id)
            .is_some_and(|rt| rt.stopping)
        {
            return err(
                ErrorCode::FailedPrecondition,
                "screen_stopped",
                "The run is stopping.",
            );
        }
        if self.is_computer_use_emergency_stopped() {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "computer_use_emergency_stopped",
                "Computer use is halted by an emergency stop; resume computer use explicitly before running screen automation.",
                false,
            );
        }
        let landed_calls = ticket.landed_calls();
        let held_images = ticket.images();
        let record_attached = ticket.attached_recorder();
        let take_long_reads = ticket.long_reads();
        let cell_actions = ticket.actions();
        let cell_id = new_id("cell");
        let safe_title = args.title.as_deref().and_then(|raw| {
            let scrubbed = McpHost::redact_text(self, raw);
            if scrubbed != raw {
                return None;
            }
            goat2_contracts::validate_safe_cell_title_str(Some(raw))
        });
        let started = std::time::Instant::now();
        let started_at = crate::util::now_rfc3339();
        let wall = args
            .limits
            .as_ref()
            .and_then(|l| l.cell_wall_ms)
            .unwrap_or(goat2_contracts::SCREEN_CELL_WALL_MS);
        let limits =
            serde_json::to_value(args.limits.unwrap_or_default()).expect("screen limits serialize");
        crate::bot::capabilities::install_vault_policy(self);
        crate::chrome_authorizer::install(&self.0);
        self.install_screen_surface_policy();
        if let Some(secrets) = self.secret_requests() {
            self.screen_state()
                .supervisor()
                .set_secret_requests(secrets.clone());
        }
        let home = crate::screen::upload_guard::resolve_host_home(
            self.options().skills_home_dir.as_deref(),
        );
        let data_dir = &self.options().data_dir;
        let upload_card = self
            .store()
            .card(&caller.thread_id)
            .filter(|card| card.workspace.is_some() || card.kind == ThreadKind::User);
        let workspace_cwd = match &upload_card {
            Some(card) => crate::worktree::wiring::resolve_thread_cwd(card).await.ok(),
            None => None,
        };
        let thread_scratch = upload_card.as_ref().and_then(|card| {
            crate::core::actor::resolve_thread_scratch_dir(
                card.workspace.as_ref(),
                workspace_cwd.as_deref().unwrap_or(""),
                home.as_deref(),
                data_dir,
            )
        });
        let upload_roots = crate::screen::upload_guard::resolve_for_thread(
            caller.thread_id.as_str(),
            workspace_cwd.as_deref(),
            thread_scratch.as_deref(),
            home.as_deref(),
            data_dir,
        );
        let engine_mark = self.screen_state().engine_router().choice_mark();
        let supervisor = self.screen_state().supervisor();
        // Write authority is narrower than upload access. A downloads bucket is never a save root.
        let allowed = self.may_read_saved_files(&caller.thread_id);
        let outcome = crate::screen::screenshot_save::scope(
            allowed
                .then_some(workspace_cwd.as_deref())
                .flatten()
                .map(std::path::Path::new),
            allowed.then_some(thread_scratch.as_deref()).flatten(),
            &upload_roots,
            crate::screen::claim_run::scope(
                caller.run_id.as_str(),
                supervisor.run(
                    ticket,
                    crate::screen::child::CellRequest {
                        run_id: caller.run_id.as_str(),
                        turn_id: &turn_id,
                        cell_id: &cell_id,
                        code: &args.code,
                        reset: args.reset.unwrap_or(false),
                        limits,
                        wall_ms: u64::from(wall),
                        mode: crate::screen::goat_port::CellMode::Screen,
                        code_ctx: None,
                        binding_hints: &runtime.screen_binding_hints,
                        upload_roots: &upload_roots,
                        brain_deadline,
                    },
                ),
            ),
        )
        .await;
        // The engine behind the cell's last tab call, named after this machine.
        let engine_choice = self
            .screen_state()
            .engine_router()
            .choice_since(&caller.thread_id, engine_mark)
            .map(|mut choice| {
                if let Some(machine) = crate::api::WsHost::this_machine(&self.0) {
                    choice.device = machine.name;
                }
                choice
            });
        let mut timing = crate::screen::lanes::CellTiming::default();
        let (mut frame, waited, reset) = match outcome {
            Ok(result) => {
                timing = result.timing;
                (result.frame, result.waited, result.context_reset)
            }
            Err(error) => {
                let (status, code, message) = if !landed_calls.lock().unwrap().is_empty() {
                    (
                        "failed",
                        "unknown_outcome",
                        "The screen call may have landed; inspect the target before retrying.",
                    )
                } else {
                    match error {
                        crate::screen::supervisor::SupervisorError::Stopped => {
                            ("stopped", "stopped", "Screen cell stopped.")
                        }
                        crate::screen::supervisor::SupervisorError::EmergencyStopped => (
                            "stopped",
                            "computer_use_emergency_stopped",
                            "Computer use is halted by an emergency stop; resume computer use explicitly before running screen automation.",
                        ),
                        crate::screen::supervisor::SupervisorError::Child(
                            crate::screen::child::ChildError::Deadline,
                        ) => ("deadline", "deadline", "Screen cell deadline exceeded."),
                        crate::screen::supervisor::SupervisorError::PendingLimit => (
                            "failed",
                            "pending_limit",
                            "A screen cell is already pending.",
                        ),
                        crate::screen::supervisor::SupervisorError::ScreenBusy => {
                            timing.slot_ms =
                                started.elapsed().as_millis().min(u64::MAX as u128) as u64;
                            (
                                "failed",
                                "screen_busy",
                                "This computer is running as many screen cells as it can; nothing ran.",
                            )
                        }
                        _ => (
                            "failed",
                            "runtime_unavailable",
                            "The screen cell runtime is unavailable.",
                        ),
                    }
                };
                let mut err_frame = json!({"code": code, "message": message});
                if code == "computer_use_emergency_stopped" {
                    err_frame["nextStep"] =
                        json!("Resume computer use explicitly before running screen automation.");
                }
                if code == "screen_busy" {
                    err_frame["nextStep"] = json!(
                        "Run the cell again shortly; other cells end within their own limits."
                    );
                    err_frame["nothingSent"] = json!(true);
                }
                (
                    json!({"status": status, "error": err_frame, "console": []}),
                    false,
                    false,
                )
            }
        };
        let status = match frame["status"].as_str() {
            Some("completed") => goat2_contracts::ScreenRunStatus::Completed,
            Some("stopped") => goat2_contracts::ScreenRunStatus::Stopped,
            Some("deadline") => goat2_contracts::ScreenRunStatus::Deadline,
            Some("resource_exhausted" | "output_limit") => {
                goat2_contracts::ScreenRunStatus::ResourceExhausted
            }
            _ => goat2_contracts::ScreenRunStatus::Failed,
        };
        let shortened = long_output::fit_screen_frame(
            &mut frame,
            take_long_reads(),
            &|text| McpHost::redact_text(self, text),
            &|text| McpHost::save_long_output(self, &caller.thread_id, text),
        );
        // What the agent now reads is the base of the next desktop diff; a cell that failed shows
        // nothing.
        if status == goat2_contracts::ScreenRunStatus::Completed
            && let (Some(engine), Some(shown)) = (&self.options().app_engine, frame.get("value"))
        {
            // Missing it only costs the next read its short form, so a busy engine is not waited for.
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                engine.note_cell_shown(&caller.thread_id, shown),
            )
            .await;
        }
        let possibly_landed: Vec<_> = landed_calls.lock().unwrap().iter().copied().collect();
        // Named (returned or emitted) screenshots reach the model, else a completed cell's latest
        // (screen::cell_images); the rest are dropped here and never stored.
        let (held, fill) = (
            std::mem::take(&mut *held_images.lock().unwrap()),
            cell_actions.lock().unwrap().secret_fill,
        );
        let image_report = crate::screen::cell_images::select_attached_images(
            &status,
            frame.get("value"),
            frame.get("emittedImageRefs"),
            held,
            fill,
        );
        let dropped_note = image_report.dropped_note();
        let dropped_count = image_report.dropped_count;
        let dropped_image_refs = image_report.dropped_image_refs;
        let images = image_report.images;
        record_attached(&images);
        let thumbnails = keep_screen_thumbnails(
            self.files_state().assets(),
            &caller.thread_id,
            &cell_id,
            &images,
        );
        let completed_at = crate::util::now_rfc3339();
        let (action_kind, action_count, steps, raw_targets, calls) = {
            let actions = cell_actions.lock().unwrap();
            let kind = match actions.kind() {
                goat2_contracts::ScreenCellActionKind::Observe if !possibly_landed.is_empty() => {
                    goat2_contracts::ScreenCellActionKind::Input
                }
                kind => kind,
            };
            (
                kind,
                actions.action_count,
                actions.steps.clone(),
                actions.targets.clone(),
                actions.calls.clone(),
            )
        };
        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        // Whatever is left belongs to finishing, so the parts add up to the whole.
        timing.finish_ms = duration_ms
            .saturating_sub(timing.slot_ms)
            .saturating_sub(timing.start_ms)
            .saturating_sub(timing.lane_ms)
            .saturating_sub(timing.run_ms);
        let error_code = if status != goat2_contracts::ScreenRunStatus::Completed {
            let code = match status {
                goat2_contracts::ScreenRunStatus::Stopped => {
                    if frame["error"]["code"].as_str() == Some("computer_use_emergency_stopped") {
                        "computer_use_emergency_stopped"
                    } else {
                        "stopped"
                    }
                }
                goat2_contracts::ScreenRunStatus::Deadline => "deadline",
                goat2_contracts::ScreenRunStatus::ResourceExhausted => "resource_exhausted",
                _ => frame["error"]["code"]
                    .as_str()
                    .unwrap_or("downstream_failure"),
            };
            Some(code.to_owned())
        } else {
            None
        };
        let status_str = match status {
            goat2_contracts::ScreenRunStatus::Completed => "completed",
            goat2_contracts::ScreenRunStatus::Stopped => "stopped",
            goat2_contracts::ScreenRunStatus::Deadline => "deadline",
            goat2_contracts::ScreenRunStatus::ResourceExhausted => "resource_exhausted",
            goat2_contracts::ScreenRunStatus::Failed
            | goat2_contracts::ScreenRunStatus::Unknown(_) => "failed",
        };
        let action_str = match action_kind {
            goat2_contracts::ScreenCellActionKind::Observe => "observe",
            goat2_contracts::ScreenCellActionKind::Open => "open",
            goat2_contracts::ScreenCellActionKind::Launch => "launch",
            goat2_contracts::ScreenCellActionKind::Input => "input",
            goat2_contracts::ScreenCellActionKind::Mixed
            | goat2_contracts::ScreenCellActionKind::Unknown(_) => "mixed",
        };
        let mut scrubbed_targets =
            crate::screen::supervisor::scrub_screen_targets(raw_targets, |s| {
                McpHost::redact_text(self, s)
            });
        crate::cua::desktop_apps::enrich_screen_target_app_icons(
            &mut scrubbed_targets,
            self.files_state().assets(),
            self.options().skills_home_dir.as_deref(),
        );
        let calls =
            crate::screen::supervisor::scrub_screen_calls(calls, |s| McpHost::redact_text(self, s));
        let screen_run_meta =
            goat2_contracts::sanitize_screen_run_meta(&goat2_contracts::ScreenRunMeta {
                cell_id: Some(cell_id.clone()),
                title: safe_title,
                status: Some(status_str.to_owned()),
                action: Some(action_str.to_owned()),
                action_count: (action_count > 0).then(|| serde_json::Number::from(action_count)),
                duration_ms: Some(serde_json::Number::from(duration_ms)),
                waited_ms: (timing.waited_ms() > 0)
                    .then(|| serde_json::Number::from(timing.waited_ms())),
                steps: (!steps.is_empty()).then_some(steps),
                calls: (!calls.is_empty()).then_some(calls),
                targets: (!scrubbed_targets.is_empty()).then_some(scrubbed_targets),
                error_code: error_code.clone(),
                extra: std::collections::BTreeMap::new(),
            });
        if let Some(ref meta) = screen_run_meta {
            self.mcp_state().cell_recovery().record_completed_screen(
                &caller.thread_id,
                &caller.run_id,
                meta.clone(),
            );
            let private_surface_hit = matches!(
                meta.error_code.as_deref(),
                Some(
                    "private_mode"
                        | "privateMode"
                        | "secure_input_active"
                        | "excluded_surface"
                        | "screen_capture_disabled"
                        | "secret_fill_blocked"
                )
            );
            let recorder = crate::screen::proof_recorder::shared_proof_recorder_for_data_dir(
                &self.options().data_dir,
            );
            recorder.record_screen_run(crate::screen::proof_recorder::RecordScreenRunProof {
                thread_id: caller.thread_id.as_str(),
                cell_id: &cell_id,
                title: meta.title.as_deref(),
                status: &status,
                total_duration_ms: duration_ms,
                calls: meta.calls.as_deref().unwrap_or(&[]),
                targets: meta.targets.as_deref().unwrap_or(&[]),
                images: &images,
                secret_fill: fill,
                private_surface_hit,
            });
        }
        let item = goat2_contracts::TurnItem {
            id: ItemId::from(cell_id.as_str()),
            thread_id: caller.thread_id.clone(),
            run_id: Some(caller.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: runtime.screen_turn_id,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: Some(started_at),
            completed_at: Some(completed_at.clone()),
            updated_at: completed_at,
            body: goat2_contracts::TurnItemBody::ScreenCell {
                cell_status: status.clone(),
                // From the calls the cell made (v1 ScreenCellRow verbs): an effect the label
                // cannot name still never reads as observe-only.
                action: action_kind,
                engine: engine_choice.as_ref().map(|choice| choice.engine.clone()),
                engine_choice: engine_choice.clone(),
                duration_ms,
                images: thumbnails,
            },
        };
        // Run end cannot pass this fence until the cell's row is persisted.
        let _guard = guard;
        if let Err(error) = self.append(
            &caller.thread_id,
            vec![LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: caller.run_id.clone(),
                    item,
                    engine_locator: None,
                    blob: None,
                    full_item: None,
                },
            ))],
        ) {
            return internal(error);
        }
        let mut truncated = Vec::new();
        if frame["valueTruncated"] == true {
            truncated.push("value");
        }
        if frame["consoleTruncated"] == true {
            truncated.push("console");
        }
        if reset {
            truncated.push("context_reset");
        }
        // Tabs are ready when a desktop adapter is attached to the relay OR the headless
        // browser fallback is ready (S2-16).
        let settings = self.settings_store().get();
        let off = disabled_screen_surfaces(&settings);
        let tab_availability = if self.is_computer_use_emergency_stopped() {
            json!({
                "kind": "tab",
                "available": false,
                "reason": "paused",
                "code": "computer_use_emergency_stopped",
                "nextStep": "Resume computer use explicitly before using browser automation.",
            })
        } else if off.tab {
            skill_disabled_availability("tab", "browser")
        } else if !settings.enable_agent_browser_access {
            json!({"kind": "tab", "available": false, "reason": "no_host", "code": "browser_disabled",
                "nextStep": "A person turns Agent browser access back on in this computer's Settings."})
        } else {
            self.screen_state().tab_port().availability_json()
        };
        let mut availability = vec![tab_availability];
        if self.options().app_engine.is_some() && off.app {
            availability.push(skill_disabled_availability("app", "computer-use"));
        } else if self.options().app_engine.is_some() {
            // The cell has finished: report availability without waiting on a permission check
            // that has not answered (it reads as pending, never as granted).
            let app_diag = self.screen_app_snapshot(&caller.thread_id).await;
            let mut app_availability = json!({"kind": "app", "available": app_diag.available});
            if !app_diag.available {
                use crate::screen::app_port::AppAvailabilityReason as R;
                let reason = match app_diag.reason {
                    R::PausedByHumanInput | R::EmergencyStopped => "paused",
                    R::DisabledInSettings => "no_host",
                    R::HelperUnreachable | R::PermissionMissing | R::IdentityUnverified => {
                        "helper_unavailable"
                    }
                    R::DriverUnavailable | R::DriverStopUnconfirmed | R::Ready => {
                        "helper_unavailable"
                    }
                };
                app_availability["reason"] = json!(reason);
                // #4147: the coarse v1 reason cannot tell a disabled setting from a missing
                // driver, a missing OS permission or a session without a display; the exact code
                // and its platform-specific next step can.
                app_availability["code"] = json!(app_diag.code);
                if let Some(next_step) = app_diag.next_step.as_deref() {
                    app_availability["nextStep"] = json!(next_step);
                }
            }
            availability.push(app_availability);
        }
        if self.options().phone_engine.is_some() && off.phone {
            availability.push(skill_disabled_availability("phone", "phone-use"));
        } else if let Some(phone_engine) = self.options().phone_engine.as_ref() {
            let phone_availability = match phone_engine.readiness(&caller.thread_id).await {
                crate::screen::phone_port::PhoneReadiness::Ready => {
                    json!({"kind": "phone", "available": true})
                }
                crate::screen::phone_port::PhoneReadiness::NotReady { code, .. } => {
                    json!({"kind": "phone", "available": false, "reason": code})
                }
            };
            availability.push(phone_availability);
        }
        let mut value = json!({"runId":caller.run_id, "turnId":turn_id, "cellId":cell_id,
            "status":status, "console":frame["console"], "availability":availability, "possiblyLandedCallIds":possibly_landed});
        value["timing"] = json!({
            "slotMs": timing.slot_ms,
            "startMs": timing.start_ms,
            "laneMs": timing.lane_ms,
            "runMs": timing.run_ms,
            "finishMs": timing.finish_ms,
        });
        if let Some(result) = frame.get("value") {
            value["value"] = result.clone();
        }
        if let Some(choice) = &engine_choice {
            value["engine"] = json!(choice);
        }
        if !shortened.is_empty() {
            truncated.push("text");
            value["shortened"] = json!(shortened);
        }
        if !truncated.is_empty() {
            value["truncated"] = json!(truncated);
        }
        if let Some(partial) = frame
            .get("partial")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            value["partial"] = partial.clone();
        }
        if let Some(journal) = frame
            .get("journal")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            value["journal"] = journal.clone();
        }
        if frame.get("journalTruncated") == Some(&serde_json::Value::Bool(true)) {
            value["journalTruncated"] = json!(true);
        }
        let host_errors_may_have_landed =
            frame.get("hostErrorsMayHaveLanded") == Some(&serde_json::Value::Bool(true));
        let error_possible_commit = frame
            .get("error")
            .and_then(|e| e.get("safety"))
            .and_then(|s| s.get("possibleCommit"))
            == Some(&serde_json::Value::Bool(true));
        let possible_commit =
            !possibly_landed.is_empty() || host_errors_may_have_landed || error_possible_commit;
        if let Some(safety) = frame.get("safety").filter(|s| s.is_object()) {
            let mut safety_obj = safety.clone();
            if possible_commit {
                safety_obj["possibleCommit"] = json!(true);
            }
            value["safety"] = safety_obj;
        } else if possible_commit {
            value["safety"] = json!({"possibleCommit": true});
        }
        if let Some(opened) = frame.get("windowsOpened").filter(|v| v.is_array()) {
            value["windowsOpened"] = opened.clone();
        }
        if frame.get("windowsOpenedTruncated") == Some(&serde_json::Value::Bool(true)) {
            value["windowsOpenedTruncated"] = json!(true);
        }
        if frame.get("windowsOpenedUnverified") == Some(&serde_json::Value::Bool(true)) {
            value["windowsOpenedUnverified"] = json!(true);
        }
        if !images.is_empty() {
            let meta: Vec<serde_json::Value> = images
                .iter()
                .map(|img| {
                    let mut entry = json!({
                        "imageRef": img.image_ref,
                        "mimeType": img.mime_type,
                        "byteLen": img.bytes.len(),
                    });
                    if let Some((w, h)) = image_size(img.mime_type, &img.bytes) {
                        entry["width"] = json!(w.get());
                        entry["height"] = json!(h.get());
                    }
                    entry
                })
                .collect();
            value["imageMetadata"] = json!(meta);
        }
        if dropped_count > 0 {
            value["screenshotsDropped"] = json!(dropped_count);
            value["droppedImageRefs"] = json!(dropped_image_refs);
            if let Some(note) = dropped_note {
                value["screenshotHint"] = json!(note);
            }
        }
        if let Some(host_errors) = frame
            .get("hostErrors")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            value["hostErrors"] = host_errors.clone();
        }
        if frame.get("hostErrorsTruncated") == Some(&serde_json::Value::Bool(true)) {
            value["hostErrorsTruncated"] = json!(true);
        }
        if host_errors_may_have_landed {
            value["hostErrorsMayHaveLanded"] = json!(true);
        }
        if let Some(unawaited) = frame
            .get("unawaitedCallIds")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            value["unawaitedCallIds"] = unawaited.clone();
        }
        if frame.get("poisoned") == Some(&serde_json::Value::Bool(true)) {
            value["poisoned"] = json!(true);
        }
        if let Some(ref code) = error_code {
            let mut err_obj = frame
                .get("error")
                .and_then(serde_json::Value::as_object)
                .cloned()
                .unwrap_or_default();
            let effect_started = err_obj
                .get("effectStarted")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
                || !possibly_landed.is_empty()
                || host_errors_may_have_landed;
            const GENERIC_NEXT_STEP: &str = "Inspect the cell and retry if appropriate.";
            let existing_next = err_obj
                .get("nextStep")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned);
            let next_step = if (!possibly_landed.is_empty() || host_errors_may_have_landed)
                && (existing_next.is_none() || existing_next.as_deref() == Some(GENERIC_NEXT_STEP))
            {
                "An earlier call may have landed; observe the target before retrying.".to_owned()
            } else {
                existing_next.unwrap_or_else(|| GENERIC_NEXT_STEP.to_owned())
            };
            err_obj.insert("code".into(), json!(code));
            if !err_obj.contains_key("message") && !frame["error"]["message"].is_null() {
                err_obj.insert("message".into(), frame["error"]["message"].clone());
            }
            err_obj.insert("effectStarted".into(), json!(effect_started));
            err_obj.insert("nextStep".into(), json!(next_step));
            err_obj.insert("cellId".into(), json!(cell_id));
            if !possibly_landed.is_empty() || host_errors_may_have_landed {
                err_obj.insert("nothingSent".into(), json!(false));
                let mut safety = err_obj
                    .get("safety")
                    .and_then(serde_json::Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                safety.insert("possibleCommit".into(), json!(true));
                err_obj.insert("safety".into(), serde_json::Value::Object(safety));
            }
            value["error"] = serde_json::Value::Object(err_obj);
        }
        if let Some(ref meta) = screen_run_meta {
            value["screenRun"] = json!(meta);
        }
        // G36 (owner order; envelope agreed with P3-U): an app call refused because computer-use
        // permission waits for the person answers needs_human with the engine's needs-you request,
        // so the agent ends its turn instead of retrying. Only for a cell that did not complete and
        // where no call may have landed: needs_human carries no cell result, so a cell with a
        // possible effect, or one that caught the refusal and finished, keeps its result and names
        // the request there.
        if cell_actions.lock().unwrap().permission_pending {
            // The attempt the engine has open now (a re-ask in the same run opens <base>_<n>,
            // G36 review P2), else the run's base id.
            let request = self
                .store()
                .fold(&caller.thread_id)
                .and_then(|fold| {
                    crate::cua::desk::open_permission_request(
                        fold.open_requests.iter().map(|r| &r.request_id),
                        &caller.thread_id,
                        &caller.run_id,
                    )
                })
                .unwrap_or_else(|| {
                    crate::cua::desk::permission_request_id(&caller.thread_id, &caller.run_id)
                });
            if possibly_landed.is_empty() && status != goat2_contracts::ScreenRunStatus::Completed {
                return SurfaceResult::NeedsHuman {
                    handoff: crate::api::Handoff {
                        handoff_id: request.to_string(),
                        approval: None,
                        kind: "approval".to_owned(),
                        title: PERMISSION_PENDING_TITLE.to_owned(),
                        state: "pending".to_owned(),
                        expires_at: None,
                        target_path: "screen.run".to_owned(),
                    },
                    // v1's request tool: call again after the approval (ComputerUseRequests.ts:453-458).
                    next: Some(crate::api::NextCall {
                        after: "approval".to_owned(),
                        path: "screen.run".to_owned(),
                        args: None,
                    }),
                    cell_abort: None,
                };
            }
            value["permissionRequestId"] = json!(request.to_string());
        }
        SurfaceResult::Ok {
            value,
            meta: waited.then(|| json!({"waitedReason":"Waiting for screen cell capacity."})),
            images,
        }
    }
}

/// The needs_human title for G36: the engine's static message and next step, kept for engines
/// that ignore the status.
pub(super) const PERMISSION_PENDING_TITLE: &str = "Computer use is waiting for the person to allow it in System Settings. GOAT asked the person to allow computer use; end your turn and call again after they do.";

/// Keeps up to [goat2_contracts::SCREEN_CELL_MAX_IMAGES] of the screenshots a completed cell
/// returned as the row's thumbnails (decision 2026-11-30: the ScreenCell row holds image refs only;
/// the bytes go to the thread's asset store, never the log). Only images the engine already
/// redacted at capture reach here (AppImage obligations: P3-V masking, none while secure input is
/// focused), and only those the cell returned, so nothing is kept that the model did not see. An
/// image whose size cannot be read, or that the store refuses, is left out; the cell's result is
/// unaffected.
pub(super) fn keep_screen_thumbnails(
    assets: &crate::assets::AssetService,
    thread_id: &ThreadId,
    cell_id: &str,
    images: &[crate::screen::app_port::AppImage],
) -> Vec<goat2_contracts::ScreenCellImageRef> {
    let mut kept = Vec::new();
    for (index, image) in images.iter().enumerate() {
        if kept.len() == goat2_contracts::SCREEN_CELL_MAX_IMAGES {
            break;
        }
        let mime_type = match image.mime_type {
            "image/png" => goat2_contracts::ScreenCellImageMime::Png,
            "image/jpeg" => goat2_contracts::ScreenCellImageMime::Jpeg,
            _ => continue,
        };
        let Some((width, height)) = image_size(image.mime_type, &image.bytes) else {
            continue;
        };
        let attachment_id = format!("{cell_id}.{index}");
        if !goat2_contracts::is_valid_screen_cell_attachment_id(&attachment_id) {
            continue;
        }
        if assets
            .put_thread_blob(thread_id, &attachment_id, image.mime_type, &image.bytes)
            .is_err()
        {
            continue;
        }
        kept.push(goat2_contracts::ScreenCellImageRef {
            attachment_id,
            mime_type,
            width,
            height,
            byte_len: image.bytes.len() as u64,
        });
    }
    kept
}

/// Pixel size from a PNG IHDR or a JPEG start-of-frame header; None when neither reads.
pub(super) fn image_size(
    mime: &str,
    bytes: &[u8],
) -> Option<(std::num::NonZeroU32, std::num::NonZeroU32)> {
    let be16 = |at: usize| -> Option<u32> {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let (width, height) = match mime {
        "image/png" => {
            if bytes.get(..8)? != [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
                || bytes.get(12..16)? != b"IHDR"
            {
                return None;
            }
            let be32 = |at: usize| -> Option<u32> {
                Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
            };
            (be32(16)?, be32(20)?)
        }
        "image/jpeg" => {
            if bytes.get(..2)? != [0xFF, 0xD8] {
                return None;
            }
            let mut at = 2;
            loop {
                if *bytes.get(at)? != 0xFF {
                    return None;
                }
                let marker = *bytes.get(at + 1)?;
                if marker == 0xFF {
                    at += 1;
                    continue;
                }
                if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
                    at += 2;
                    continue;
                }
                let length = be16(at + 2)? as usize;
                // Start of frame: every SOFn except DHT (C4), JPG (C8) and DAC (CC).
                if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                    break (be16(at + 7)?, be16(at + 5)?);
                }
                if marker == 0xDA || length < 2 {
                    return None;
                }
                at += 2 + length;
            }
        }
        _ => return None,
    };
    Some((
        std::num::NonZeroU32::new(width)?,
        std::num::NonZeroU32::new(height)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn keep_screen_thumbnails_persists_real_image_extensions() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
        let thread_id = ThreadId::new("thr-screen-thumb-ext");
        let engine: goat2_contracts::EngineConfig = serde_json::from_value(json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        }))
        .unwrap();
        store
            .create(
                &thread_id,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: goat2_contracts::ThreadKind::User,
                    title: "thumb".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();

        let threads_dir = dir.path().join("threads");
        let assets =
            crate::assets::AssetService::new(threads_dir.clone(), store, Some(dir.path().into()));
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&32u32.to_be_bytes());
        png.extend_from_slice(&24u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        let jpeg = vec![
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x18, 0x00, 0x20, 0x03, 0x01, 0x11,
            0x00, 0xFF, 0xD9,
        ];
        let images = vec![
            crate::screen::app_port::AppImage {
                image_ref: "img-0".into(),
                mime_type: "image/png",
                bytes: png,
            },
            crate::screen::app_port::AppImage {
                image_ref: "img-1".into(),
                mime_type: "image/jpeg",
                bytes: jpeg,
            },
        ];
        let kept = keep_screen_thumbnails(&assets, &thread_id, "cell_abc", &images);
        assert_eq!(kept.len(), 2);
        let blobs_dir = threads_dir.join(thread_id.as_str()).join("blobs");
        let mut names: Vec<String> = std::fs::read_dir(&blobs_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.iter().any(|n| n.ends_with(".png")), "{names:?}");
        assert!(names.iter().any(|n| n.ends_with(".jpg")), "{names:?}");
        assert!(names.iter().all(|n| !n.ends_with(".txt")), "{names:?}");
    }
}
