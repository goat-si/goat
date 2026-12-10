use super::*;

/// v1 observePage: the next part of a read its budget cut, from the elements it already holds.
pub(super) fn observe_page(
    driver: &dyn ObserveDriver,
    deps: &mut ObserveDeps<'_>,
    bound: &mut BoundWindow,
    call: &ObserveCall,
    args: &Map<String, Value>,
) -> Result<ObserveOutcome, ObserveError> {
    let started_at = driver.now_ms();
    let raw_budget = observation_reply_budget(call, 0);
    let basis = bound.frames_basis;
    // The page is judged by the window its rows were read from, not by a later listing.
    let window_title = bound.pages.as_ref().and_then(|p| p.window_title.clone());
    let observation = render_page_observation(
        deps.observations,
        bound.pages.as_mut(),
        bound.observation_id.as_deref(),
        &bound.target_ref,
        bound.epoch,
        basis,
        args,
        raw_budget,
    )?;
    let render_ms = driver.now_ms() - started_at;
    let timing = timing(driver, started_at, 0, 0, render_ms);
    let reason = bound.pages.as_ref().and_then(|p| p.reason).or_else(|| {
        (observation.get("truncated") == Some(&Value::Bool(true))).then_some(DesktopReadReason::Cut)
    });
    Ok(ObserveOutcome {
        value: with_timing(observation, &timing, raw_budget.min(128 * 1024)),
        receipt: read_receipt(reason),
        image: None,
        window_title,
    })
}

/// v1 observeWithin: one element's subtree from the latest whole read, as a page of it.
pub(super) fn observe_within(
    driver: &dyn ObserveDriver,
    deps: &mut ObserveDeps<'_>,
    bound: &mut BoundWindow,
    call: &ObserveCall,
    args: &Map<String, Value>,
) -> Result<ObserveOutcome, ObserveError> {
    let started_at = driver.now_ms();
    let index = args
        .get("within")
        .and_then(Value::as_f64)
        .filter(|n| n.fract() == 0.0 && *n >= 0.0)
        .map(|n| n as usize)
        .ok_or_else(|| {
            err(
                "invalid_argument",
                "within takes an element number from the latest observe().",
            )
        })?;
    let Some(kept) = bound.last_tree.clone().filter(|k| {
        Some(k.base.as_str()) == bound.observation_id.as_deref()
            && string(args.get("withinBase")) == Some(k.base.as_str())
    }) else {
        return Err(err(
            "stale_reference",
            "within reads part of the latest whole read of this window; call observe() or observe({depth}) first.",
        ));
    };
    let tree = string(kept.state.get("tree_markdown"))
        .unwrap_or("")
        .to_owned();
    let kept_entries = entries_of(&kept.state);
    let (sub, kept_numbers, used_structured) = if let Some(problem) =
        structure_problem(&tree, &listed_of(&kept_entries))
    {
        if problem == "some text in this window spans lines"
            && let Some((sub, indices)) = structured_tree_within(&kept_entries, index)
        {
            (sub, indices, true)
        } else if problem == "some text in this window spans lines"
            && can_slice_structured(&kept_entries)
        {
            return Err(err(
                "stale_reference",
                format!("No [{index}] in the latest read; use a number from observe()."),
            ));
        } else {
            let mut error = err(
                "unsupported",
                format!(
                    "Part of this read cannot be shown on its own: {problem}. Use observe({{after}}) or observe({{query}})."
                ),
            );
            error.error.public_message = Some(public_structure_reason(problem));
            return Err(error);
        }
    } else {
        let Some(sub) = tree_within(&tree, index) else {
            return Err(err(
                "stale_reference",
                format!("No [{index}] in the latest read; use a number from observe()."),
            ));
        };
        let nums = numbers_in(&sub);
        (sub, nums, false)
    };
    let mut state = kept.state.clone();
    state.insert("tree_markdown".into(), json!(sub));
    state.insert(
        "elements".into(),
        Value::Array(kept_elements(&kept.state, &kept_numbers)),
    );
    state.insert(
        "elements_complete".into(),
        json!(kept.state.get("elements_complete") == Some(&Value::Bool(true)) && !kept.cut),
    );
    let tree = parse_desktop_tree_state_structured(&state, false, None, false, used_structured);
    let origin = window_origin(&kept_entries);
    // Frames stay only while the window is where the read measured it.
    let placed_origin = origin.filter(|o| bound.frames_basis.is_some_and(|b| same_rect(*o, b)));
    let frames = bound.frames.clone().unwrap_or_default();
    let (rows, dropped) = place_in_window(&tree.shown, &tree.elements, &frames, placed_origin);
    let raw_budget = observation_reply_budget(call, 0);
    let draft = build_observed_draft(ObservedDraftInput {
        target_ref: &bound.target_ref,
        generation: bound.epoch,
        state: &state,
        filtered: false,
        limit: READ_BOUNDS[0],
        shown: rows,
        shown_text: tree.shown_text.clone(),
        omitted: frames_omission(dropped),
        screen: screen_placement(&tree.shown, placed_origin),
        fallback_title: None,
    });
    let observation = deps
        .observations
        .render_observation(RenderInput {
            draft,
            mode: Mode::Query,
            base_observation_id: None,
            prediffed: false,
            reset_reason: None,
            scope: Some(format!("within [{index}]")),
            page: Some(kept.base.clone()),
            tree_bytes: raw_budget,
        })
        .map_err(|cause| ObserveError::from(Box::new(render_failure(cause))))?;
    let id = observation["observationId"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    match &mut bound.within_pages {
        Some((base, ids)) if *base == kept.base => {
            ids.insert(id);
        }
        _ => bound.within_pages = Some((kept.base.clone(), HashSet::from([id]))),
    }
    let render_ms = driver.now_ms() - started_at;
    let timing = timing(driver, started_at, 0, 0, render_ms);
    let reason = kept.reason.or_else(|| {
        (observation.get("truncated") == Some(&Value::Bool(true))).then_some(DesktopReadReason::Cut)
    });
    let window_title = string(state.get("window_title"))
        .or_else(|| string(state.get("title")))
        .map(str::to_owned);
    Ok(ObserveOutcome {
        value: with_timing(observation, &timing, raw_budget.min(128 * 1024)),
        receipt: read_receipt(reason),
        image: None,
        window_title,
    })
}
