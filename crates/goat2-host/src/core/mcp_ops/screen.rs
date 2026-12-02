//! MCP `screen_run` handler, thumbnail persistence, and image attachment helpers.

use goat2_contracts::{ItemId, LogEvent, ThreadId};
use serde_json::json;

use super::helpers::{collect_strings, err, internal};
use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::util::new_id;

impl Host {
    async fn screen_run_owned(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        let guard = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(error) => return *error,
        };
        if !screen_capable {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "screen_engine_not_ready",
                "This engine cannot run screen cells yet.",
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
        // Some engines allow MCP calls before start_turn answers. The run id is a stable,
        // host-issued fallback until the native turn id becomes available; it is never supplied
        // by the caller and does not grant authority.
        let turn_id = runtime
            .screen_turn_id
            .clone()
            .unwrap_or_else(|| caller.run_id.to_string());
        let ticket = match self.inner.screen.admit(caller.thread_id.as_str()) {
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
        let landed_calls = ticket.landed_calls();
        let held_images = ticket.images();
        let cell_actions = ticket.actions();
        let cell_id = new_id("cell");
        let started = std::time::Instant::now();
        let started_at = crate::util::now_rfc3339();
        let wall = args
            .limits
            .as_ref()
            .and_then(|l| l.cell_wall_ms)
            .unwrap_or(goat2_contracts::SCREEN_CELL_WALL_MS);
        let limits =
            serde_json::to_value(args.limits.unwrap_or_default()).expect("screen limits serialize");
        let outcome = self
            .inner
            .screen
            .run(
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
                },
            )
            .await;
        let (frame, waited, reset) = match outcome {
            Ok(result) => (result.frame, result.waited, result.context_reset),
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
                        crate::screen::supervisor::SupervisorError::Child(
                            crate::screen::child::ChildError::Deadline,
                        ) => ("deadline", "deadline", "Screen cell deadline exceeded."),
                        crate::screen::supervisor::SupervisorError::PendingLimit => (
                            "failed",
                            "pending_limit",
                            "A screen cell is already pending.",
                        ),
                        _ => (
                            "failed",
                            "runtime_unavailable",
                            "The screen cell runtime is unavailable.",
                        ),
                    }
                };
                (
                    json!({"status": status, "error": {"code":code, "message":message}, "console": []}),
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
        let possibly_landed: Vec<_> = landed_calls.lock().unwrap().iter().copied().collect();
        // Screenshots reach the model only when the cell returned their imageRef (v1 attached
        // reply.image to the result the same way); the rest are dropped here and never stored.
        let images = attached_images(
            status.clone(),
            frame.get("value"),
            std::mem::take(&mut *held_images.lock().unwrap()),
        );
        let thumbnails =
            keep_screen_thumbnails(&self.inner.assets, &caller.thread_id, &cell_id, &images);
        let completed_at = crate::util::now_rfc3339();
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
                action: match cell_actions.lock().unwrap().kind() {
                    goat2_contracts::ScreenCellActionKind::Observe
                        if !possibly_landed.is_empty() =>
                    {
                        goat2_contracts::ScreenCellActionKind::Input
                    }
                    kind => kind,
                },
                engine: None,
                duration_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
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
        // Tabs are available only while a desktop adapter is attached to the relay (P3-S); else the
        // desktop helper is missing and tab calls answer browser_unavailable with a next step.
        let relay = &self.inner.screen_relay;
        let tabs_ready = relay.serves() && relay.is_attached();
        let mut tab_availability = json!({"kind":"tab", "available": tabs_ready});
        if !tabs_ready {
            tab_availability["reason"] = json!("helper_unavailable");
        }
        let mut availability = vec![tab_availability];
        if self.inner.opts.app_engine.is_some() {
            let app_diag = self.screen_app_diagnostic(&caller.thread_id).await;
            let mut app_availability = json!({"kind": "app", "available": app_diag.available});
            if !app_diag.available {
                let reason = match app_diag.reason {
                    crate::screen::app_port::AppAvailabilityReason::PausedByHumanInput
                    | crate::screen::app_port::AppAvailabilityReason::EmergencyStopped => "paused",
                    crate::screen::app_port::AppAvailabilityReason::HelperUnreachable
                    | crate::screen::app_port::AppAvailabilityReason::PermissionMissing
                    | crate::screen::app_port::AppAvailabilityReason::IdentityUnverified
                    | crate::screen::app_port::AppAvailabilityReason::DriverUnavailable
                    | crate::screen::app_port::AppAvailabilityReason::DriverStopUnconfirmed => {
                        "helper_unavailable"
                    }
                    crate::screen::app_port::AppAvailabilityReason::DisabledInSettings => "no_host",
                    crate::screen::app_port::AppAvailabilityReason::Ready => "helper_unavailable",
                };
                app_availability["reason"] = json!(reason);
            }
            availability.push(app_availability);
        }
        let mut value = json!({"runId":caller.run_id, "turnId":turn_id, "cellId":cell_id,
            "status":status, "console":frame["console"], "availability":availability, "possiblyLandedCallIds":possibly_landed});
        if let Some(result) = frame.get("value") {
            value["value"] = result.clone();
        }
        if !truncated.is_empty() {
            value["truncated"] = json!(truncated);
        }
        if status != goat2_contracts::ScreenRunStatus::Completed {
            let code = match status {
                goat2_contracts::ScreenRunStatus::Stopped => "stopped",
                goat2_contracts::ScreenRunStatus::Deadline => "deadline",
                goat2_contracts::ScreenRunStatus::ResourceExhausted => "resource_exhausted",
                _ => frame["error"]["code"]
                    .as_str()
                    .unwrap_or("downstream_failure"),
            };
            value["error"] = json!({"code":code, "message":frame["error"]["message"],
                "effectStarted":frame["error"]["effectStarted"].as_bool().unwrap_or(false) || !possibly_landed.is_empty(),
                "nextStep":frame["error"]["nextStep"].as_str().unwrap_or("Inspect the cell and retry if appropriate."), "cellId":cell_id});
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
                .inner
                .store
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

    pub(super) async fn op_screen_run(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        // The owned task outlives a disconnected MCP caller, so it can persist an in-flight
        // effect before releasing the run fence.
        let host = self.clone();
        let caller = caller.clone();
        match tokio::spawn(
            async move { host.screen_run_owned(&caller, args, screen_capable).await },
        )
        .await
        {
            Ok(result) => result,
            Err(_) => err(
                ErrorCode::Unavailable,
                "unknown_outcome",
                "The screen cell ended unexpectedly; its effects may have landed.",
            ),
        }
    }
}

/// The needs_human title for G36: the engine's static message and next step, kept for engines
/// that ignore the status.
const PERMISSION_PENDING_TITLE: &str = "Computer use is waiting for the person to allow it in System Settings. GOAT asked the person to allow computer use; end your turn and call again after they do.";

/// Keeps up to [goat2_contracts::SCREEN_CELL_MAX_IMAGES] of the screenshots a completed cell
/// returned as the row's thumbnails (decision 2026-11-30: the ScreenCell row holds image refs only;
/// the bytes go to the thread's asset store, never the log). Only images the engine already
/// redacted at capture reach here (AppImage obligations: P3-V masking, none while secure input is
/// focused), and only those the cell returned, so nothing is kept that the model did not see. An
/// image whose size cannot be read, or that the store refuses, is left out; the cell's result is
/// unaffected.
fn keep_screen_thumbnails(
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

/// The screenshots a finished cell's live result carries: only for a completed cell, and only
/// those whose imageRef appears in the value it returned. A failed, stopped or timed-out cell
/// carries none, even if its frame holds a value; everything not attached is dropped here.
pub(super) fn attached_images(
    status: goat2_contracts::ScreenRunStatus,
    returned: Option<&serde_json::Value>,
    held: Vec<crate::screen::app_port::AppImage>,
) -> Vec<crate::screen::app_port::AppImage> {
    if status != goat2_contracts::ScreenRunStatus::Completed {
        return Vec::new();
    }
    let mut refs = std::collections::BTreeSet::new();
    collect_strings(returned.unwrap_or(&serde_json::Value::Null), &mut refs);
    held.into_iter()
        .filter(|image| refs.contains(image.image_ref.as_str()))
        .collect()
}
