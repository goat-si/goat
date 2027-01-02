//! Screen relay and live-view preview/control frame dispatch.

use super::super::*;
use goat2_contracts::{
    CommandValue, LiveAccessMode, LiveViewRemoteGuardAction, LiveViewRemoteState,
    PreviewFrameSurface,
};
use goat2_host_kit::live_access::LiveAccessTicket;

fn with_screen_relay(cx: &FrameCx<'_>, apply: impl FnOnce(&crate::screen::relay::TabRelay, u64)) {
    match (cx.app.host.screen_relay(), cx.relay_seq) {
        (Some(relay), Some(seq)) => apply(&relay, seq),
        _ => error(
            cx.tx,
            None,
            None,
            "not_authorized",
            "this connection is not the attached screen relay",
        ),
    }
}

fn has_preview_sub(
    counts: &PreviewSubCounts,
    thread_id: &ThreadId,
    surface: PreviewFrameSurface,
) -> bool {
    counts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|((tid, surf), count)| tid == thread_id && *surf == surface && *count > 0)
}

fn require_desktop_preview(
    cx: &FrameCx<'_>,
    thread_id: &ThreadId,
    surface: PreviewFrameSurface,
    req_id: String,
    message: &'static str,
) -> Option<String> {
    if surface == PreviewFrameSurface::Desktop
        && !has_preview_sub(cx.preview_sub_counts, thread_id, surface)
    {
        send(
            cx.tx,
            HostFrame::command_err(req_id, live_view_control_err("not_available", message)),
        );
        return None;
    }
    Some(req_id)
}

fn admit_live_control(
    cx: &FrameCx<'_>,
    surface: PreviewFrameSurface,
    req_id: String,
) -> Option<(String, Option<LiveAccessTicket>)> {
    if cx.phone.is_none() {
        return Some((req_id, None));
    }
    match live_access::admit(cx.app.host.as_ref(), surface, LiveAccessMode::Control) {
        Ok(ticket) => Some((req_id, ticket)),
        Err(denied) => {
            send(
                cx.tx,
                HostFrame::command_err(req_id, live_access::denied_error(denied)),
            );
            None
        }
    }
}

/// Handles screen-relay and live-view frames; returns `Some(frame)` for other frames.
pub(super) async fn try_dispatch(frame: ClientFrame, cx: &mut FrameCx<'_>) -> Option<ClientFrame> {
    match frame {
        ClientFrame::ScreenTabReply { id, outcome } => {
            with_screen_relay(cx, |relay, seq| {
                relay.reply(seq, &id, outcome);
            });
        }
        ClientFrame::PermissionGuideReply { id, outcome } => {
            with_screen_relay(cx, |relay, seq| {
                relay.guide_reply(seq, &id, outcome);
            });
        }
        ClientFrame::ScreenTabEvent {
            thread_key,
            tab_ref,
            kind,
            reset,
            controller,
            title,
            url,
            ..
        } => {
            with_screen_relay(cx, |relay, seq| {
                relay.event_with_metadata(
                    seq,
                    &thread_key,
                    &tab_ref,
                    &kind,
                    reset.as_ref(),
                    controller.as_ref(),
                    title.as_deref().zip(url.as_deref()),
                );
            });
        }
        ClientFrame::ScreenTabFavicon {
            thread_key,
            tab_id,
            origin,
            data_url,
        } => {
            with_screen_relay(cx, |relay, _seq| {
                relay.record_tab_favicon(thread_key.as_str(), &tab_id, &origin, data_url.as_str());
            });
        }
        ClientFrame::SubscribePreviewFrames {
            sub_id,
            thread_id,
            machine: _,
            surface,
            tab_id,
            bundle_id,
            target,
            max_width,
            frame_interval_ms,
            frame_cap,
        } => {
            cx.subs.remove(&sub_id);
            let effective_surface = surface.unwrap_or(PreviewFrameSurface::Desktop);
            if cx.phone.is_some()
                && let Err(denied) = live_access::admit(
                    cx.app.host.as_ref(),
                    effective_surface,
                    LiveAccessMode::View,
                )
            {
                error(cx.tx, Some(sub_id), None, denied.reason(), denied.message());
                return None;
            }
            if !preview_connection_has_room(cx.preview_sub_counts) {
                error(
                    cx.tx,
                    Some(sub_id),
                    None,
                    PREVIEW_VIEWER_LIMIT,
                    PREVIEW_CONNECTION_LIMIT_MESSAGE,
                );
                return None;
            }
            let Some(host_slot) = PreviewHostSlot::acquire() else {
                error(
                    cx.tx,
                    Some(sub_id),
                    None,
                    PREVIEW_VIEWER_LIMIT,
                    PREVIEW_HOST_LIMIT_MESSAGE,
                );
                return None;
            };
            let guard_tid = thread_id.clone();
            if let Some(sub) = subscribe_preview_frames(
                &cx.app.host,
                cx.tx,
                sub_id.clone(),
                thread_id,
                surface,
                tab_id,
                bundle_id,
                target,
                max_width,
                frame_interval_ms,
                frame_cap,
            ) {
                let mut counts = cx
                    .preview_sub_counts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some((_, count)) = counts
                    .iter_mut()
                    .find(|((tid, surf), _)| *tid == guard_tid && *surf == effective_surface)
                {
                    *count += 1;
                } else {
                    counts.insert((guard_tid.clone(), effective_surface), 1);
                }
                drop(counts);
                let sub = sub.with_preview_guard(PreviewSubGuard {
                    counts: Arc::clone(cx.preview_sub_counts),
                    queue: Arc::clone(cx.live_view_queue),
                    thread_id: guard_tid,
                    surface: effective_surface,
                    _host_slot: host_slot,
                });
                cx.subs.insert(sub_id, sub);
            }
        }
        ClientFrame::LiveViewTakeControl {
            req_id,
            client_request_id: _,
            thread_id,
            machine: _,
            surface,
            tab_id,
        } => {
            let req_id = require_desktop_preview(
                cx,
                &thread_id,
                surface,
                req_id,
                "Open desktop live view before taking control.",
            )?;
            let (req_id, ticket) = admit_live_control(cx, surface, req_id)?;
            cx.live_view_queue.enqueue_take(
                req_id,
                ticket,
                Arc::clone(cx.conn_alive),
                thread_id,
                surface,
                tab_id,
            );
        }
        ClientFrame::LiveViewReleaseControl {
            req_id,
            client_request_id: _,
            thread_id,
            machine: _,
            surface,
            tab_id,
        } => {
            cx.live_view_queue
                .enqueue_release(req_id, thread_id, surface, tab_id);
        }
        ClientFrame::LiveViewInput {
            req_id,
            thread_id,
            machine: _,
            surface,
            tab_id,
            event,
        } => {
            let req_id = require_desktop_preview(
                cx,
                &thread_id,
                surface,
                req_id,
                "Open desktop live view before sending input.",
            )?;
            let (req_id, ticket) = admit_live_control(cx, surface, req_id)?;
            cx.live_view_queue
                .enqueue_input(req_id, ticket, thread_id, surface, tab_id, event);
        }
        ClientFrame::LiveViewNavigate {
            req_id,
            client_request_id: _,
            thread_id,
            machine: _,
            tab_id,
            url,
            open_new_tab,
        } => {
            let (req_id, ticket) = admit_live_control(cx, PreviewFrameSurface::Browser, req_id)?;
            cx.live_view_queue
                .spawn_navigate(live_view_control::SpawnNavigateRequest {
                    req_id,
                    ticket,
                    conn_alive: Arc::clone(cx.conn_alive),
                    thread_id,
                    tab_id,
                    url,
                    open_new_tab: open_new_tab.unwrap_or(false),
                });
        }
        ClientFrame::LiveViewCloseTab {
            req_id,
            client_request_id: _,
            thread_id,
            machine: _,
            tab_id,
        } => {
            let (req_id, ticket) = admit_live_control(cx, PreviewFrameSurface::Browser, req_id)?;
            // A phone's own grant is re-checked while the close runs.
            let grant = cx.phone.as_ref().map(|session| {
                Arc::new(session.scope_check("orchestration:operate"))
                    as Arc<dyn Fn() -> bool + Send + Sync>
            });
            cx.live_view_queue
                .spawn_close_tab(live_view_control::SpawnCloseTabRequest {
                    req_id,
                    ticket,
                    grant,
                    thread_id,
                    tab_id,
                });
        }
        ClientFrame::LiveViewRemoteGuard {
            req_id,
            client_request_id: _,
            action,
        } => {
            if cx.phone.is_some() {
                send(
                    cx.tx,
                    HostFrame::command_err(
                        req_id,
                        live_view_control_err(
                            "not_allowed",
                            "Only the person at this machine can pause or cut remote viewers.",
                        ),
                    ),
                );
                return None;
            }
            let state = match cx.app.host.browser_preview_frames() {
                None => LiveViewRemoteState::default(),
                Some(hub) => match action {
                    LiveViewRemoteGuardAction::Status => hub.remote_state(),
                    LiveViewRemoteGuardAction::Pause => hub.set_remote_paused(true).await,
                    LiveViewRemoteGuardAction::Resume => hub.set_remote_paused(false).await,
                    LiveViewRemoteGuardAction::Cut => hub.cut_remote(),
                },
            };
            send(
                cx.tx,
                HostFrame::command_ok(
                    req_id,
                    CommandValue {
                        live_view_remote: Some(Box::new(state)),
                        ..Default::default()
                    },
                ),
            );
        }
        other => return Some(other),
    }
    None
}
