//! Opaque `[otp-handle:<id>]` fill flow, host-owned snapshot pin verification, and safe
//! fresh-index target re-resolution helpers split from `secret_fill.rs`.

use super::*;

/// Host-owned snapshot metadata derived strictly from `StoredTab.last_observation`.
/// Never populated from untrusted caller arguments.
pub(in crate::screen::tabs) struct HostTabSnapshot {
    pub(in crate::screen::tabs) observation_id: String,
    pub(in crate::screen::tabs) generation: u64,
    pub(in crate::screen::tabs) surface_generation: Option<u64>,
    pub(in crate::screen::tabs) observed_url: Option<String>,
    pub(in crate::screen::tabs) frames: Option<Value>,
    /// Observed element identity keyed by `(frame_id, backend_node_id) -> (rendered_body, metadata_sig)`.
    pub(in crate::screen::tabs) rows: HashMap<(Option<String>, u64), (String, String)>,
}

impl HostTabSnapshot {
    pub(in crate::screen::tabs) fn of(observed: &StoredTabObservation) -> Self {
        // A page that was read in part may hold another field that looks the same.
        let known = observed.rows.iter().filter(|_| !observed.cut);
        let rows = known.map(|row| {
            let body = observed.body(row).to_owned();
            (row.key.clone(), (body, row.metadata_sig.clone()))
        });
        Self {
            observation_id: observed.observation_id.clone(),
            generation: observed.generation,
            surface_generation: observed.surface_generation,
            observed_url: observed.url.clone(),
            frames: observed.frame_list.clone(),
            rows: rows.collect(),
        }
    }
}

pub(super) fn attach_error_diagnostics(
    mut body: Value,
    locator_error: Option<&LocatorError>,
    diagnostics: &SubmissionDiagnostics,
) -> Value {
    if let Some(err_obj) = body.get_mut("error").and_then(Value::as_object_mut) {
        let detail = err_obj
            .entry("detail")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !detail.is_object() {
            *detail = Value::Object(serde_json::Map::new());
        }
        if let Some(detail_obj) = detail.as_object_mut() {
            if let Some(le) = locator_error
                && let Ok(val) = serde_json::to_value(le)
            {
                detail_obj.insert("locator_error".into(), val);
            }
            if let Ok(val) = serde_json::to_value(diagnostics) {
                detail_obj.insert("submission_diagnostics".into(), val);
            }
        }
    }
    body
}

pub(super) fn map_otp_handle_error(err: crate::secrets::OtpHandleError) -> Value {
    use crate::secrets::OtpHandleError as E;
    let next_step = match err {
        E::ApprovalRequired => {
            "Obtain explicit snapshot-pinned approval for this OTP handle before filling."
        }
        E::SnapshotMismatch => {
            "Observe the page again and request fresh snapshot-pinned approval before filling."
        }
        E::CrossSiteOriginMismatch => {
            "Navigate back to the originating sign-in origin; cross-site OTP reuse is refused."
        }
        E::HandleUnavailable | E::HandleExpired | E::InFlight | E::RngFailed => {
            "Retrieve a fresh verification code and issue a new opaque OTP handle."
        }
        E::InvalidOrigin => "Navigate to an http(s) sign-in page before filling.",
        E::InvalidCode | E::InvalidHandle => "Pass a valid [otp-handle:<id>] token.",
    };
    refused(err.wire_code(), &err.to_string(), next_step)
}

pub(super) fn delivery_receipt_with_diagnostics(
    delivery: crate::secrets::LoginDelivery,
    diagnostics: &SubmissionDiagnostics,
) -> Value {
    let mut receipt = delivery_receipt(delivery);
    if let Some(obj) = receipt.as_object_mut()
        && let Ok(val) = serde_json::to_value(diagnostics)
    {
        obj.insert("submission_diagnostics".into(), val);
    }
    receipt
}

pub(super) fn refusal_locator_error(body: &Value) -> Option<LocatorError> {
    if let Some(le) = body
        .pointer("/error/detail/locator_error")
        .and_then(|v| serde_json::from_value::<LocatorError>(v.clone()).ok())
    {
        return Some(le);
    }
    match body
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
    {
        Some("stale_reference") => Some(LocatorError::ElementNotFound),
        Some("unsupported_oopif_upload") => Some(LocatorError::UnsupportedFrame),
        _ => None,
    }
}

pub(super) fn resolve_fill_locator_error(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    tab_id: &str,
    err_body: &Value,
) -> Option<LocatorError> {
    let from_port = port
        .take_last_fill_diagnostics(thread, tab_id)
        .and_then(|(le, _)| le);
    from_port.or_else(|| refusal_locator_error(err_body))
}

/// Resolves a stale explicit `ScreenTabTarget::Ref` to a fresh `backendNodeId` ONLY when a fresh
/// `Observe` on the unchanged origin contains a SINGLE unambiguous element matching the exact
/// `(frame_id, rendered_body, metadata_sig)` approved in the host's previous observation.
/// Never falls back to `None` (focused-field fill) or guesses among multiple matches.
pub(super) async fn re_resolve_approved_ref_target(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    tab_ref: &ScreenTabRef,
    expected_page_origin: &str,
    stale_ref: &ScreenTabElementRef,
    host_snapshot: Option<&HostTabSnapshot>,
    deadline: Instant,
) -> Option<ScreenTabTarget> {
    let snapshot = host_snapshot?;
    let frame_key = stale_ref.frame_id.as_ref().map(|f| f.as_str().to_owned());
    let (expected_body, expected_sig) = snapshot
        .rows
        .get(&(frame_key.clone(), stale_ref.backend_node_id))?;

    let observed = send_and_unwrap(
        port,
        thread,
        ScreenTabRequest::Observe {
            internal: Some(true),
            tab_ref: tab_ref.clone(),
            limits: None,
            interactive_only: Some(true),
            full_page: Some(true),
            scope: None,
            query: None,
            compact: None,
        },
        deadline,
        false,
    )
    .await
    .ok()?;
    if observed.truncated || observed.value["truncated"] == true {
        return None;
    }
    let obs_url = observed
        .value
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("");
    if crate::secrets::normalize_secret_origin(obs_url).as_deref() != Some(expected_page_origin) {
        return None;
    }
    let elements = observed.value.get("elements").and_then(Value::as_array)?;
    let mut matches = Vec::new();
    for el in elements {
        let el_frame = el.get("frameId").and_then(Value::as_str).map(str::to_owned);
        if el_frame != frame_key {
            continue;
        }
        let Some(node_id) = el.get("backendNodeId").and_then(Value::as_u64) else {
            continue;
        };
        let mut body = String::new();
        super::super::observation::render_element_body(&mut body, el);
        let sig = super::super::observation::row_metadata_sig(el);
        if body == *expected_body && sig == *expected_sig {
            matches.push((el_frame, node_id));
        }
    }
    if matches.len() != 1 {
        return None;
    }
    let (matched_frame, fresh_node_id) = matches.remove(0);
    let fresh_frame = match matched_frame {
        Some(f) => Some(ScreenRelayShortText::new(&f)?),
        None => None,
    };
    Some(ScreenTabTarget::Ref {
        element_ref: ScreenTabElementRef {
            frame_id: fresh_frame,
            backend_node_id: fresh_node_id,
        },
    })
}

/// Handles the opaque `[otp-handle:<id>]` verification code fill flow with strict host-owned
/// snapshot pin verification and live originating-origin enforcement.
#[allow(clippy::too_many_arguments)] // reason: split directly from handle_secret_fill for file-length budget
pub(super) async fn handle_otp_handle_fill(
    port: &dyn TabPort,
    ctx: &TabCallCtx<'_>,
    secrets: &crate::secrets::SecretRequests,
    thread: &goat2_contracts::ThreadId,
    method: TabMethod,
    args: &Value,
    secret_ref_raw: &str,
    tab_ref: ScreenTabRef,
    target: Option<ScreenTabTarget>,
    origin: String,
    origin_url: ScreenRelayUrl,
    page_origin: String,
    frame_id: Option<String>,
    status_reply: &super::super::relay_send::OkReply,
    host_snapshot: Option<&HostTabSnapshot>,
    mut diag: SubmissionDiagnosticsBuilder,
) -> (Value, bool) {
    if !matches!(method, TabMethod::FillOneTimeCode | TabMethod::FillSecret) {
        return (
            attach_error_diagnostics(
                invalid_arg(
                    "Opaque OTP handles can only be used with fillOneTimeCode or fillSecret.",
                    "Use tab.fillOneTimeCode with the approved [otp-handle:<id>].",
                ),
                None,
                &diag.build(),
            ),
            false,
        );
    }
    let Some(handle) = crate::secrets::OtpHandle::parse(secret_ref_raw) else {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::InvalidHandle),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    let Some(snapshot) = host_snapshot else {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::ApprovalRequired),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    if snapshot.generation != tab_ref.generation || snapshot.observation_id.trim().is_empty() {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::SnapshotMismatch),
                None,
                &diag.build(),
            ),
            false,
        );
    }
    // Fail closed: require both a trustworthy observed URL matching live page_origin AND
    // matching non-null live document surfaceGeneration before releasing OTP bytes.
    let Some(ref obs_url) = snapshot.observed_url else {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::SnapshotMismatch),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    if crate::secrets::normalize_secret_origin(obs_url).as_deref() != Some(page_origin.as_str()) {
        diag.record_rejection(
            SubmissionPhase::BeforeSubmit,
            SubmissionRejectionReason::RequestOrigin,
            None,
        );
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::CrossSiteOriginMismatch),
                None,
                &diag.build(),
            ),
            false,
        );
    }
    let Some(obs_sg) = snapshot.surface_generation else {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::SnapshotMismatch),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    let Some(live_sg) = status_reply
        .value
        .get("surfaceGeneration")
        .and_then(Value::as_u64)
    else {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::SnapshotMismatch),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    if obs_sg != live_sg {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::SnapshotMismatch),
                None,
                &diag.build(),
            ),
            false,
        );
    }
    // If caller explicitly supplied snapshotId or surfaceGeneration, require them to agree with
    // the host-owned live snapshot (never let caller args forge or override host state).
    if let Some(caller_snap) = args.get("snapshotId").and_then(Value::as_str)
        && caller_snap.trim() != snapshot.observation_id.trim()
    {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::SnapshotMismatch),
                None,
                &diag.build(),
            ),
            false,
        );
    }
    if let Some(caller_sg) = args.get("surfaceGeneration").and_then(Value::as_u64)
        && snapshot.surface_generation != Some(caller_sg)
    {
        return (
            attach_error_diagnostics(
                map_otp_handle_error(crate::secrets::OtpHandleError::SnapshotMismatch),
                None,
                &diag.build(),
            ),
            false,
        );
    }
    let live_pin = crate::secrets::OtpSnapshotPin {
        snapshot_id: snapshot.observation_id.clone(),
        origin: origin.clone(),
        tab_id: tab_ref.tab_id.as_str().to_owned(),
        frame_id,
        surface_generation: snapshot.surface_generation,
    };
    let expected_obs_surface_gen = snapshot.surface_generation;
    let otp_tab_id = tab_ref.tab_id.as_str().to_owned();
    diag.record_ok(SubmissionPhase::Filling);
    diag.record_ok(SubmissionPhase::BeforeSubmit);
    let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
    let origin_for_check = origin.clone();
    let tab_for_check = tab_ref.clone();
    let is_child = origin != page_origin;
    let outcome = secrets
        .otp_handles()
        .consume_for_fill_async(&handle, thread, &origin, &live_pin, |code| {
            let refused_slot = &refused_before_send;
            async move {
                // Fail closed: re-verify live tab origin and surface generation right before
                // sending OTP bytes to the browser.
                if !is_child {
                    match send_and_unwrap(
                        port,
                        thread,
                        ScreenTabRequest::Status {
                            tab_ref: tab_for_check,
                        },
                        ctx.deadline,
                        false,
                    )
                    .await
                    {
                        Ok(recheck) => {
                            let current_url = recheck
                                .value
                                .get("url")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if crate::secrets::normalize_secret_origin(current_url).as_deref()
                                != Some(origin_for_check.as_str())
                            {
                                *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                    map_otp_handle_error(
                                        crate::secrets::OtpHandleError::CrossSiteOriginMismatch,
                                    ),
                                    false,
                                ));
                                return Ok(crate::secrets::LoginDelivery::None);
                            }
                            let cur_sg = recheck
                                .value
                                .get("surfaceGeneration")
                                .and_then(Value::as_u64);
                            if cur_sg != expected_obs_surface_gen {
                                *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                    map_otp_handle_error(
                                        crate::secrets::OtpHandleError::SnapshotMismatch,
                                    ),
                                    false,
                                ));
                                return Ok(crate::secrets::LoginDelivery::None);
                            }
                        }
                        Err((err_body, started)) => {
                            *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some((err_body, started));
                            return Ok(crate::secrets::LoginDelivery::None);
                        }
                    }
                }
                let Some(value) = ScreenRelaySecretValue::new(code.into_inner()) else {
                    *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                        invalid_arg(
                            "Stored verification code cannot be sent to the browser; nothing was sent.",
                            "Issue a fresh verification code handle.",
                        ),
                        false,
                    ));
                    return Ok(crate::secrets::LoginDelivery::None);
                };
                let req = ScreenTabRequest::FillSecret {
                    tab_ref,
                    target,
                    origin: origin_url,
                    kind: ScreenTabSecretFillKind::OneTimeCode,
                    value,
                };
                match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                    Ok(ok) => Ok(parse_delivery(&ok.value)),
                    Err((err_body, false)) => {
                        let delivery = delivery_after_refusal(&err_body);
                        *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some((err_body, false));
                        Ok(delivery)
                    }
                    Err(err) => Err(err),
                }
            }
        })
        .await;
    if let Some((err_body, started)) = refused_before_send
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
    {
        let le = resolve_fill_locator_error(port, thread, &otp_tab_id, &err_body);
        let rejection = match err_body.pointer("/error/code").and_then(Value::as_str) {
            Some("origin_mismatch") => Some(SubmissionRejectionReason::RequestOrigin),
            Some("top_origin_mismatch") => Some(SubmissionRejectionReason::ChildFrameOrigin),
            _ => None,
        };
        if let Some(rejection) = rejection {
            diag.record_rejection(SubmissionPhase::Submitting, rejection, le.clone());
        }
        return (
            attach_error_diagnostics(err_body, le.as_ref(), &diag.build()),
            started,
        );
    }
    match outcome {
        Ok(delivery) => {
            diag.record_ok(SubmissionPhase::Submitting);
            (
                json!({"result": {"v": delivery_receipt_with_diagnostics(delivery, &diag.build())}}),
                true,
            )
        }
        Err(crate::secrets::OtpUseError::Handle(err)) => {
            if err == crate::secrets::OtpHandleError::CrossSiteOriginMismatch {
                diag.record_rejection(
                    SubmissionPhase::BeforeSubmit,
                    if is_child {
                        SubmissionRejectionReason::ChildFrameOrigin
                    } else {
                        SubmissionRejectionReason::RequestOrigin
                    },
                    None,
                );
            }
            (
                attach_error_diagnostics(map_otp_handle_error(err), None, &diag.build()),
                false,
            )
        }
        Err(crate::secrets::OtpUseError::Fill((err_body, started))) => (
            attach_error_diagnostics(err_body, None, &diag.build()),
            started,
        ),
    }
}
