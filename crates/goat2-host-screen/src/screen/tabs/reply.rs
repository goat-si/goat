//! Post-dispatch tab reply shaping, screenshot/observation delivery, site-note reservation, and
//! cell return-byte budget enforcement.

use super::*;

#[allow(clippy::too_many_arguments)] // reason: post-dispatch reply builder forwards dispatch locals across Open/Observe/Screenshot branches
pub(super) async fn build_and_finalize_reply(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    args: &Value,
    tabs: &Mutex<super::super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivery: &mut CallDelivery<'_>,
    ok: OkReply,
    target: Option<(Value, ScreenTabRef)>,
    minted_id: Option<String>,
    shot_options: ShotOptions,
    output: Option<Output>,
    wants_observe_screenshot: bool,
    annotate_marks: bool,
    observe_meta: Option<ObserveMeta>,
    observation_request: Option<ScreenTabRequest>,
    mut sent_capture: Option<SentCapture>,
    effecting: bool,
) -> (Value, bool) {
    let mut pending_site_note: Option<ReservedSiteNote<'_>> = None;
    let effecting = effecting || output.as_ref().is_some_and(|out| out.destination.is_some());
    let mut value = match method {
        TabMethod::Open | TabMethod::SelectTab | TabMethod::ClaimExternalTab => {
            match handle_open_reply(port, thread, ctx, tabs, ok, effecting).await {
                Ok((bound, pending)) => {
                    pending_site_note = pending;
                    bound
                }
                Err(err) => return err,
            }
        }
        TabMethod::Observe => {
            let (minted, tab) = target.expect("observe resolved a tab");
            match handle_observe_reply(
                port,
                thread,
                ctx,
                tabs,
                images,
                ok,
                minted,
                tab,
                minted_id.as_deref(),
                &shot_options,
                wants_observe_screenshot,
                annotate_marks,
                observe_meta,
                observation_request,
            )
            .await
            {
                Ok((obs, pending)) => {
                    pending_site_note = pending;
                    obs
                }
                Err(err) => return err,
            }
        }
        TabMethod::Screenshot => {
            let (_, tab) = target.expect("screenshot resolved a tab");
            let output = output.expect("screenshot options");
            if let Some(hub) = port.cobrowsing() {
                hub.mark_screenshot_observed(thread, tab.tab_id.as_str());
            }
            if !output.full_page {
                if let Some(capture) = sent_capture.take() {
                    capture.replied(tabs, &ok.value, shot_options.region.as_ref());
                }
                if shot_options.region.is_none()
                    && let Some(id) = minted_id.as_deref()
                {
                    update_stored_tab_geometry(
                        tabs,
                        id,
                        &ok.value,
                        TabGeometrySource::FullScreenshot,
                    );
                }
            }
            let mut options = shot_options;
            if ok.value["emulatedViewport"] == true
                && !args.as_object().is_some_and(|a| a.contains_key("detail"))
            {
                options.detail = super::super::image_ingest::ImageDetail::High;
            }
            match deliver(&ok.value, images, ctx, tab.generation, &options, output).await {
                Ok((meta, map)) => {
                    if let Some(map) = map {
                        keep_delivered(tabs, minted_id.as_deref(), map);
                    } else {
                        forget_pictures(&mut tabs.lock().unwrap_or_else(|e| e.into_inner()), &tab);
                    }
                    meta
                }
                Err(error) => return error,
            }
        }
        TabMethod::Logs => {
            let mut logs = json!({});
            for key in ["entries", "next", "dropped", "omitted"] {
                if let Some(field) = ok.value.get(key) {
                    logs[key] = field.clone();
                }
            }
            logs["truncated"] = json!(ok.truncated || ok.value["truncated"] == true);
            logs
        }
        TabMethod::Pdf => match store_pdf(&ok.value, ctx.thread, ctx.cell_id, ctx.call_id) {
            Ok(saved) => saved,
            Err(err) => return (err, false),
        },
        TabMethod::WaitForDownload => finalize_wait_for_download_reply(ok.value).await,
        TabMethod::ExportHar => fit_har(
            ok.value,
            ok.truncated,
            ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES),
        ),
        TabMethod::Network | TabMethod::WsFrames => fit_entries(
            ok.value,
            ok.truncated,
            ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES),
        ),
        TabMethod::ListTabs => {
            if ok.value.is_null() {
                json!({"tabs": []})
            } else {
                ok.value
            }
        }
        TabMethod::ReadPage | TabMethod::Fetch => {
            let mut page = if ok.value.is_null() {
                json!({})
            } else {
                ok.value
            };
            let page_url = verified_url_of(&page).map(str::to_owned);
            let page_site_note = page.get("siteNote").cloned();
            pending_site_note =
                attach_site_note(ctx, &mut page, page_site_note.as_ref(), page_url.as_deref());
            if ok.truncated
                && let Some(obj) = page.as_object_mut()
            {
                obj.insert("truncated".to_owned(), Value::Bool(true));
            }
            truncate_read_page_to_fit(
                &mut page,
                ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES),
            );
            page
        }
        TabMethod::Status | TabMethod::VerifyState | TabMethod::WaitFor => {
            let mut reply = if ok.value.is_null() {
                json!({})
            } else {
                ok.value
            };
            if method == TabMethod::Status {
                let status_url = verified_url_of(&reply).map(str::to_owned);
                let reply_site_note = reply.get("siteNote").cloned();
                pending_site_note = attach_site_note(
                    ctx,
                    &mut reply,
                    reply_site_note.as_ref(),
                    status_url.as_deref(),
                );
            }
            reply
        }
        TabMethod::Evaluate => {
            if ok
                .value
                .as_object()
                .is_some_and(|o| o.contains_key("result"))
            {
                ok.value
            } else {
                json!({"result": ok.value})
            }
        }
        _ => {
            if ok.value.is_null() {
                json!({"sent": true})
            } else {
                ok.value
            }
        }
    };

    finalize_tab_reply(
        ctx,
        method,
        &mut value,
        delivery,
        pending_site_note,
        effecting,
    )
}

async fn handle_open_reply<'a>(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    ctx: &TabCallCtx<'a>,
    tabs: &Mutex<super::super::child::Bindings>,
    ok: OkReply,
    effecting: bool,
) -> Result<(Value, Option<ReservedSiteNote<'a>>), (Value, bool)> {
    let mut reply_value = ok.value;
    // The desktop's open verdict sits beside the tab fields; keep it out of the bound tab and hand it to the
    // verdict below, so a cleanly opened tab reads confirmed.
    let open_verification = reply_value
        .as_object_mut()
        .and_then(|obj| obj.remove("_verification"));
    let has_explicit_site_note = reply_value.get("siteNote").is_some_and(Value::is_string);
    let has_http_url = verified_url_of(&reply_value)
        .and_then(super::super::site_notes::origin_of)
        .is_some();
    // Real desktop ScreenRelay `open` returns only `{ tabRef }` without `url`.
    // Query `status` on the opened/selected tab (bounded by the call's remaining deadline)
    // so site notes bind strictly to the actual post-redirect origin rather than guessing.
    if ctx.site_notes.is_some()
        && !has_http_url
        && !has_explicit_site_note
        && let Some(ref tab_ref) = ok.tab_ref
        && port
            .thread_key(thread)
            .is_some_and(|k| tab_ref.thread_id.as_str() == k.as_str())
        && let Ok(status_reply) = send_and_unwrap(
            port,
            thread,
            ScreenTabRequest::Status {
                tab_ref: tab_ref.clone(),
            },
            ctx.deadline,
            false,
        )
        .await
        && let Some(status_url) = verified_url_of(&status_reply.value)
            .filter(|u| super::super::site_notes::origin_of(u).is_some())
            .map(str::to_owned)
    {
        if let Some(tab_obj) = reply_value.get_mut("tab").and_then(Value::as_object_mut) {
            tab_obj.insert("url".into(), json!(status_url));
        } else if let Some(obj) = reply_value.as_object_mut() {
            obj.insert("url".into(), json!(status_url));
        } else {
            reply_value = json!({ "url": status_url });
        }
    }
    let (mut bound, tab_ref, pending) =
        mint_tab_binding(port, thread, ctx, ok.tab_ref, &reply_value, tabs, effecting)?;
    if let Some(phases) = ctx.cursor_phases {
        let cursor_ref = tab_cursor_ref(ctx, &tab_ref);
        tabs.lock()
            .unwrap()
            .record_cursor_target(cursor_ref.clone());
        let _open_guard = phases.track_with_action(
            &cursor_ref,
            tab_call_key(ctx),
            tab_call_action(TabMethod::Open),
        );
    }
    if let (Some(verification), Some(obj)) = (open_verification, bound.as_object_mut()) {
        obj.insert("_verification".into(), verification);
    }
    Ok((bound, pending))
}

#[allow(clippy::too_many_arguments)] // reason: observe reply coordinates screenshot capture, annotation, long-read caching, and ref guard issuance
async fn handle_observe_reply<'a>(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    ctx: &TabCallCtx<'a>,
    tabs: &Mutex<super::super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    ok: OkReply,
    minted: Value,
    tab: ScreenTabRef,
    minted_id: Option<&str>,
    shot_options: &ShotOptions,
    wants_observe_screenshot: bool,
    annotate_marks: bool,
    observe_meta: Option<ObserveMeta>,
    observation_request: Option<ScreenTabRequest>,
) -> Result<(Value, Option<ReservedSiteNote<'a>>), (Value, bool)> {
    if !ok.value.is_object() {
        return Err((
            refused(
                "invalid_reply",
                "The desktop answered the observation without a page.",
                "Read the tab again.",
            ),
            false,
        ));
    }
    if let Some(id) = minted_id {
        update_stored_tab_geometry(tabs, id, &ok.value, TabGeometrySource::Observe);
    }
    let prev_obs = minted_id.and_then(|id| {
        tabs.lock()
            .unwrap()
            .tabs
            .get(id)
            .and_then(|s| s.last_observation.clone())
    });
    let meta = observe_meta.unwrap_or(ObserveMeta {
        interactive_only: false,
        full_page: true,
        scope: None,
        want_diff: false,
        base_observation_id: None,
        delta_capable: false,
    });
    let mut built = build_observation(
        &ok.value,
        &minted,
        tab.generation,
        ok.truncated,
        &meta,
        prev_obs.as_ref(),
    );
    let mut obs = built.shown.take();
    if let Some(challenge) = ok.value.get("challenge") {
        obs["challenge"] = challenge.clone();
    }
    // Before the picture: an annotated one numbers only the rows that fit beside the note.
    let obs_url = obs
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let pending_site_note =
        attach_site_note(ctx, &mut obs, ok.value.get("siteNote"), obs_url.as_deref());
    if wants_observe_screenshot {
        let region = shot_options.region;
        if annotate_marks && region.is_some() {
            return Err((
                invalid_arg(
                    "An annotated screenshot shows the whole viewport; no picture was taken.",
                    "Call tab.annotatedScreenshot() without crop.",
                ),
                false,
            ));
        }
        let capture = SentCapture::begin(tabs, &tab);
        let shot_reply = match send_and_unwrap(
            port,
            thread,
            ScreenTabRequest::Screenshot {
                full_page: None,
                native_pixels: (shot_options.detail
                    == super::super::image_ingest::ImageDetail::High)
                    .then_some(true),
                tab_ref: tab.clone(),
                region,
                format: shot_options.format,
                quality: shot_options.quality,
                target: None,
                restore: None,
            },
            ctx.deadline,
            false,
        )
        .await
        {
            Ok(reply) => reply,
            Err(err) => {
                capture.failed(tabs, &err.0);
                return Err(err);
            }
        };
        capture.replied(tabs, &shot_reply.value, region.as_ref());
        if region.is_none()
            && let Some(id) = minted_id
        {
            update_stored_tab_geometry(
                tabs,
                id,
                &shot_reply.value,
                TabGeometrySource::FullScreenshot,
            );
        }
        let obs_id = obs["observationId"].as_str().unwrap_or_default().to_owned();
        let shot_value = if annotate_marks {
            let annotation = annotate::Annotation::new(&shot_reply.value, &ok.value);
            let Some((annotated, marks)) = annotation.and_then(|mut annotation| {
                let room = ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES);
                let marked = annotation.numbers();
                annotation.keep(&rows_for_marks(&mut obs, &mut built, &marked, room));
                annotation.draw(&shot_reply.value)
            }) else {
                return Err((
                    refused(
                        "invalid_image",
                        "The capture could not be annotated: the image could not be read, or the page is scrolled and its element positions do not match the picture. No picture is passed off as marked.",
                        "Scroll to the top and take tab.annotatedScreenshot() again, or use tab.observe() with tab.screenshot().",
                    ),
                    false,
                ));
            };
            obs["marks"] = marks;
            annotated
        } else {
            shot_reply.value
        };
        match store_screenshot_image(
            &shot_value,
            images,
            ctx.image_bytes,
            obs_id,
            tab.generation,
            shot_options,
        ) {
            Ok(shot) => {
                obs["image"] = shot.meta;
                keep_delivered(tabs, minted_id, shot.map);
            }
            Err(err) => return Err((err, false)),
        }
    }
    let max_obs_bytes = ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES);
    if fit_built_observation(&mut obs, &mut built, max_obs_bytes)
        && let Some(id) = obs["observationId"].as_str()
    {
        keep_long_read(
            &mut tabs.lock().unwrap_or_else(|e| e.into_inner()).long_reads,
            id,
            built.text.as_ref().clone(),
        );
    }
    built.snapshot.guard = Some(ref_guard::RefGuard::issued(
        observation_request.expect("observe request"),
        &ok.value,
        &obs,
        &built.snapshot,
        prev_obs
            .as_ref()
            .and_then(|previous| previous.guard.as_ref()),
    ));
    let mut table = tabs.lock().unwrap();

    if let Some(id) = minted_id
        && let Some(stored) = table.tabs.get_mut(id)
    {
        stored.last_observation = Some(built.snapshot);
    }
    if let Some(hub) = port.cobrowsing() {
        hub.mark_observed(thread, tab.tab_id.as_str());
    }
    Ok((obs, pending_site_note))
}

fn finalize_tab_reply(
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    value: &mut Value,
    delivery: &mut CallDelivery<'_>,
    mut pending_site_note: Option<ReservedSiteNote<'_>>,
    effecting: bool,
) -> (Value, bool) {
    let (verdict, evidence) = classify_browser_action_outcome(method, value);
    auth_wall::annotate(method, value);

    // Host backstop: non-observe replies (or an observe envelope that cannot fit even after
    // truncation) over the cell's return limit are refused; an effect stays possibly landed.
    // Measure the exact `{"v": value, ...}` result object checked by the cell protocol.
    // If an advisory host-attached siteNote is what pushed the reply over budget, drop the note
    // instead of failing the call and leave it undelivered for a later call with enough budget.
    let mut result_payload = json!({"v": value});
    if let Some(c) = verdict {
        result_payload["c"] = json!(c);
        result_payload["e"] = json!(evidence);
    }
    let mut size = json_byte_len(&result_payload);
    if size > ctx.return_bytes
        && pending_site_note.is_some()
        && let Some(obj) = result_payload.get_mut("v").and_then(Value::as_object_mut)
    {
        obj.remove("siteNote");
        drop(pending_site_note.take());
        size = json_byte_len(&result_payload);
    }
    if size > ctx.return_bytes
        && let Some(obj) = result_payload.get_mut("v").and_then(Value::as_object_mut)
        && obj.remove("authWall").is_some()
    {
        size = json_byte_len(&result_payload);
    }
    if size > ctx.return_bytes {
        let body = if effecting {
            possibly_landed(
                "reply_too_large",
                "The tab reply exceeded the cell's return limit.",
                "Observe the tab before retrying.",
            )
        } else {
            refused(
                "reply_too_large",
                "The tab reply exceeded the cell's return limit.",
                "Raise the cell's returnBytes limit or read less.",
            )
        };
        return (body, effecting);
    }
    if let Some(mut pending) = pending_site_note.take()
        && result_payload["v"]
            .get("siteNote")
            .is_some_and(Value::is_string)
    {
        delivery.delivered_site_note_origins.push(pending.disarm());
    }
    // A dispatch receipt proves only that the desktop sent the input, never that the page
    // observably changed; omit `c` so the prelude honestly reports `verdict: "unverifiable"`.
    (json!({"result": result_payload}), effecting)
}
