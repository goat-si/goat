//! Atomic batch preflight for desktop input and browser-surface group checks.

use super::*;

impl CuaAppEngine {
    pub(super) async fn preflight_desktop_batch_calls(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<(u64, AppError)>> {
        if calls.len() < 2 {
            return None;
        }
        let earliest_deadline = calls
            .iter()
            .map(|(ctx, _, _)| ctx.deadline)
            .min()
            .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(5));
        let Ok(mut inner_guard) =
            tokio::time::timeout_at(earliest_deadline, self.inner.lock()).await
        else {
            return None;
        };
        let inner = &mut *inner_guard;
        #[cfg(target_os = "linux")]
        if let Some(error) = self.linux_display_refusal() {
            return Some(
                calls
                    .iter()
                    .map(|(ctx, _, _)| (ctx.call_id, error.clone()))
                    .collect(),
            );
        }

        let strict_guards = self.strict_input_guards();
        // First ensure each bound window exists and sync its `strict_input_guards` policy, then
        // inspect ALL browser-surface batch members atomically (`DF-410`, `DF-411`).
        let mut stripped_batch_args: Vec<(usize, &'static str, Map<String, Value>)> =
            Vec::with_capacity(calls.len());
        let empty_map = Map::new();
        for (idx, (ctx, method, raw_args)) in calls.iter().enumerate() {
            let tool_name = match method {
                AppMethod::InvokeMenu => "invoke_menu",
                AppMethod::SelectText => "select_text",
                AppMethod::SelectOption => "select_option",
                AppMethod::Hover => "move_cursor",
                other => match input_tool(*other) {
                    Some(t) => t,
                    None => continue,
                },
            };
            if let Ok(bound) = Self::bound_window(inner, ctx) {
                bound.apply_input_guard_policy(Some(strict_guards));
            }
            let mut args_map = raw_args
                .as_object()
                .cloned()
                .unwrap_or_else(|| empty_map.clone());
            args_map.remove("batch");
            args_map.remove("targetRef");
            stripped_batch_args.push((idx, tool_name, args_map));
        }
        {
            type BatchMemberRef<'a> = (
                usize,
                Option<&'a BoundWindow>,
                &'a str,
                &'a Map<String, Value>,
            );
            let batch_members: Vec<BatchMemberRef<'_>> = stripped_batch_args
                .iter()
                .map(|(idx, tool_name, args_map)| {
                    let bound = Self::bound_key(&calls[*idx].0).and_then(|k| inner.bound.get(&k));
                    (*idx, bound, *tool_name, args_map)
                })
                .collect();
            let resolve_batch =
                |idx: usize, el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                    let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                    let element = crate::cua::desktop::observations::ElementRef {
                        id: text("id"),
                        target_id: text("targetId"),
                        observation_id: text("observationId"),
                        surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                    };
                    if element.target_id != b.target_id || element.surface_generation != b.epoch {
                        return None;
                    }
                    inner
                        .observations
                        .get(&calls[idx].0.thread)?
                        .index
                        .resolve_element(&element)
                        .map(str::to_owned)
                };
            if let Some((idx, err)) = crate::cua::desktop::browser_surface::group_refusal_batch(
                &batch_members,
                &resolve_batch,
            ) {
                let halted = calls[idx].0.call_id;
                return Some(
                    calls
                        .iter()
                        .enumerate()
                        .map(|(i, (c, _, _))| {
                            if i == idx {
                                (c.call_id, err.clone())
                            } else {
                                let sib = fail(
                                    "not_run",
                                    format!(
                                        "Call {halted} in this cell failed, so this call did not run. Observe in a new cell before acting again."
                                    ),
                                );
                                (c.call_id, app_error(&sib))
                            }
                        })
                        .collect(),
                );
            }
        }

        // Prepare each member's tool name, stripped args, and bound window facts.
        struct PreparedBatchMember {
            call_id: u64,
            member: crate::cua::desktop::input_plan::BatchMember,
            app_id: String,
            bundle_id: Option<String>,
            last_clicked_table_cell: Option<Value>,
            strict_input_guards: Option<bool>,
        }

        let mut prepared: Vec<Result<PreparedBatchMember, (u64, ScreenRunError)>> =
            Vec::with_capacity(calls.len());
        let mut target_pids: Vec<(u64, i64)> = Vec::new();
        for (idx, tool_name, raw_args_map) in &stripped_batch_args {
            let (ctx, _, _) = &calls[*idx];
            let mut args_map = match normalize_input_forwarding(tool_name, raw_args_map) {
                Ok((norm, _)) => norm,
                Err(err) => {
                    prepared.push(Err((ctx.call_id, *err)));
                    continue;
                }
            };
            // `normalize_input_forwarding` already validated `holdMs` for `driver_versions_for_input`.
            if *tool_name == "press_key" {
                args_map.remove("holdMs");
            }
            let key = Self::bound_key(ctx);
            let bound = key.as_ref().and_then(|k| inner.bound.get(k));
            let obs = inner.observations.get(&ctx.thread);
            let resolve = |el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                let element = crate::cua::desktop::observations::ElementRef {
                    id: text("id"),
                    target_id: text("targetId"),
                    observation_id: text("observationId"),
                    surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                };
                if element.target_id != b.target_id || element.surface_generation != b.epoch {
                    return None;
                }
                obs?.index.resolve_element(&element).map(str::to_owned)
            };
            match inspect_batch_member(
                tool_name,
                &args_map,
                bound,
                cfg!(target_os = "macos"),
                &resolve,
            ) {
                Ok(member) => {
                    // inspect_batch_member refuses an unbound member, so this is the bound one.
                    let Some(b) = bound else {
                        prepared.push(Err((
                            ctx.call_id,
                            crate::cua::screen_error::fail(
                                "stale_reference",
                                crate::cua::screen_error::OBSERVE_AND_RETRY,
                            ),
                        )));
                        continue;
                    };
                    if !target_pids.iter().any(|(p, _)| *p == b.pid) {
                        target_pids.push((b.pid, deadline_ms(ctx.deadline)));
                    }
                    prepared.push(Ok(PreparedBatchMember {
                        call_id: ctx.call_id,
                        member,
                        app_id: b.app_id.clone(),
                        bundle_id: b.bundle_id.clone(),
                        last_clicked_table_cell: b.last_clicked_table_cell.clone(),
                        strict_input_guards: b.strict_input_guards,
                    }));
                }
                Err(err) => {
                    prepared.push(Err((ctx.call_id, *err)));
                }
            }
        }

        if prepared.is_empty() {
            return None;
        }

        let refused = preflight_desktop_batch(
            &prepared,
            |entry| match entry {
                Ok(m) => Ok((
                    m.call_id,
                    GuardInput {
                        method: &m.member.method,
                        args: &m.member.args,
                        app_id: &m.app_id,
                        bundle_id: m.bundle_id.as_deref(),
                        element_token: m.member.element_token.as_deref(),
                        element: m.member.element.as_ref(),
                        placed: m.member.placed,
                        window_bounds: m.member.window_bounds,
                        last_clicked_table_cell: m.last_clicked_table_cell.as_ref(),
                        drag_endpoints: None,
                        strict: m.strict_input_guards,
                        clipboard_owned_by_cell: false,
                    },
                )),
                Err((_, err)) => Err(Box::new(err.clone())),
            },
            |entry| match entry {
                Ok(m) => m.call_id,
                Err((id, _)) => *id,
            },
        );
        if let Some(errors) = refused {
            return Some(
                errors
                    .into_iter()
                    .map(|(id, err)| (id, app_error(&err)))
                    .collect(),
            );
        }

        // Mark all preflighted browser-group calls so `call_inner` does not re-refuse verified
        // native browser dialog batches one-by-one (`DF-410`).
        if inner.preflighted_browser_groups.len() >= 1024 {
            inner.preflighted_browser_groups.clear();
        }
        for (ctx, _, _) in calls {
            inner.preflighted_browser_groups.insert((
                ctx.thread.clone(),
                ctx.cell_id.clone(),
                ctx.call_id,
            ));
        }

        #[cfg(target_os = "linux")]
        if self
            .restart_driver
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            // Sequential dispatch will fence the old driver before the first call.
            return None;
        }
        // Seed and persist the cell's `CellWindowTracker` baseline when a driver is active.
        if let Some((first_ctx, _, _)) = calls.first()
            && inner
                .driver
                .as_ref()
                .is_some_and(|d| !d.is_connection_lost())
        {
            let tracker_key = (first_ctx.thread.clone(), first_ctx.cell_id.clone());
            if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
                inner.cell_trackers.clear();
            }
            let pid_baselines: Vec<(u64, i64, bool, Option<Vec<WindowEntry>>)> = target_pids
                .into_iter()
                .map(|(pid, dl_ms)| {
                    let cached = inner
                        .bound_windows_cache
                        .get(&(first_ctx.thread.clone(), pid));
                    let bound_in_cell = cached.is_some_and(|(cell, _)| cell == &first_ctx.cell_id);
                    let windows = cached.map(|(_, w)| w.clone());
                    (pid, dl_ms, bound_in_cell, windows)
                })
                .collect();
            let Inner {
                driver,
                cell_trackers,
                ..
            } = inner;
            if let Some(driver) = driver.as_ref() {
                let via = DriverEvidenceVia {
                    engine: self,
                    driver,
                };
                let tracker = cell_trackers.entry(tracker_key).or_default();
                for (pid, dl_ms, bound_in_cell, windows) in pid_baselines {
                    let _ = seed_batch_baseline(
                        &via,
                        tracker,
                        pid,
                        true,
                        bound_in_cell,
                        windows.as_deref(),
                        dl_ms,
                        1500,
                    )
                    .await;
                    if self.is_emergency_stopped() {
                        return Some(
                            calls
                                .iter()
                                .map(|(c, _, _)| (c.call_id, Self::emergency_stopped_error()))
                                .collect(),
                        );
                    }
                }
            }
        }
        None
    }
}
