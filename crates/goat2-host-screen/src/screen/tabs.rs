//! Screen-cell tab calls routed through the desktop relay ([super::relay::TabPort]).
//!
//! The host keeps its own table of the tab targetRefs it minted for the current turn: a call
//! whose ref is not one of them (another turn, another thread, a forged or edited ref) is
//! refused before anything is sent. Only a refusal says nothing was sent; a request the desktop
//! did not answer may have landed and is never replayed.
use super::app_port::AppImage;
use super::lanes::TabLane;
use super::relay::{TabPort, TabSend};
use crate::cursor::{
    CallKey, CursorHideReason, ScreenCursorPhases, ScreenTargetKind, ScreenTargetRef,
};
use crate::screen::shot_options::ShotOptions;
use base64::Engine as _;
use goat2_contracts::AgentCursorPoint;
use goat2_contracts::screen_relay::{
    ScreenRelayFilePath, ScreenRelayKey, ScreenRelaySecretValue, ScreenRelaySelector,
    ScreenRelayShortText, ScreenRelayTabId, ScreenRelayText, ScreenRelayUrl, ScreenTabCondition,
    ScreenTabCoordinateSpace, ScreenTabElementRef, ScreenTabHistoryDirection, ScreenTabLoadState,
    ScreenTabModifier, ScreenTabMouseButton, ScreenTabObserveLimits, ScreenTabOutcome,
    ScreenTabPoint, ScreenTabReadFormat, ScreenTabReceiptKind, ScreenTabRef, ScreenTabRequest,
    ScreenTabSecretFillKind, ScreenTabTarget, ScreenTabTextSelection,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use tokio::time::Instant;

pub(in crate::screen) mod agent_url;
mod annotate;
mod args;
pub mod auth_diagnostics;
mod auth_wall;
pub(crate) use auth_wall::dialog_page_refusal;
pub(in crate::screen) use auth_wall::is_payment_page_url;
mod batch;
pub(crate) use batch::preflight_batch_budget_info;
mod binding;
mod blocked_host;
mod cookie_guard;
mod download_receipt;
pub(crate) use self::cookie_guard::is_blocked_cookie_evaluate_expression;
pub(crate) use self::leapfrog_args::route_host_blocked;
mod cursor;
mod images;
pub(crate) use images::jpeg_dimensions;
mod inspect_args;
mod leapfrog_args;
mod method;
mod observation;
mod observe_budget;
mod pace;
mod ref_guard;
mod relay_send;
mod reply;
mod request_input;
mod request_page;
mod request_tab;
mod secret_fill;
mod shot_map;
mod site_note_call;
mod types;
use self::args::*;
pub(in crate::screen) use self::binding::named_tab;
#[cfg(test)]
pub(super) use self::binding::seed_tab_for_child_test;
use self::binding::*;
use self::cursor::*;
use self::download_receipt::{finalize_wait_for_download_reply, wait_for_download_request};
use self::images::*;
pub(in crate::screen) use self::inspect_args::reset_cell_emulation;
use self::inspect_args::*;
pub(in crate::screen) use self::leapfrog_args::reset_cell_routes;
use self::leapfrog_args::*;
pub(super) use self::method::TabMethod;
use self::observation::*;
use self::observe_budget::*;
use self::relay_send::*;
use self::reply::build_and_finalize_reply;
use self::request_input::input_request;
use self::request_page::page_request;
use self::request_tab::lifecycle_request;
use self::secret_fill::*;
pub(in crate::screen) use self::shot_map::TabScale;
use self::shot_map::{CaptureFrame, SentCapture, ShotMap, keep_delivered, map_call_points};
use self::site_note_call::*;
use self::types::*;
pub(in crate::screen) use self::types::{
    StoredTab, TabCallCtx, TabCallReply, TabClipboardPaste, is_tab_target,
};

pub(super) fn clear_address(page: &Value) -> bool {
    verified_url_of(page).is_some_and(|url| {
        url::Url::parse(url).is_ok()
            && auth_wall::classify(url) != Some(auth_wall::HumanOnlyPage::BotChallenge)
    })
}

/// One host/relayed tab call. Returns the reply body, landing flag, and any reserved site-note
/// delivery origins awaiting frame write confirmation.
pub(super) async fn call_with_delivery<'a>(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &'a Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    clipboard_paste: TabClipboardPaste<'a>,
) -> TabCallReply<'a> {
    let mut delivery = CallDelivery {
        mutation: ref_guard::PendingMutation::new(tabs),
        clipboard_paste,
        delivered_site_note_origins: Vec::new(),
    };
    let (body, may_have_landed) =
        call_impl(port, ctx, method, frame, tabs, images, &mut delivery).await;
    TabCallReply {
        mutation: Some(delivery.mutation),
        body,
        may_have_landed,
        delivered_site_note_origins: delivery.delivered_site_note_origins,
    }
}

#[cfg(test)]
pub(super) async fn call(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
) -> (Value, bool) {
    let r = call_with_delivery(
        port,
        ctx,
        method,
        frame,
        tabs,
        images,
        TabClipboardPaste::NotPaste,
    )
    .await;
    r.mutation.unwrap().delivered();
    (r.body, r.may_have_landed)
}

async fn call_impl(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivery: &mut CallDelivery<'_>,
) -> (Value, bool) {
    if method == TabMethod::Batch {
        return batch::execute_batch(port, ctx, frame, tabs, images, delivery).await;
    }
    call_single_step(port, ctx, method, frame, tabs, images, delivery).await
}

tokio::task_local! { pub(super) static ACTING: bool; }

async fn call_single_step(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivery: &mut CallDelivery<'_>,
) -> (Value, bool) {
    // The cell can ask for an earlier end of a call, to have time left for what it does after it.
    let limit = first_arg(frame)["limitMs"].as_u64().unwrap_or(u64::MAX);
    let ends = Instant::now().checked_add(std::time::Duration::from_millis(limit));
    let ctx = &TabCallCtx {
        deadline: ends.map_or(ctx.deadline, |ends| ends.min(ctx.deadline)),
        ..*ctx
    };
    if let Some(refusal) = pace::before(method, frame, ctx.deadline) {
        return (refusal, false);
    }
    let step = dispatch_step(port, ctx, method, frame, tabs, images, delivery);
    let result = ACTING
        .scope(auth_wall::challenge_blocks(method), step)
        .await;
    delivery.mutation.answered(method, frame, &result.0);
    pace::after(method, frame, result.1, ctx.deadline).await;
    result
}

async fn dispatch_step(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivery: &mut CallDelivery<'_>,
) -> (Value, bool) {
    // A person turned agent browser use off (Settings switch or the browser skill): refuse before
    // touching the tab table, site notes or any browser. Read live, so a mid-cell change applies
    // to the next call.
    let policy = ctx.browser_policy.browser_policy();
    if !policy.allows_agents() {
        return (browser_disabled(policy), false);
    }
    let args = first_arg(frame);
    // The tab this call names, resolved only from the host's own table.
    let resolve = || -> Option<(Value, ScreenTabRef, Option<String>)> {
        let target = frame.get("targetRef")?;
        if args.get("targetRef") != Some(target) {
            return None;
        }
        let table = tabs.lock().unwrap();
        if table.turn != ctx.turn_id {
            return None;
        }
        let stored = table.tabs.get(target.get("id")?.as_str()?)?;
        (stored.minted == *target).then(|| {
            (
                stored.minted.clone(),
                stored.tab.clone(),
                stored.last_url.clone(),
            )
        })
    };
    let stale = || {
        refused(
            "stale_reference",
            "The tab target is no longer valid; nothing was sent.",
            "Open the tab again with screen.openTab({url}) in this turn.",
        )
    };
    // Pixels of a delivered screenshot become pixels of the newest capture once, before anything
    // reads the arguments.
    let mapped = match resolve() {
        None => None,
        Some((minted, tab_ref, _)) => match map_call_points(&args, tabs, &minted, &tab_ref) {
            Ok(mapped) => mapped,
            Err(refusal) => return (refusal, false),
        },
    };
    let args = mapped.as_ref().unwrap_or(&args);
    if matches!(method, TabMethod::ReadSiteNote | TabMethod::WriteSiteNote) {
        let Some((_minted, _tab_ref, stored_url)) = resolve() else {
            return (stale(), false);
        };
        return handle_site_note_call(ctx, method, args, stored_url.as_deref());
    }
    let Some(port) = port else {
        return (unavailable(), false);
    };
    if !port.enabled() {
        return (
            refused(
                "browser_unavailable",
                "Desktop tab automation is switched off on this host; nothing was sent.",
                "Tab automation is switched off on this host (GOAT2_SCREEN_RELAY=0); report the blocker and hand rendering to a GOAT browser worker.",
            ),
            false,
        );
    }
    let thread = goat2_contracts::ThreadId::new(ctx.thread);
    let url = || {
        args.get("url")
            .and_then(Value::as_str)
            .and_then(ScreenRelayUrl::new)
    };
    let bad_url = || {
        invalid_arg(
            "A url of 1 to 8192 characters without control characters is needed; nothing was sent.",
            "Pass a full url, for example http://localhost:3000.",
        )
    };
    let wants_observe_screenshot =
        method == TabMethod::Observe && args.get("screenshot") == Some(&Value::Bool(true));
    let shot_options = match (method, args.get("shot")) {
        (TabMethod::Screenshot, _) => parse_shot(args),
        (_, Some(shot)) if wants_observe_screenshot => parse_shot(shot),
        _ => Ok(ShotOptions::default()),
    };
    let shot_options = match shot_options {
        Ok(options) => options,
        Err(refusal) => return (refusal, false),
    };

    let output = if method == TabMethod::Screenshot {
        match Output::parse(args, &shot_options) {
            Ok(out) => Some(out),
            Err(error) => return (error, false),
        }
    } else {
        None
    };
    if matches!(
        method,
        TabMethod::FillSecret
            | TabMethod::FillLogin
            | TabMethod::FillCard
            | TabMethod::FillOneTimeCode
    ) {
        let Some((minted, tab_ref, stored_url)) = resolve() else {
            return (stale(), false);
        };
        if let Some(url) = stored_url.filter(|url| {
            goat2_contracts::blocked_browser_hosts::url_is_blocked(url, &policy.blocked_hosts)
        }) {
            return (blocked_host::blocked(&url, &policy.blocked_hosts), false);
        }
        let cobrowsing_start_turn = match ref_guard::cobrowsing_precheck(
            port,
            &thread,
            &tab_ref,
            method,
            args,
            ctx.deadline,
        )
        .await
        {
            Ok(turn) => turn,
            Err(error) => return (error, false),
        };
        if let Some(id) = minted["id"].as_str()
            && let Err(error) =
                ref_guard::verify(tabs, id, method, args, port, &thread, ctx.deadline).await
        {
            return (error, false);
        }
        let _secret_cursor_guard = ctx.cursor_phases.map(|phases| {
            let cursor_ref = tab_cursor_ref(ctx, &tab_ref);
            tabs.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .record_cursor_target(cursor_ref.clone());
            phases.track_with_action(
                &cursor_ref,
                tab_call_key(ctx),
                Some(goat2_contracts::AgentCursorAction::Typing),
            )
        });
        let host_snapshot = {
            let table = tabs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let id = minted.get("id").and_then(Value::as_str);
            id.and_then(|id| table.tabs.get(id)?.last_observation.as_ref())
                .map(HostTabSnapshot::of)
        };
        delivery.mutation.arm(&tab_ref);
        let fill_fut = handle_secret_fill(
            port,
            ctx,
            &thread,
            method,
            args,
            tab_ref.clone(),
            host_snapshot.as_ref(),
        );
        if let (Some(hub), Some(start_turn)) = (port.cobrowsing(), cobrowsing_start_turn) {
            tokio::select! {
                res = fill_fut => return res,
                () = hub.wait_turn_advanced(&thread, tab_ref.tab_id.as_str(), start_turn) => {
                    let mut body = refused(
                        crate::screen::cobrowsing::CODE_CONTROL_PAUSED,
                        "The person took control of this browser tab while the fill was running.",
                        refusal_step(crate::screen::cobrowsing::CODE_CONTROL_PAUSED),
                    );
                    if let Some(err) = body.get_mut("error").and_then(Value::as_object_mut) {
                        err.insert("effectStarted".into(), Value::Bool(true));
                        err.insert("nothingSent".into(), Value::Bool(false));
                        err.insert("safety".into(), json!({ "possibleCommit": true }));
                    }
                    return (body, true);
                }
            }
        }
        return fill_fut.await;
    }

    let mut observe_meta: Option<ObserveMeta> = None;
    let mut annotate_marks = false;
    let mut staged_upload_roots: Option<Vec<std::path::PathBuf>> = None;
    let mut staged_upload_dirs: Vec<super::upload_guard::StagedUploadDir> = Vec::new();

    use TabMethod::*;
    let (request, target) = match method {
        Open | ListTabs | ClaimExternalTab | SelectTab => {
            match lifecycle_request(method, args, ctx, tabs, &url, &bad_url) {
                Ok(request) => (request, None),
                Err(reply) => return reply,
            }
        }
        _ => {
            let Some((minted, tab_ref, _)) = resolve() else {
                return (stale(), false);
            };
            let input = match method {
                Navigate | Back | Forward | Close | Observe | Logs => true,
                Click | RightClick | Hover | TypeText | Paste | PressKey | Scroll => true,
                SetValue | Drag | SelectText | VerifyState | WaitFor => true,
                Screenshot | Claim | Keep | Reload | Status | ReadPage | Fetch | Select => false,
                Emulate | Network | WsFrames | Analyze | WaitForFunction | WaitForDownload
                | DomSettle => false,
                Pdf | ExportHar | Route | Unroute | ClearStorage | Evaluate | Dialog | Upload => {
                    false
                }
                Open | ListTabs | SelectTab | ClaimExternalTab | FillSecret | FillLogin
                | FillCard | FillOneTimeCode | ReadSiteNote | WriteSiteNote | Batch => {
                    unreachable!("handled above")
                }
            };
            let built = if input {
                input_request(
                    method,
                    args,
                    ctx,
                    &tab_ref,
                    &url,
                    &bad_url,
                    wants_observe_screenshot,
                    &mut annotate_marks,
                    &mut observe_meta,
                )
            } else {
                page_request(
                    method,
                    args,
                    ctx,
                    &tab_ref,
                    &bad_url,
                    tabs,
                    &mut staged_upload_roots,
                    &mut staged_upload_dirs,
                )
            };
            match built {
                Ok(request) => (request, Some((minted, tab_ref))),
                Err(reply) => return reply,
            }
        }
    };
    // Track 6A-2: a URL this call would load, or the page the tab was last seen on, is blocked.
    let mut tab_url = target.as_ref().and_then(|_| resolve()?.2);
    // Part 4-2: a call that could act on the page, or any call on a tab last seen on a tier A page, first learns the
    // current page when a navigation left it unknown.
    if let Some((minted, tab_ref)) = target.as_ref()
        && auth_wall::needs_current_page(method, tab_url.as_deref())
    {
        match auth_wall::current_page_url(port, &thread, ctx.deadline, tabs, minted, tab_ref).await
        {
            Ok(Some(current)) => tab_url = Some(current),
            Ok(None) => {}
            Err(reply) => return reply,
        }
    }
    if let Some(refusal) =
        blocked_host::refusal(&policy.blocked_hosts, &request, tab_url.as_deref())
            .or_else(|| blocked_host::protected_storage_refusal(&request, tab_url.as_deref()))
    {
        return (refusal, false);
    }
    // Part 4-2: a URL out of its plain form, a tier A page (extension store, password vault), or input on a page only
    // the person acts on (sign-in, bot challenge, payment).
    if let Some(refusal) = agent_url::refusal(&request, tab_url.as_deref(), &policy.blocked_hosts)
        .or_else(|| auth_wall::guard(method, tab_url.as_deref(), &target.as_ref()?.1))
    {
        return (refusal, false);
    }
    let navigate_target = match &request {
        ScreenTabRequest::Navigate { url, .. } => Some(agent_url::normalized(url.as_str())),
        _ => None,
    };

    let minted_id = target
        .as_ref()
        .and_then(|(minted, _)| minted.get("id").and_then(Value::as_str).map(str::to_owned));
    let cobrowsing_start_turn = if let Some((_, tab_ref)) = target.as_ref() {
        match ref_guard::cobrowsing_precheck(port, &thread, tab_ref, method, args, ctx.deadline)
            .await
        {
            Ok(turn) => turn,
            Err(error) => return (error, false),
        }
    } else {
        None
    };
    if let Some(id) = minted_id.as_deref()
        && let Err(error) =
            ref_guard::verify(tabs, id, method, args, port, &thread, ctx.deadline).await
    {
        return (error, false);
    }
    let observation_request = (method == TabMethod::Observe).then(|| request.clone());
    let cursor_target = target
        .as_ref()
        .map(|(_, tab_ref)| tab_cursor_ref(ctx, tab_ref));
    let _cursor_guard = match (ctx.cursor_phases, cursor_target.as_ref()) {
        (Some(phases), Some(cursor_ref)) => {
            tabs.lock()
                .unwrap()
                .record_cursor_target(cursor_ref.clone());
            let guard =
                phases.track_with_action(cursor_ref, tab_call_key(ctx), tab_call_action(method));
            emit_tab_action_cursor(
                phases,
                cursor_ref,
                method,
                &request,
                tabs,
                minted_id.as_deref(),
            );
            Some(guard)
        }
        _ => None,
    };

    if let TabClipboardPaste::Paste(engine) = delivery.clipboard_paste {
        let still_owned = match engine {
            Some(app) => app.cell_owns_clipboard(&thread, ctx.cell_id).await,
            None => false,
        };
        if !still_owned {
            return (
                json!({"error": super::child::tab_call::clipboard_paste_blocked_error()}),
                false,
            );
        }
    }
    let effecting = method.effecting();
    let effective_upload_roots = staged_upload_roots.as_deref().unwrap_or(ctx.upload_roots);
    let sent_capture = target
        .as_ref()
        .filter(|_| method == TabMethod::Screenshot)
        .map(|(_, tab_ref)| SentCapture::begin(tabs, tab_ref));
    // At the dispatch boundary, remember a possible script override even on
    // cancellation. A definitive refusal below can retire only this new one.
    let added_override = match &request {
        ScreenTabRequest::Emulate { emulation, tab_ref } if !emulation.is_reset() => {
            note_emulated(tabs, tab_ref, emulation)
        }
        _ => false,
    };
    if effecting && let Some((_, tab)) = target.as_ref() {
        delivery.mutation.arm(tab);
    }
    let send_fut = send_and_unwrap_with_upload_roots(
        port,
        &thread,
        request,
        ctx.deadline,
        effecting,
        effective_upload_roots,
    );
    let send_result = if let (Some(hub), Some((_, tab_ref)), Some(start_turn)) =
        (port.cobrowsing(), target.as_ref(), cobrowsing_start_turn)
    {
        tokio::select! {
            biased;
            () = hub.wait_turn_advanced(&thread, tab_ref.tab_id.as_str(), start_turn) => {
                // Human took control mid-flight: abort this in-flight agent call immediately.
                let code = crate::screen::cobrowsing::CODE_CONTROL_PAUSED;
                let mut body = if effecting {
                    possibly_landed(
                        code,
                        "The person took control of this browser tab while the action was in flight.",
                        refusal_step(code),
                    )
                } else {
                    refused(
                        code,
                        "The person took control of this browser tab while the read was in flight.",
                        refusal_step(code),
                    )
                };
                if let Some(err) = body.get_mut("error").and_then(Value::as_object_mut) {
                    err.insert("retryable".into(), Value::Bool(true));
                }
                Err((body, effecting))
            }
            res = send_fut => res,
        }
    } else {
        send_fut.await
    };
    let ok = match send_result {
        Ok(reply) => reply,
        Err(mut err) => {
            if method == TabMethod::DomSettle {
                explain_settle_refusal(&mut err.0);
            }
            if added_override
                && !err.1
                && let Some((_, tab)) = target.as_ref()
            {
                tabs.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .script_overrides
                    .remove(tab.tab_id.as_str());
            }
            if let Some(capture) = sent_capture {
                capture.failed(tabs, &err.0);
            }
            if let (Some(phases), Some(cursor_ref)) = (ctx.cursor_phases, cursor_target.as_ref()) {
                match err
                    .0
                    .get("error")
                    .and_then(|e| e.get("code"))
                    .and_then(Value::as_str)
                {
                    Some("user_in_control" | "not_in_control" | "browser_control_paused") => {
                        phases.paused(cursor_ref, CursorHideReason::Takeover);
                    }
                    Some("tab_closed") => {
                        phases.ended(cursor_ref, CursorHideReason::Ended);
                    }
                    _ => {}
                }
            }
            return err;
        }
    };

    if method == TabMethod::Emulate
        && args["reset"] == true
        && ok.value["clearPending"] != true
        && let Some((_, tab)) = target.as_ref()
    {
        note_reset(tabs, tab);
    }
    if !staged_upload_dirs.is_empty()
        && let Some(id) = minted_id.as_deref()
        && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
    {
        stored.staged_uploads.extend(staged_upload_dirs);
        // Bound retained staging dirs per tab to avoid unbounded disk accumulation.
        if stored.staged_uploads.len() > 64 {
            let excess = stored.staged_uploads.len() - 64;
            stored.staged_uploads.drain(..excess);
        }
    }

    if method == TabMethod::Close
        && let Some(id) = minted_id.as_deref()
        && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
    {
        stored.staged_uploads.clear();
    }
    if method == TabMethod::Close
        && let (Some(phases), Some(cursor_ref)) = (ctx.cursor_phases, cursor_target.as_ref())
    {
        phases.ended(cursor_ref, CursorHideReason::Ended);
    } else if let (Some(phases), Some(cursor_ref)) = (ctx.cursor_phases, cursor_target.as_ref()) {
        let viewport = minted_id
            .as_deref()
            .and_then(|id| tabs.lock().unwrap().tabs.get(id).and_then(|s| s.viewport));
        if let Some(reply_point) = extract_reply_cursor_point(&ok.value, viewport) {
            if let Some(id) = minted_id.as_deref()
                && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
            {
                stored.last_point = Some(reply_point);
            }
            phases.pointed_with_meta(
                cursor_ref,
                reply_point,
                method != TabMethod::Hover,
                crate::cursor::CursorPointMeta {
                    action: tab_call_action(method),
                    target_bounds: None,
                    swipe_trail: None,
                },
            );
        }
    }

    if !matches!(
        method,
        TabMethod::Open | TabMethod::SelectTab | TabMethod::ClaimExternalTab | TabMethod::Fetch
    ) && let Some(verified_url) = verified_url_of(&ok.value).map(str::to_owned)
    {
        if let Some(id) = minted_id.as_deref()
            && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
        {
            stored.last_url = Some(verified_url.clone());
            stored.url_stale = false;
        }
        if let Some(store) = ctx.site_notes {
            store.record_visit(ctx.thread, &verified_url);
        }
    } else if auth_wall::may_navigate(method)
        && let Some(id) = minted_id.as_deref()
        && let Some(stored) = tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tabs
            .get_mut(id)
    {
        // The desktop's navigate, history and click replies carry no URL: keep where a navigate was headed, and ask
        // the browser before the next call that could act on the page.
        if let Some(target) = navigate_target {
            stored.last_url = Some(target);
        }
        stored.url_stale = true;
    }
    if let Some(withheld) = agent_url::withheld_read(method, &ok.value) {
        return (withheld, false);
    }

    build_and_finalize_reply(
        port,
        &thread,
        ctx,
        method,
        args,
        tabs,
        images,
        delivery,
        ok,
        target,
        minted_id,
        shot_options,
        output,
        wants_observe_screenshot,
        annotate_marks,
        observe_meta,
        observation_request,
        sent_capture,
        effecting,
    )
    .await
}

#[cfg(test)]
mod live_retro_tests;
#[cfg(test)]
mod shot_browser_tests;
#[cfg(test)]
mod tests;
