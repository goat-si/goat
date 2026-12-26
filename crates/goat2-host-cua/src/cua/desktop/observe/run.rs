use std::collections::HashMap;

use super::super::tree_state::DesktopTreeState;
use super::*;

/// The host's own diff of a whole tree against the last one the agent was shown, when that is the
/// observation this read names as its base.
fn diff_against_shown(
    shown: Option<&host_diff::ShownTree>,
    base_id: Option<&str>,
    tree: &DesktopTreeState,
) -> Option<host_diff::HostDiff> {
    let base = shown.filter(|t| t.shown && Some(t.observation_id.as_str()) == base_id)?;
    let current = host_diff::tree_rows(&tree.shown_text, &tree.shown)?;
    host_diff::compare(&base.rows, &current, tree.shown_text.len()).ok()
}

/// v1 runDesktopObserve.
pub async fn run_observe(
    driver: &dyn ObserveDriver,
    deps: &mut ObserveDeps<'_>,
    bound: &mut BoundWindow,
    call: &ObserveCall,
    args: &Map<String, Value>,
) -> Result<ObserveOutcome, ObserveError> {
    let capture = call.capture;
    if !capture && args.contains_key("within") {
        return observe_within(driver, deps, bound, call, args);
    }
    let depth = depth_arg(capture, args)?;
    let delta_only = delta::delta_only(capture, args)?;
    // Any read starts the tree baseline over; only a whole read below sets it again.
    let full_rows = bound.full_rows.take();
    let delta_base = if capture {
        None
    } else {
        bound.delta_base.take()
    };
    let ax_revision = if capture {
        None
    } else {
        bound.ax_revision.take()
    };
    let shown_tree = if capture {
        None
    } else {
        bound.shown_tree.take()
    };
    if !capture && args.contains_key("after") {
        return observe_page(driver, deps, bound, call, args);
    }
    let started_at = driver.now_ms();
    let read_began = std::time::Instant::now();
    let mode = args.get("mode").and_then(Value::as_str);
    let has_query_arg = args.get("query").is_some_and(|v| !v.is_null());
    let query_mode = !capture && (mode == Some("query") || (mode.is_none() && has_query_arg));
    let query = if query_mode {
        desktop_query_arg(args.get("query"))
    } else {
        None
    };
    if query_mode && query.is_none() {
        return Err(err(
            "invalid_argument",
            "Query by {role, name, text, id}: name at least one.",
        ));
    }
    let search = query.as_ref().and_then(driver_query).map(str::to_owned);
    let role_filter = query
        .as_ref()
        .and_then(driver_query_role)
        .map(str::to_owned);
    let base_observation_id = string(args.get("baseObservationId")).map(str::to_owned);
    let text_named_baseline = bound
        .rows
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|r| r.lifted));
    let interactive_only = args.get("interactiveOnly") == Some(&Value::Bool(true));
    let explicit_since = string(args.get("since")).map(str::to_owned);
    let since = if !capture && query.is_none() && !interactive_only {
        if mode == Some("diff")
            && bound.diff_baseline
            && bound.full_observation_id.is_some()
            && base_observation_id.is_some()
            && base_observation_id == bound.observation_id
        {
            bound.snapshot_id.clone()
        } else {
            explicit_since
        }
    } else {
        None
    };
    // The driver's diff compares its own text, which does not say whether a toggle is on or which tab is
    // selected: it reports no change after a click on one. Such a window is read whole and compared here.
    let compared_here = bound
        .rows
        .iter()
        .flatten()
        .any(super::super::state_badges::driver_text_leaves_out_state);
    let since = since.filter(|_| !compared_here);
    let whole_request = !capture
        && query.is_none()
        && !interactive_only
        && depth.is_none()
        && bound.window_id > 0
        && !bound.has_ax_web_area;
    let watched = whole_request && driver.reports_ax_revision().await;
    // A revision is offered only for the very read the caller names, with no input since.
    let offered = ax_revision.filter(|_| {
        watched
            && delta_only
            // The driver would not report a silent change here, so nothing would end quiet answers.
            && !compared_here
            && call.notifications_ok
            && !bound.frames_outdated
            && bound.sheet_origin_window_id.is_none()
            && base_observation_id.is_some()
            && base_observation_id == bound.observation_id
            // The person's input names no window for certain, so any of it since that read counts.
            && bound.read_person_inputs == Some(call.person_inputs)
            && delta_base
                .as_ref()
                .is_some_and(|base| base.may_be_quiet(started_at))
    });
    let kept_snapshot = offered.as_ref().and(bound.snapshot_id.clone());
    let since = since.or_else(|| kept_snapshot.clone());
    let mut reader = Reader {
        driver,
        call,
        since: since.clone(),
        ax_revision: watched.then(|| {
            offered
                .clone()
                .unwrap_or_else(|| delta::NO_REVISION.to_owned())
        }),
        extras: read_extras(args)?,
        legacy_capture: false,
        retired: false,
        warnings: Vec::new(),
        driver_ms: 0,
    };
    let mut parse_ms = 0;
    let mut render_ms = 0;
    let mut limit = READ_BOUNDS[0];
    settle_capture_if_needed(driver, capture, bound, call.deadline_ms).await;
    let read_window = if capture {
        bound.window_id
    } else {
        sheet_return_target(driver, bound, call.deadline_ms)
            .await?
            .unwrap_or(bound.window_id)
    };
    let mut reply = reader
        .read(bound, limit, None, None, read_window, true)
        .await?;
    if let (Some(revision), Some(snapshot), Some(id)) =
        (&offered, &kept_snapshot, &base_observation_id)
        && let Some(state) = driver_value(&reply.envelope).and_then(Value::as_object)
        && let Some(value) =
            delta::from_notifications(state, id, snapshot, bound.pid, bound.window_id, revision)
    {
        // Nothing was read, so everything kept from the last read still stands.
        bound.full_rows = full_rows;
        bound.shown_tree = shown_tree;
        bound.delta_base = delta_base;
        bound.ax_revision = offered;
        let timing = timing(driver, started_at, reader.driver_ms, 0, 0);
        return Ok(ObserveOutcome {
            value: with_timing(Value::Object(value), &timing, call.return_bytes),
            receipt: read_receipt(None),
            image: None,
            window_title: None,
        });
    }
    // Retire before any retry, which may fail after this read already retired the old tokens.
    if oversized(&reply) {
        reader.retired = true;
        retire(bound, deps.observations);
    }
    // A query reads the bounded window whole, where names from nearby text are known, and asks
    // the driver to filter (including `query_role` pushdown) only when that is too large.
    let filtered =
        query.is_some() && (search.is_some() || role_filter.is_some()) && oversized(&reply);
    if filtered {
        reply = reader
            .read(
                bound,
                limit,
                search.as_deref(),
                role_filter.as_deref(),
                read_window,
                true,
            )
            .await?;
    }
    // A whole tree too large to carry walks fewer elements, within the call's deadline.
    if !capture && query.is_none() {
        for smaller in &READ_BOUNDS[1..] {
            if !oversized(&reply) || driver.now_ms() >= call.deadline_ms {
                break;
            }
            limit = *smaller;
            reply = reader
                .read(bound, limit, None, None, read_window, true)
                .await?;
        }
    }
    let retired_before_sheet = reader.retired;
    let has_query = query.is_some();
    let plan = ReadPlan {
        capture,
        limit,
        filtered,
        search: search.as_deref(),
        role_filter: role_filter.as_deref(),
        has_query,
        allow_window_replace: args.get("noWindowReplace").and_then(Value::as_bool) != Some(true),
    };
    let mut sheet = resolve_sheet(
        driver,
        deps.observations,
        &mut reader,
        bound,
        &plan,
        reply,
        read_window,
    )
    .await?;
    let window_replaced = replace_ghost_window(
        driver,
        deps.observations,
        &mut reader,
        bound,
        &plan,
        &mut sheet,
    )
    .await?;
    let Sheet {
        mut reply,
        mut state,
        parent_id,
        followed_sheet,
        expected_window_id,
        origin: sheet_origin,
        extra_omitted,
    } = sheet;
    let window_switched = followed_sheet || window_replaced.is_some();
    let status = string(state.get("since_status")).map(str::to_owned);
    let diff_status = matches!(status.as_deref(), Some("diff" | "no_change"));
    let needs_full_for_names = since.is_some()
        && !window_switched
        && diff_status
        && entries_of(&state).iter().any(|entry| {
            NAMED_BY_TEXT_ROLES.contains(&string(entry.get("role")).unwrap_or(""))
                && string(entry.get("element_token")).is_some()
                && string(entry.get("label")).is_none()
        });
    let too_many_moved = string(state.get("tree_diff"))
        .unwrap_or("")
        .contains("reindexed: more shifted ranges not listed");
    let missing_diff_base = diff_status
        && (reader.retired || bound.full_observation_id.is_none() || base_observation_id.is_none());
    if needs_full_for_names || too_many_moved || missing_diff_base {
        reader.retired = true;
        retire(bound, deps.observations);
        reply = reader
            .read(bound, limit, None, None, expected_window_id, false)
            .await?;
        let verified = verify(
            bound,
            deps.observations,
            &mut reader,
            &reply,
            expected_window_id,
            has_query,
        )?;
        state = normalize_sheet_state(&verified, false);
        if matches!(
            string(state.get("since_status")),
            Some("diff" | "no_change")
        ) {
            return Err(err("downstream_failure", "The full read returned a diff."));
        }
    }
    let from_sheet_id = bound.window_id;
    let interactive = !capture && interactive_only;
    let next_bounds = if window_switched {
        state
            .get("window_bounds")
            .filter(|b| b.is_object())
            .and_then(bounds_of)
            .or_else(|| {
                bound
                    .bound_windows
                    .as_ref()
                    .and_then(|w| w.iter().find(|w| w.window_id == expected_window_id))
                    .and_then(|w| w.bounds)
            })
    } else {
        bound.window_bounds
    };
    // The app's other windows on screen, such as a chat an input opened or an alert in front, as
    // they stand at this read. The cell's own listing can be from before the window opened (a
    // bind in an earlier cell, an input's after-list) or absent (a launch binds without one), so
    // the read lists the app again while time allows and keeps the cell's listing as fallback.
    let other_windows: Vec<Value> = if capture {
        Vec::new()
    } else {
        // Optional: bounded so it never spends the reserve the rest of the cell needs.
        let list_deadline_ms = call.deadline_ms - CELL_RESERVE_MS;
        let fresh = if list_deadline_ms - driver.now_ms() >= MIN_CALL_MS {
            listed_windows(driver, bound.pid, list_deadline_ms).await?
        } else {
            None
        };
        // A listing without the window this read just described is not trusted over the cell's.
        let fresh = fresh.filter(|list| {
            list.iter()
                .any(|w| w.window_id == expected_window_id || w.window_id == bound.window_id)
        });
        other_windows_of(
            fresh.as_deref().or(deps.known_windows),
            &[bound.window_id, expected_window_id],
        )
        .into_iter()
        .map(|(id, title)| json!({"window_id": id, "title": title}))
        .collect()
    };
    let len = |v: &Value| serde_json::to_vec(v).map_or(0, |b| b.len());
    if !capture && tree_not_ready(&state) {
        push_warning_unique(
            &mut reader.warnings,
            "The accessibility tree is not ready. Retry app.observe() shortly or use app.screenshot() to inspect the window.",
        );
    }
    let warning_bytes = if reader.warnings.is_empty() {
        0
    } else {
        len(&json!({"warnings": reader.warnings}))
    } + if other_windows.is_empty() {
        0
    } else {
        len(&json!({"otherWindows": other_windows}))
    } + window_replaced
        .as_ref()
        .map_or(0, |r| len(&json!({"windowReplaced": r.to_json()})));
    let delta_bytes = if delta_only || watched {
        delta::DELTA_RESERVE
    } else {
        0
    };
    let raw_budget = observation_reply_budget(call, warning_bytes + delta_bytes);
    // A screenshot-only read that kept the tree's driver snapshot keeps its tokens, so the tree's
    // observation, rows and frames stay. Any other read retired them in the driver.
    let kept = kept_screenshot_observation_id(capture, bound, &state);
    let mut observation_id = kept.clone();
    if kept.is_none() {
        let parse_at = driver.now_ms();
        let current_status = status.clone();
        let diff_text = string(state.get("tree_diff")).map(str::to_owned);
        let is_diff = !needs_full_for_names
            && !too_many_moved
            && !missing_diff_base
            && !reader.retired
            && bound.full_observation_id.is_some()
            && base_observation_id.is_some()
            && since.is_some()
            && !window_switched
            && matches!(current_status.as_deref(), Some("diff" | "no_change"))
            && diff_text.is_some();
        let fallback_reason: Option<String> = if mode != Some("diff") || is_diff {
            None
        } else if too_many_moved {
            Some("full read: too many rows moved".into())
        } else if needs_full_for_names
            || (since.is_none()
                && base_observation_id.is_some()
                && base_observation_id == bound.observation_id
                && text_named_baseline)
        {
            Some("full read: rows named by their text".into())
        } else if window_switched {
            Some("full read: window changed".into())
        } else if reader.retired && !retired_before_sheet {
            Some("full read: sheet probe retired the previous observation".into())
        } else if since.is_none() {
            Some(
                if base_observation_id.is_some() && base_observation_id == bound.observation_id {
                    if bound.last_read_cut {
                        "full read: the last read was cut"
                    } else if compared_here {
                        "full read: toggles or tabs"
                    } else {
                        "full read: scope changed"
                    }
                } else {
                    "full read: observation expired"
                }
                .into(),
            )
        } else if current_status.as_deref() == Some("unknown_snapshot") {
            Some("full read: snapshot expired".into())
        } else {
            Some(format!(
                "full read: {}",
                current_status
                    .as_deref()
                    .unwrap_or("diff unavailable")
                    .replace('_', " ")
            ))
        };
        let rows = if is_diff {
            model_diff_rows(diff_text.as_deref().unwrap_or(""))
        } else {
            String::new()
        };
        let focus = if current_status.as_deref() == Some("no_change") {
            diff_text
                .as_deref()
                .and_then(|d| {
                    let at = d.find("; focused element is [")?;
                    let rest = &d[at + "; focused element is [".len()..];
                    let end = rest.find(|c: char| !c.is_ascii_digit())?;
                    (end > 0 && rest[end..].starts_with(']'))
                        .then(|| d[at..at + "; focused element is [".len() + end + 1].to_owned())
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        let raw = strip_partial_note(string(state.get("tree_markdown")).unwrap_or(""));
        let mut tree_state = state.clone();
        let mut depth_cut = None;
        let mut used_structured_depth = false;
        if let Some(depth) = depth {
            let state_entries = entries_of(&state);
            let problem = if is_diff {
                Some("it came back as a diff")
            } else {
                structure_problem(&raw.tree, &listed_of(&state_entries))
            };
            if let Some(problem) = problem {
                if problem == "some text in this window spans lines"
                    && let Some(cut) = structured_tree_to_depth(&state_entries, depth)
                {
                    tree_state.insert("tree_markdown".into(), json!(cut.text));
                    tree_state.insert(
                        "elements".into(),
                        Value::Array(kept_elements(&state, &cut.kept_indices)),
                    );
                    tree_state.insert(
                        "elements_complete".into(),
                        json!(
                            state.get("elements_complete") == Some(&Value::Bool(true))
                                && !cut.dropped
                                && !raw.cut
                        ),
                    );
                    depth_cut = Some(super::super::observe_depth::ToDepth {
                        text: cut.text,
                        counts: cut.counts,
                        dropped: cut.dropped,
                    });
                    used_structured_depth = true;
                } else {
                    reader.retired = true;
                    retire(bound, deps.observations);
                    let mut error = err(
                        "unsupported",
                        format!(
                            "This window was read, but {problem}, so it cannot be shown by depth. Use observe(), observe({{after}}) or observe({{query}})."
                        ),
                    );
                    error.error.public_message = Some(public_structure_reason(problem));
                    return Err(error);
                }
            } else {
                let cut = tree_to_depth(&raw.tree, depth);
                tree_state.insert("tree_markdown".into(), json!(cut.text));
                tree_state.insert(
                    "elements".into(),
                    Value::Array(kept_elements(&state, &numbers_in(&cut.text))),
                );
                tree_state.insert(
                    "elements_complete".into(),
                    json!(
                        state.get("elements_complete") == Some(&Value::Bool(true))
                            && !cut.dropped
                            && !raw.cut
                    ),
                );
                depth_cut = Some(cut);
            }
        }
        let tree = parse_desktop_tree_state_structured(
            &tree_state,
            filtered,
            query.as_ref(),
            interactive,
            used_structured_depth,
        );
        // A depth read shows part of the window, but guards, frames and named actions cover all
        // of it, so an element first shown by observe({within}) is checked like a whole read's.
        let whole = if depth_cut.is_some() {
            parse_desktop_tree_state(&state, filtered, query.as_ref(), interactive)
        } else {
            tree.clone()
        };
        let truncated_state = state.get("truncated") == Some(&Value::Bool(true));
        // The driver sent the whole tree for a diff request: compare it here.
        let whole_tree = !interactive
            && !truncated_state
            && !raw.cut
            && state.get("degraded") != Some(&Value::Bool(true))
            && limit == READ_BOUNDS[0];
        let host_diff = (fallback_reason.is_some() && !window_switched && whole_tree)
            .then(|| diff_against_shown(shown_tree.as_ref(), base_observation_id.as_deref(), &tree))
            .flatten();
        let is_diffed = is_diff || host_diff.is_some();
        let tree_text = match &depth_cut {
            Some(cut) => {
                with_child_counts(&tree.shown_text, &cut.counts, raw.cut || truncated_state)
            }
            None => tree.shown_text.clone(),
        };
        let numbers_changed = is_diff
            && (bound.structural_diff || structural_diff(&rows, bound.rows.as_deref(), &tree.rows));
        let frames = element_frames(&whole.elements);
        // The agent reads frames in window points; internal geometry stays in screen points.
        let origin = window_origin(&whole.elements);
        let (placed_rows, dropped) = place_in_window(&tree.shown, &tree.elements, &frames, origin);
        let mut omitted = match &query {
            Some(q) => query_omission(&state, tree.shown.len(), filtered, tree.rows.len(), Some(q)),
            None if limit < READ_BOUNDS[0] => {
                vec![json!({"kind": "budget", "detail": bounded_read_detail(limit)})]
            }
            None => Vec::new(),
        };
        omitted.extend(extra_omitted.iter().cloned());
        omitted.extend(frames_omission(dropped));
        // The read's own window frame, when it has one, is where its elements were measured.
        let screen = screen_placement(&tree.shown, origin.or(next_bounds));
        deps.observations.evict_target(&bound.target_id);
        bound.observation_id = None;
        bound.snapshot_id = None;
        bound.rows = Some(match (&bound.rows, is_diff && !numbers_changed) {
            (Some(previous), true) => retain_pairing_titles(previous, &tree.shown, &rows),
            _ => whole.shown.clone(),
        });
        // Only a whole read compares: a cut, filtered or degraded one drops rows the window has.
        if !capture
            && query.is_none()
            && depth.is_none()
            && !interactive
            && !filtered
            && !truncated_state
            && state.get("degraded") != Some(&Value::Bool(true))
            && limit == READ_BOUNDS[0]
            && bound.rows.as_ref().is_some_and(|r| !r.is_empty())
        {
            bound.full_rows = bound.rows.clone();
            bound.rows_carried = false;
        }
        bound.elements_by_token = Some(inspect_tree_elements(
            &whole.elements,
            &whole.rows,
            Some(&whole.markdown),
            state.get("tree_markdown").and_then(Value::as_str),
        ));
        let basis = tree_window_basis(&frames, next_bounds);
        bound.frames = Some(frames);
        bound.frames_outdated = false;
        // A driver-side filter, or a picture that came without a tree.
        bound.read_partial = filtered
            || reader.extras.query_role.is_some()
            || (capture && whole.elements.is_empty());
        bound.tree_read_at =
            (whole_tree && query.is_none() && !bound.read_partial).then_some(read_began);
        bound.frames_basis = basis;
        let render_at = driver.now_ms();
        parse_ms = render_at - parse_at;
        let next_epoch = if window_switched {
            *deps.epoch + 1
        } else {
            bound.epoch
        };
        let mut next_ref = bound.target_ref.clone();
        if window_switched {
            next_ref["generation"] = json!(next_epoch);
        }
        let scope = match depth {
            Some(depth) => Some(format!(
                "{} depth {depth}",
                observe_scope(
                    followed_sheet,
                    from_sheet_id,
                    expected_window_id,
                    false,
                    false
                )
                .unwrap_or_else(|| "window".to_owned())
            )),
            None => observe_scope(
                followed_sheet,
                from_sheet_id,
                expected_window_id,
                query.is_some(),
                interactive,
            ),
        };
        let snapshot_id = string(state.get("snapshot_id")).map(str::to_owned);
        let snapshot_budget = snapshot_id.as_ref().map_or(0, |id| len(&json!(id)) + 12);
        let shown_text = if let Some(diff) = &host_diff {
            let base = base_observation_id.as_deref().unwrap_or("");
            if diff.text.is_empty() {
                format!("no change since {base}; numbers as in that observation")
            } else {
                format!(
                    "{}\nother numbers unchanged since {base}; observe({{diff:false}}) lists every current number",
                    diff.text
                )
            }
        } else if is_diff {
            let base = base_observation_id.as_deref().unwrap_or("");
            if current_status.as_deref() == Some("no_change") {
                if numbers_changed {
                    format!("no change since {base}; numbers as in that observation{focus}")
                } else {
                    format!("no change; numbers unchanged{focus}")
                }
            } else if numbers_changed {
                format!(
                    "{rows}\nother numbers unchanged since {base}; observe({{diff:false}}) lists every current number"
                )
            } else {
                format!(
                    "{rows}\nother numbers unchanged; latest full observation is {}",
                    bound.full_observation_id.as_deref().unwrap_or("")
                )
            }
        } else {
            tree_text.clone()
        };
        let fallback_title = bound
            .bound_windows
            .as_ref()
            .and_then(|w| w.iter().find(|w| w.window_id == expected_window_id))
            .map(|w| w.title.clone());
        let mut draft = build_observed_draft(ObservedDraftInput {
            target_ref: &next_ref,
            generation: next_epoch,
            state: &tree_state,
            filtered,
            limit,
            shown: placed_rows.clone(),
            shown_text,
            omitted,
            screen: screen.clone(),
            fallback_title: fallback_title.as_deref(),
        });
        if query.as_ref().is_some_and(|q| q.role.is_some()) && tree.shown.is_empty() {
            // A role is the driver's raw string; the contract bounds each item at 200.
            let mut roles: Vec<String> = tree
                .rows
                .iter()
                .map(|row| crate::cua::js::utf16_prefix(&bare_role(&row.role), 200).to_owned())
                .collect();
            roles.sort();
            roles.dedup();
            roles.truncate(32);
            draft.roles_present = Some(roles);
        }
        let observation = deps
            .observations
            .render_observation(RenderInput {
                draft,
                mode: if query.is_some() {
                    Mode::Query
                } else if is_diffed {
                    Mode::Diff
                } else {
                    Mode::Full
                },
                base_observation_id: if is_diffed {
                    base_observation_id.clone()
                } else {
                    None
                },
                prediffed: is_diffed && base_observation_id.is_some(),
                reset_reason: fallback_reason.filter(|_| host_diff.is_none()),
                scope,
                page: None,
                tree_bytes: raw_budget.saturating_sub(snapshot_budget),
            })
            .map_err(|cause| ObserveError::from(Box::new(render_failure(cause))))?;
        render_ms = driver.now_ms() - render_at;
        let id = observation["observationId"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        observation_id = Some(id.clone());
        bound.observation_id = Some(id.clone());
        if !capture {
            bound.needs_settle_before_capture = false;
            if window_switched {
                *deps.epoch = next_epoch;
            }
            commit_observed_sheet(bound, parent_id, sheet_origin, &next_ref, next_bounds);
            if let Some(snapshot) = &snapshot_id {
                bound.snapshot_id = Some(snapshot.clone());
            }
            let truncated = observation.get("truncated") == Some(&Value::Bool(true));
            bound.last_read_cut = query.is_none() && depth.is_none() && !interactive && truncated;
            bound.diff_baseline = query.is_none()
                && depth.is_none()
                && !interactive
                && !truncated
                && !tree.shown.iter().any(|r| r.lifted);
            if !bound.diff_baseline {
                bound.full_observation_id = None;
                bound.structural_diff = false;
            } else if host_diff.is_some() {
                // The agent's numbers are those of the tree it was shown plus these changes.
                bound.full_observation_id = base_observation_id.clone();
                bound.structural_diff = true;
            } else if !is_diff {
                bound.full_observation_id = Some(id.clone());
                bound.structural_diff = false;
            } else if numbers_changed {
                bound.structural_diff = true;
            }
            let whole_read = query.is_none() && depth.is_none() && !interactive && !truncated;
            bound.shown_tree =
                (whole_read && !is_diff && state.get("degraded") != Some(&Value::Bool(true)))
                    .then(|| host_diff::tree_rows(&tree.shown_text, &tree.shown))
                    .flatten()
                    .map(|rows| host_diff::ShownTree {
                        observation_id: id.clone(),
                        snapshot_id: snapshot_id.clone(),
                        rows,
                        text: string(observation.get("indexedText"))
                            .unwrap_or("")
                            .to_owned(),
                        shown: false,
                    });
            let returned = state.get("returned_element_count").and_then(Value::as_u64);
            let listed = state
                .get("elements")
                .and_then(Value::as_array)
                .map(Vec::len);
            let comparable = whole_read
                && whole_tree
                && !window_switched
                && listed.is_some_and(|n| returned.is_none_or(|count| count == n as u64));
            bound.ax_revision = string(state.get("ax_revision"))
                .filter(|_| comparable && watched)
                .map(str::to_owned);
            bound.read_person_inputs = Some(call.person_inputs);
            bound.delta_base = comparable.then(|| {
                let guards = bound.elements_by_token.as_ref();
                let entries: HashMap<&str, &Map<String, Value>> = tree
                    .elements
                    .iter()
                    .filter_map(|e| Some((e.get("element_token")?.as_str()?, e)))
                    .collect();
                delta::DeltaBase::new(
                    &id,
                    &tree.shown,
                    (!is_diff).then_some(tree.shown_text.as_str()),
                    started_at,
                    |row| {
                        let entry = entries.get(row.driver_token.as_str());
                        let state = |key| entry.and_then(|e| e.get(key)).cloned();
                        delta::NodeState {
                            subrole: guards
                                .and_then(|g| g.get(&row.driver_token))
                                .map(|g| g.subrole.as_str()),
                            toggle: state("toggle_state").filter(|v| !v.is_null()),
                            expanded: state("expanded").filter(|v| !v.is_null()),
                        }
                    },
                )
            });
            let reason = if state.get("degraded") == Some(&Value::Bool(true)) {
                Some(DesktopReadReason::Degraded)
            } else if filtered {
                Some(DesktopReadReason::Filtered)
            } else if observation.get("incompleteSearch") == Some(&Value::Bool(true)) {
                Some(DesktopReadReason::IncompleteSearch)
            } else if truncated || raw.cut {
                Some(DesktopReadReason::Cut)
            } else {
                None
            };
            let elements = observation["elements"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            // A read its budget cut keeps the rest for observe({after}) until the next read.
            bound.pages = (elements.len() < tree.shown.len()).then(|| DesktopPages {
                reason,
                base: id.clone(),
                rows: placed_rows,
                text: tree_text.clone(),
                given: elements
                    .iter()
                    .filter_map(|e| e.get("index").and_then(Value::as_u64).map(|i| i as usize))
                    .collect(),
                ids: HashSet::new(),
                origin,
                dropped,
                screen,
                window_title: string(state.get("window_title"))
                    .or_else(|| string(state.get("title")))
                    .map(str::to_owned),
            });
            // Preserve `last_tree` cleanly (`DF-603`): any unfiltered whole read (including
            // unfiltered query/interactive/depth reads whose driver response already carries the
            // full tree) keeps its raw tree for `observe({within})`, and a `no_change` diff
            // rebinds the existing kept tree to the new observation id instead of discarding it.
            let has_usable_raw = !crate::cua::js::js_trim(&raw.tree).is_empty()
                || can_slice_structured(&whole.elements);
            bound.last_tree = if !is_diff && !filtered && has_usable_raw {
                let mut kept_state = state.clone();
                kept_state.insert("tree_markdown".into(), json!(raw.tree));
                Some(KeptTree {
                    base: id.clone(),
                    reason,
                    state: kept_state,
                    cut: raw.cut || truncated_state,
                })
            } else if is_diff
                && current_status.as_deref() == Some("no_change")
                && let Some(mut previous) = bound.last_tree.take()
                && base_observation_id.as_deref() == Some(previous.base.as_str())
            {
                previous.base = id.clone();
                Some(previous)
            } else {
                None
            };
            if state_has_ax_web_area(&state) {
                bound.has_ax_web_area = true;
            }
            if bound.has_ax_web_area && state_is_occluded(&state) {
                push_warning_unique(&mut reader.warnings, CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT);
            }
            let timing = timing(driver, started_at, reader.driver_ms, parse_ms, render_ms);
            let mut value = observation.as_object().cloned().unwrap_or_default();
            let partial_tree = state.get("truncated") == Some(&Value::Bool(true))
                || state.get("elements_complete") == Some(&Value::Bool(false));
            let elements = entries_of(&state);
            let recorded_snapshot = snapshot_id.clone().unwrap_or_else(|| id.clone());
            let now = std::time::Instant::now();
            deps.observations
                .remember_snapshot(&recorded_snapshot, &elements, partial_tree, now);
            if let Some(since) = string(args.get("since")) {
                match deps.observations.diff_snapshot(
                    since,
                    &recorded_snapshot,
                    &elements,
                    partial_tree,
                    now,
                ) {
                    Ok(delta) => {
                        value.insert("since".into(), delta);
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            if let Some(snapshot) = snapshot_id {
                value.insert("snapshot".into(), json!(snapshot));
            }
            if let Some(revision) = &bound.ax_revision {
                value.insert("axRevision".into(), json!(revision));
            }
            if delta_only {
                delta::describe(
                    &mut value,
                    &delta::DeltaRead {
                        base: delta_base.as_ref(),
                        base_id: base_observation_id.as_deref(),
                        current: bound.delta_base.as_ref(),
                        driver_diff: is_diff
                            .then(|| (rows.as_str(), status.as_deref() == Some("no_change"))),
                        driver_focus: delta::focus_index(&focus),
                        whole_bytes: tree_text.len(),
                    },
                );
            }
            let base_snapshot = match &host_diff {
                Some(diff) => {
                    value.insert("delta".into(), diff.counts());
                    shown_tree.and_then(|base| base.snapshot_id)
                }
                None => since.clone().filter(|_| is_diff),
            };
            if let Some(base) = base_snapshot {
                value.insert("baseSnapshotId".into(), json!(base));
            }
            if !reader.warnings.is_empty() {
                value.insert("warnings".into(), json!(reader.warnings));
            }
            if !other_windows.is_empty() {
                value.insert("otherWindows".into(), Value::Array(other_windows));
            }
            if let Some(replaced) = &window_replaced {
                value.insert("windowReplaced".into(), replaced.to_json());
            }
            if delta_only {
                delta::fit(&mut value, raw_budget + delta_bytes + warning_bytes);
            }
            let window_title = string(state.get("window_title"))
                .or_else(|| string(state.get("title")))
                .map(str::to_owned);
            return Ok(ObserveOutcome {
                value: with_timing(Value::Object(value), &timing, raw_budget.min(128 * 1024)),
                receipt: read_receipt(reason),
                image: None,
                window_title,
            });
        }
    }
    if kept.is_none() {
        bound.diff_baseline = false;
        bound.full_observation_id = None;
        bound.structural_diff = false;
    }
    let Some(observation_id) = observation_id else {
        return Err(err("downstream_failure", OBSERVE_AND_RETRY));
    };
    let integer = |key: &str| {
        state
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0 && *n > 0.0 && *n <= 9_007_199_254_740_991.0)
    };
    let shot_bounds = state
        .get("window_bounds")
        .filter(|b| b.is_object())
        .and_then(bounds_of);
    if let Some(shot_bounds) = shot_bounds {
        bound.window_bounds = Some(shot_bounds);
        // Once shown wrong, the basis stays dropped until the next tree read.
        if bound
            .frames_basis
            .is_some_and(|b| !same_rect(b, shot_bounds))
        {
            bound.frames_basis = None;
        }
    }
    // A capture is built from the reply's picture; a reply without one fails like a capture
    // that could not be built.
    let Some(picture) = reply.images.first().cloned() else {
        return Err(err("downstream_failure", OBSERVE_AND_RETRY));
    };
    let part = ImagePart {
        width: f64::from(picture.width),
        height: f64::from(picture.height),
        mime_type: picture.mime_type.clone(),
        bytes: String::new(),
    };
    let mut next_id = || uuid::Uuid::new_v4().to_string();
    let Some(captured) = build_screenshot_capture(
        ScreenshotInput {
            call_id: call.call_id,
            target_id: &bound.target_id,
            observation_id: &observation_id,
            state: &state,
            image_part: Some(&part),
            width: integer("screenshot_width"),
            height: integer("screenshot_height"),
            window: i64::try_from(bound.pid)
                .ok()
                .map(|pid| (pid, bound.window_id)),
        },
        &mut next_id,
    ) else {
        return Err(err("downstream_failure", OBSERVE_AND_RETRY));
    };
    let mut metadata = captured.metadata;
    let ephemeral = crate::cua::desktop::ephemeral_screenshot::requests_ephemeral_screenshot(args);
    if ephemeral {
        // Ephemeral final window screenshots are single-use visual verification frames: never
        // populate `observations.index` (`cached_zoom`), `bound.screenshots`, `bound.latest_screenshot`,
        // or `bound.last_screenshot_hash`.
        if let Some(map) = metadata.as_object_mut() {
            map.insert("ephemeral".into(), json!(true));
        }
    } else {
        put_window_region(
            deps.observations,
            &bound.target_id,
            &observation_id,
            &metadata,
        );
        bound.screenshots.insert(
            captured.shot_basis.region_id.clone(),
            captured.shot_basis.clone(),
        );
        bound.latest_screenshot = Some(captured.shot_basis);
        bound.latest_not_clickable = false;
        bound.points_stale = None;
        note_occluded_web_area(bound, &state, &mut metadata);
    }
    let timing = timing(driver, started_at, reader.driver_ms, parse_ms, render_ms);
    let window_title = string(state.get("window_title"))
        .or_else(|| string(state.get("title")))
        .map(str::to_owned);
    Ok(ObserveOutcome {
        value: with_timing(metadata.clone(), &timing, call.return_bytes),
        receipt: read_receipt(None),
        image: Some((picture, metadata)),
        window_title,
    })
}
