//! Secret fills on a tab (login, card, one-time code): vault errors, delivery receipts and the fill call.

use super::auth_diagnostics::{
    AuthRetryPolicy, LocatorError, SubmissionDiagnostics, SubmissionDiagnosticsBuilder,
    SubmissionMode, SubmissionPhase, SubmissionRejectionReason, classify_request_origin_rejection,
};
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "secret_fill_frame.rs"]
mod frame;
use frame::{FieldFrame, address_refusal, field_frame, frame_origin_mismatch};

static NEXT_FILL_DIAG_SEQ: AtomicU64 = AtomicU64::new(1);

fn fill_request_id(args: &Value) -> String {
    args.get("requestId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "fill-req-{}",
                NEXT_FILL_DIAG_SEQ.fetch_add(1, Ordering::Relaxed)
            )
        })
}

fn fill_submission_mode(args: &Value) -> SubmissionMode {
    match args.get("submissionMode").and_then(Value::as_str) {
        Some("private") => SubmissionMode::Private,
        _ => SubmissionMode::Ordinary,
    }
}

fn attach_error_diagnostics(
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

fn map_otp_handle_error(err: crate::secrets::OtpHandleError) -> Value {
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

fn delivery_receipt_with_diagnostics(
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

fn refusal_locator_error(body: &Value) -> Option<LocatorError> {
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

pub(super) fn map_secret_error(err: &crate::secrets::SecretRequestError) -> Value {
    use goat2_contracts::SecretRequestFailureReason as R;
    let (code, next_step) = match err.reason {
        R::RefUnavailable | R::RefExpired => (
            "credential_unavailable",
            "Ask the person for the credential again with goat_handoff_create.",
        ),
        R::OriginMismatch => (
            "origin_mismatch",
            "Navigate to the matching origin before filling this credential.",
        ),
        R::InvalidRef
        | R::LoginRef
        | R::CardRef
        | R::OriginRequired
        | R::OriginBound
        | R::NotAFileRequest
        | R::InvalidCard
        | R::InvalidAuthenticatorSetupKey
        | R::AnswerMismatch
        | R::TooShortForSignIn => (
            "invalid_argument",
            "Check the secretRef and fill method before retrying.",
        ),
        _ => (
            "credential_unavailable",
            "Ask the person for the credential with goat_handoff_create.",
        ),
    };
    refused(code, &err.to_string(), next_step)
}

/// Refusals that always come before the page is touched: the host never sent the request, or the
/// desktop refused it before setting any field (its live checks, the origin and taint fences, the
/// deadline, the parameters, and the in-page frame-origin check that runs before the setter). Only
/// these put a one-use ref back. Any other refusal (`field_mismatch`, `devtools_open`, `tab_closed`,
/// `unavailable`, `disconnected`, an unknown code) can follow a field that already holds the value,
/// so the ref is spent.
const REFUSED_BEFORE_TYPING: &[&str] = &[
    "not_sent",
    "browser_unavailable",
    "browser_not_installed",
    "helper_unavailable",
    "user_in_control",
    "not_in_control",
    "not_owner",
    "lease_lost",
    "stale_generation",
    "origin_mismatch",
    "expired",
    "redaction_refused",
    "redaction_history_lost",
    "params_not_allowed",
    "method_not_allowed",
    "request_id_required",
    "unsupported_op",
    "version_unsupported",
    "not_authorized",
    "stale_reference",
    "origin_grant_revoked",
];

/// The delivery a refused fill counts as: [crate::secrets::LoginDelivery::None] (the ref goes back)
/// only for a refusal in [REFUSED_BEFORE_TYPING], otherwise uncertain (the ref is spent).
pub(super) fn delivery_after_refusal(body: &Value) -> crate::secrets::LoginDelivery {
    let code = body
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str);
    if code.is_some_and(|code| REFUSED_BEFORE_TYPING.contains(&code)) {
        crate::secrets::LoginDelivery::None
    } else {
        crate::secrets::LoginDelivery::Uncertain
    }
}

/// A login or card fill the desktop answered with `delivery: "none"` is still settled as uncertain,
/// so the ref is spent: the desktop gives that same answer when a page listener threw after a field
/// was set, and the page may hold the value. The receipt keeps what the desktop reported.
pub(super) fn spent_unless_sent_nothing(
    delivery: crate::secrets::LoginDelivery,
) -> crate::secrets::LoginDelivery {
    match delivery {
        crate::secrets::LoginDelivery::None => crate::secrets::LoginDelivery::Uncertain,
        other => other,
    }
}

pub(super) fn parse_delivery(value: &Value) -> crate::secrets::LoginDelivery {
    match value.get("delivery").and_then(Value::as_str) {
        Some("none") => crate::secrets::LoginDelivery::None,
        Some("partial") => crate::secrets::LoginDelivery::Partial,
        Some("complete") => crate::secrets::LoginDelivery::Complete,
        Some("uncertain") => crate::secrets::LoginDelivery::Uncertain,
        _ if value.get("filled") == Some(&Value::Bool(false)) => {
            crate::secrets::LoginDelivery::None
        }
        _ => crate::secrets::LoginDelivery::Complete,
    }
}

pub(super) fn delivery_receipt(delivery: crate::secrets::LoginDelivery) -> Value {
    if delivery == crate::secrets::LoginDelivery::UsernameOnly {
        return json!({
            "filled": true,
            "delivery": "partial",
            "filledFields": ["username"],
            "passwordRemaining": true,
            "nextStep": "Only the username was typed. Go on to the password step, wait until its password field shows, then call tab.fillLogin once more with the same secretRef within 10 minutes.",
        });
    }
    let delivery_str = match delivery {
        crate::secrets::LoginDelivery::None => "none",
        crate::secrets::LoginDelivery::Partial | crate::secrets::LoginDelivery::UsernameOnly => {
            "partial"
        }
        crate::secrets::LoginDelivery::Complete => "complete",
        crate::secrets::LoginDelivery::Uncertain => "uncertain",
    };
    json!({
        "filled": delivery != crate::secrets::LoginDelivery::None,
        "delivery": delivery_str,
    })
}

/// What a login fill of a username and a password achieved. Only an answer that lists the username
/// and nothing else proves the password was not typed; any other partial answer spends the ref.
fn parse_login_delivery(value: &Value) -> crate::secrets::LoginDelivery {
    let fields = value.get("filledFields").and_then(Value::as_array);
    let username_only =
        fields.is_some_and(|fields| matches!(fields.as_slice(), [only] if only == "username"));
    match parse_delivery(value) {
        crate::secrets::LoginDelivery::Partial if username_only => {
            crate::secrets::LoginDelivery::UsernameOnly
        }
        other => other,
    }
}

/// The page's password field, for the second step of a login when the cell names no field.
const PASSWORD_FIELD: &str = "input[type=\"password\"]";

pub(super) fn classify_browser_action_outcome(
    method: TabMethod,
    value: &mut Value,
) -> (Option<&'static str>, Vec<String>) {
    let Some(verification) = value
        .as_object_mut()
        .and_then(|obj| obj.remove("_verification"))
    else {
        return (None, Vec::new());
    };
    if !method.effecting() {
        return (None, Vec::new());
    }
    let verdict = verification.get("verdict").and_then(Value::as_str);
    let Some(raw_evidence) = verification.get("evidence").and_then(Value::as_array) else {
        return (None, Vec::new());
    };
    // confirmed: the desktop saw the change. suspected_noop: the input went out, yet the state it set (a checked
    // click's checkbox) was read back unchanged, or a drag found nothing to drag from or drop on. Either
    // needs observed evidence; anything else stays unverifiable.
    let category = match verdict {
        Some("confirmed") => "confirmed",
        Some("suspected_noop") if matches!(method, TabMethod::Click | TabMethod::Drag) => {
            "suspected_noop"
        }
        _ => return (None, Vec::new()),
    };
    if raw_evidence.is_empty() {
        return (None, Vec::new());
    }
    let mut evidence = Vec::with_capacity(raw_evidence.len());
    for item in raw_evidence {
        let Some(s) = item.as_str() else {
            return (None, Vec::new());
        };
        if !s.starts_with("observed:") {
            return (None, Vec::new());
        }
        evidence.push(s.to_owned());
    }
    (Some(category), evidence)
}

/// Host-owned snapshot metadata derived strictly from `StoredTab.last_observation`.
/// Never populated from untrusted caller arguments.
pub(super) struct HostTabSnapshot {
    pub(super) observation_id: String,
    pub(super) generation: u64,
    pub(super) surface_generation: Option<u64>,
    pub(super) observed_url: Option<String>,
    pub(super) frames: Option<Value>,
    /// Observed element identity keyed by `(frame_id, backend_node_id) -> (rendered_body, metadata_sig)`.
    pub(super) rows: HashMap<(Option<String>, u64), (String, String)>,
}

/// Resolves a stale explicit `ScreenTabTarget::Ref` to a fresh `backendNodeId` ONLY when a fresh
/// `Observe` on the unchanged origin contains a SINGLE unambiguous element matching the exact
/// `(frame_id, rendered_body, metadata_sig)` approved in the host's previous observation.
/// Never falls back to `None` (focused-field fill) or guesses among multiple matches.
async fn re_resolve_approved_ref_target(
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
            tab_ref: tab_ref.clone(),
            limits: None,
            interactive_only: Some(true),
            full_page: Some(true),
            scope: None,
            query: None,
        },
        deadline,
        false,
    )
    .await
    .ok()?;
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
        super::observation::render_element_body(&mut body, el);
        let sig = super::observation::row_metadata_sig(el);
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

fn resolve_fill_locator_error(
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

// discipline-allow: suppression-reason moved unchanged from screen/tabs.rs (PART_HOT W3 slice 6); the arguments are the call inputs.
#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_secret_fill(
    port: &dyn TabPort,
    ctx: &TabCallCtx<'_>,
    thread: &goat2_contracts::ThreadId,
    method: TabMethod,
    args: &Value,
    tab_ref: ScreenTabRef,
    host_snapshot: Option<&HostTabSnapshot>,
) -> (Value, bool) {
    let frames = host_snapshot.and_then(|s| s.frames.clone());
    let mut diag =
        SubmissionDiagnosticsBuilder::new(fill_request_id(args), fill_submission_mode(args));
    diag.record_ok(SubmissionPhase::Prompt);

    let Some(secret_ref_raw) = args
        .get("secretRef")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return (
            attach_error_diagnostics(
                invalid_arg(
                    "secretRef must be a non-empty string; nothing was sent.",
                    "Pass the secretRef returned by a secret request.",
                ),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    let Ok(mut target) = parse_target(args) else {
        return (
            attach_error_diagnostics(
                invalid_arg(
                    "Invalid target for secret fill; nothing was sent.",
                    "Pass a valid element ref, selector, or omit target.",
                ),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    // The observed element the cell clicked right before this fill. A fill without a target goes to
    // the focused field, which the page around a frame of another origin cannot see.
    let clicked = args.get("clickedRef").and_then(parse_element_ref);
    let Some(secrets) = ctx.secret_requests else {
        return (
            attach_error_diagnostics(
                refused(
                    "credential_unavailable",
                    "No credential store is available on this host; nothing was sent.",
                    "Ask the person for the credential with goat_handoff_create.",
                ),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    // Query the tab's live URL directly from the desktop (never trusting cell-supplied origins).
    let status_reply = match send_and_unwrap(
        port,
        thread,
        ScreenTabRequest::Status {
            tab_ref: tab_ref.clone(),
        },
        ctx.deadline,
        false,
    )
    .await
    {
        Ok(reply) => reply,
        Err((err_body, started)) => {
            return (
                attach_error_diagnostics(err_body, None, &diag.build()),
                started,
            );
        }
    };
    let live_url = status_reply
        .value
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(page_origin) = crate::secrets::normalize_secret_origin(live_url) else {
        let rejection =
            classify_request_origin_rejection(live_url, None, false, false, false, None)
                .unwrap_or(SubmissionRejectionReason::RequestScheme);
        diag.record_rejection(SubmissionPhase::Settled, rejection, None);
        return (
            attach_error_diagnostics(
                refused(
                    "origin_required",
                    "This tab is not on an http(s) origin; nothing was sent.",
                    "Navigate to an http(s) sign-in page before filling credentials.",
                ),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    let hosts = ctx.browser_policy.browser_policy().blocked_hosts;
    if let Some(refusal) = address_refusal(live_url, &hosts) {
        return (
            attach_error_diagnostics(refusal, None, &diag.build()),
            false,
        );
    }
    let frame_id: Option<String> = match &target {
        Some(ScreenTabTarget::Ref { element_ref }) => {
            element_ref.frame_id.as_ref().map(|f| f.as_str().to_owned())
        }
        Some(_) => None,
        None => clicked
            .as_ref()
            .and_then(|r| r.frame_id.as_ref())
            .map(|f| f.as_str().to_owned()),
    };
    let origin = match field_frame(frames.as_ref(), frame_id.as_deref()) {
        FieldFrame::Page => page_origin.clone(),
        FieldFrame::Child { url } => {
            if let Some(refusal) = address_refusal(&url, &hosts) {
                return (
                    attach_error_diagnostics(refusal, None, &diag.build()),
                    false,
                );
            }
            if target.is_none() {
                target = clicked
                    .clone()
                    .map(|element_ref| ScreenTabTarget::Ref { element_ref });
            }
            crate::secrets::normalize_secret_origin(&url).unwrap_or_default()
        }
        FieldFrame::Closed => {
            let le = LocatorError::UnsupportedFrame;
            diag.record_rejection(
                SubmissionPhase::Settled,
                SubmissionRejectionReason::PausedIframe,
                Some(le.clone()),
            );
            return (
                attach_error_diagnostics(
                    refused(
                        "origin_required",
                        "This field is in a frame whose site GOAT cannot confirm or keeps closed to agents, so nothing was filled.",
                        "Ask the person to complete this step directly with goat_handoff_create.",
                    ),
                    Some(&le),
                    &diag.build(),
                ),
                false,
            );
        }
    };
    if origin.is_empty() {
        let le = LocatorError::UnsupportedFrame;
        diag.record_rejection(
            SubmissionPhase::Settled,
            SubmissionRejectionReason::ChildFrameOrigin,
            Some(le.clone()),
        );
        return (
            attach_error_diagnostics(
                refused(
                    "origin_required",
                    "This field is in a frame whose site GOAT cannot confirm or keeps closed to agents, so nothing was filled.",
                    "Ask the person to complete this step directly with goat_handoff_create.",
                ),
                Some(&le),
                &diag.build(),
            ),
            false,
        );
    }
    let Some(origin_url) = ScreenRelayUrl::new(&origin) else {
        diag.record_rejection(
            SubmissionPhase::Settled,
            SubmissionRejectionReason::RequestUrlInvalid,
            None,
        );
        return (
            attach_error_diagnostics(
                refused(
                    "origin_required",
                    "This tab's origin is not a valid http(s) URL; nothing was sent.",
                    "Navigate to an http(s) sign-in page before filling credentials.",
                ),
                None,
                &diag.build(),
            ),
            false,
        );
    };
    diag.record_ok(SubmissionPhase::Settled);

    // Opaque `[otp-handle:<id>]` verification code path: requires explicit snapshot-pinned approval
    // verified strictly against host-owned live tab observation & document state (NEVER trusting
    // caller-supplied snapshotId / surfaceGeneration to forge a pin), and rejects cross-site reuse.
    if crate::secrets::OtpHandle::has_handle_prefix(secret_ref_raw) {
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
        if crate::secrets::normalize_secret_origin(obs_url).as_deref() != Some(page_origin.as_str())
        {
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
            frame_id: frame_id.clone(),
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
                                    *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some((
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
                                    *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some((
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
            if err_body.pointer("/error/code").and_then(Value::as_str) == Some("origin_mismatch") {
                diag.record_rejection(
                    SubmissionPhase::Submitting,
                    SubmissionRejectionReason::RequestOrigin,
                    le.clone(),
                );
            }
            return (
                attach_error_diagnostics(err_body, le.as_ref(), &diag.build()),
                started,
            );
        }
        return match outcome {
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
        };
    }

    let secret_ref = crate::secrets::SecretRef::new(secret_ref_raw);
    let map_secret_error =
        |err: &crate::secrets::SecretRequestError,
         diag_builder: &mut SubmissionDiagnosticsBuilder| {
            if err.reason == goat2_contracts::SecretRequestFailureReason::OriginMismatch {
                let rej = if origin != page_origin {
                    SubmissionRejectionReason::ChildFrameOrigin
                } else {
                    SubmissionRejectionReason::RequestOrigin
                };
                diag_builder.record_rejection(SubmissionPhase::BeforeSubmit, rej, None);
            }
            let body = if origin != page_origin
                && err.reason == goat2_contracts::SecretRequestFailureReason::OriginMismatch
            {
                frame_origin_mismatch(&origin, &page_origin)
            } else {
                map_secret_error(err)
            };
            attach_error_diagnostics(body, None, &diag_builder.clone().build())
        };
    let fill_target = crate::secrets::FillTarget {
        secret_ref: &secret_ref,
        thread_id: thread,
        origin: &origin,
    };

    // Bounded max-1 pre-release retry policy: only retries on a pre-release locator_error
    // when neither credential release, submit_started, nor origin_changed has occurred.
    let tab_id_for_diag = tab_ref.tab_id.as_str().to_owned();
    let mut retry_policy = AuthRetryPolicy::new();

    match method {
        TabMethod::FillSecret => {
            loop {
                diag.record_ok(SubmissionPhase::Filling);
                diag.record_ok(SubmissionPhase::BeforeSubmit);
                let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
                let tab_ref_attempt = tab_ref.clone();
                let target_attempt = target.clone();
                let origin_url_attempt = origin_url.clone();
                let outcome = secrets
                    .use_secret(fill_target, |secret| {
                        let refused_slot = &refused_before_send;
                        async move {
                            let Some(value) = ScreenRelaySecretValue::new(secret.into_inner()) else {
                                *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                    invalid_arg(
                                        "Stored secret cannot be sent to the browser (empty, over 8192 characters, or contains disallowed control characters); nothing was sent.",
                                        "Use a valid credential value or enter it manually.",
                                    ),
                                    false,
                                ));
                                return Ok(crate::secrets::LoginDelivery::None);
                            };
                            let req = ScreenTabRequest::FillSecret {
                                tab_ref: tab_ref_attempt,
                                target: target_attempt,
                                origin: origin_url_attempt,
                                kind: ScreenTabSecretFillKind::Secret,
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
                    let le = resolve_fill_locator_error(port, thread, &tab_id_for_diag, &err_body);
                    let pre_release = !started
                        && delivery_after_refusal(&err_body) == crate::secrets::LoginDelivery::None;
                    if !pre_release {
                        retry_policy.mark_credential_released();
                        retry_policy.mark_submit_started();
                    }
                    if let Some(ref locator_err) = le
                        && pre_release
                    {
                        // Fail closed if live origin cannot be freshly proven before retry.
                        let origin_verified = match send_and_unwrap(
                            port,
                            thread,
                            ScreenTabRequest::Status {
                                tab_ref: tab_ref.clone(),
                            },
                            ctx.deadline,
                            false,
                        )
                        .await
                        {
                            Ok(recheck) => {
                                let now_url = recheck
                                    .value
                                    .get("url")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                crate::secrets::normalize_secret_origin(now_url).as_deref()
                                    == Some(page_origin.as_str())
                            }
                            Err(_) => false,
                        };
                        if !origin_verified {
                            retry_policy.mark_origin_changed();
                            diag.record_rejection(
                                SubmissionPhase::Filling,
                                SubmissionRejectionReason::RequestOrigin,
                                Some(locator_err.clone()),
                            );
                        }
                        if retry_policy.allow_retry_for_locator_error(locator_err) {
                            // Never convert an explicit `Ref` target into `None` (focused-field fill).
                            // Re-resolve explicit `Ref` targets via fresh observation of the exact
                            // approved element; fail closed if it cannot be re-identified unambiguously.
                            let next_target = match &target {
                                Some(ScreenTabTarget::Ref { element_ref }) => {
                                    re_resolve_approved_ref_target(
                                        port,
                                        thread,
                                        &tab_ref,
                                        &page_origin,
                                        element_ref,
                                        host_snapshot,
                                        ctx.deadline,
                                    )
                                    .await
                                    .map(Some)
                                }
                                Some(ScreenTabTarget::Selector { .. }) => Some(target.clone()),
                                None => Some(None),
                                Some(ScreenTabTarget::Point { .. }) => None,
                            };
                            if let Some(resolved_next) = next_target {
                                diag.record_retry(SubmissionPhase::Filling, locator_err.clone());
                                retry_policy.record_retry();
                                target = resolved_next;
                                continue;
                            }
                        }
                        diag.record_locator_failure(
                            SubmissionPhase::Submitting,
                            locator_err.clone(),
                        );
                    }
                    return (
                        attach_error_diagnostics(err_body, le.as_ref(), &diag.build()),
                        started,
                    );
                }
                return match outcome {
                    Ok(delivery) => {
                        diag.record_ok(SubmissionPhase::Submitting);
                        (
                            json!({"result": {"v": delivery_receipt_with_diagnostics(delivery, &diag.build())}}),
                            true,
                        )
                    }
                    Err(crate::secrets::UseError::Secret(err)) => {
                        (map_secret_error(&err, &mut diag), false)
                    }
                    Err(crate::secrets::UseError::Fill((err_body, started))) => (
                        attach_error_diagnostics(err_body, None, &diag.build()),
                        started,
                    ),
                };
            }
        }
        TabMethod::FillLogin => {
            diag.record_ok(SubmissionPhase::Filling);
            diag.record_ok(SubmissionPhase::BeforeSubmit);
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let reported: Mutex<Option<crate::secrets::LoginDelivery>> = Mutex::new(None);
            let thread_id = thread.as_str().to_owned();
            let fill_origins = [origin.clone(), page_origin.clone()];
            let outcome = secrets
                .use_login(fill_target, |mut login| {
                    let refused_slot = &refused_before_send;
                    let reported_slot = &reported;
                    async move {
                        // The first step cleared the username: only the password is left to type.
                        let password_step = login.username.is_empty();
                        let username =
                            ScreenRelaySecretValue::new(std::mem::take(&mut login.username));
                        let password =
                            ScreenRelaySecretValue::new(std::mem::take(&mut login.password));
                        let Some(password) = password.filter(|_| password_step || username.is_some())
                        else {
                            *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                refused(
                                    "credential_unavailable",
                                    "Stored login credential could not be sent to the browser; nothing was sent.",
                                    "Ask the person for the credential again with goat_handoff_create.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        // Record the fill_login attempt only after `use_login` verified a real,
                        // origin-bound saved login ref (so bogus secretRefs cannot bypass the
                        // saved-login handoff guard).
                        for fill_origin in &fill_origins {
                            crate::screen::login_handoff_guard::record_fill_login_attempt(
                                &thread_id,
                                fill_origin,
                            );
                        }
                        let req = match username {
                            Some(username) => ScreenTabRequest::FillLogin {
                                tab_ref,
                                target,
                                origin: origin_url,
                                username,
                                password,
                            },
                            None => ScreenTabRequest::FillSecret {
                                tab_ref,
                                target: target
                                    .or_else(|| {
                                        clicked.map(|element_ref| ScreenTabTarget::Ref {
                                            element_ref,
                                        })
                                    })
                                    .or_else(|| {
                                        ScreenRelaySelector::new(PASSWORD_FIELD).map(|selector| {
                                            ScreenTabTarget::Selector { selector }
                                        })
                                    }),
                                origin: origin_url,
                                kind: ScreenTabSecretFillKind::Secret,
                                value: password,
                            },
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => {
                                let delivery = if password_step {
                                    parse_delivery(&ok.value)
                                } else {
                                    parse_login_delivery(&ok.value)
                                };
                                *reported_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(delivery);
                                Ok(spent_unless_sent_nothing(delivery))
                            }
                            Err((err_body, false)) => {
                                // A page without its password field yet: a fill of one value looks for
                                // its field before it types, so the login keeps its second step.
                                let delivery = if password_step
                                    && err_body["error"]["code"] == "field_mismatch"
                                {
                                    crate::secrets::LoginDelivery::None
                                } else {
                                    delivery_after_refusal(&err_body)
                                };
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
                let le = resolve_fill_locator_error(port, thread, &tab_id_for_diag, &err_body);
                return (
                    attach_error_diagnostics(err_body, le.as_ref(), &diag.build()),
                    started,
                );
            }
            match outcome {
                Ok(delivery) => {
                    let delivery = reported
                        .into_inner()
                        .unwrap_or_else(|e| e.into_inner())
                        .unwrap_or(delivery);
                    diag.record_ok(SubmissionPhase::Submitting);
                    (
                        json!({"result": {"v": delivery_receipt_with_diagnostics(delivery, &diag.build())}}),
                        true,
                    )
                }
                Err(crate::secrets::UseError::Secret(err)) => {
                    (map_secret_error(&err, &mut diag), false)
                }
                Err(crate::secrets::UseError::Fill((err_body, started))) => (
                    attach_error_diagnostics(err_body, None, &diag.build()),
                    started,
                ),
            }
        }
        TabMethod::FillCard => {
            diag.record_ok(SubmissionPhase::Filling);
            diag.record_ok(SubmissionPhase::BeforeSubmit);
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let reported: Mutex<Option<crate::secrets::LoginDelivery>> = Mutex::new(None);
            let outcome = secrets
                .use_card(fill_target, |card| {
                    let refused_slot = &refused_before_send;
                    let reported_slot = &reported;
                    async move {
                        let (
                            Some(number),
                            Some(expiry_month),
                            Some(expiry_year),
                            Some(cvc),
                            Some(name),
                        ) = (
                            ScreenRelaySecretValue::new(card.number),
                            ScreenRelaySecretValue::new(card.expiry_month),
                            ScreenRelaySecretValue::new(card.expiry_year),
                            ScreenRelaySecretValue::new(card.cvc),
                            ScreenRelaySecretValue::new(card.name),
                        )
                        else {
                            *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                refused(
                                    "credential_unavailable",
                                    "Stored card details could not be sent to the browser; nothing was sent.",
                                    "Ask the person for the card details again with goat_handoff_create.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        let req = ScreenTabRequest::FillCard {
                            tab_ref,
                            target,
                            origin: origin_url,
                            number,
                            expiry_month,
                            expiry_year,
                            cvc,
                            name,
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => {
                                let delivery = parse_delivery(&ok.value);
                                *reported_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(delivery);
                                Ok(spent_unless_sent_nothing(delivery))
                            }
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
                let le = resolve_fill_locator_error(port, thread, &tab_id_for_diag, &err_body);
                return (
                    attach_error_diagnostics(err_body, le.as_ref(), &diag.build()),
                    started,
                );
            }
            match outcome {
                Ok(delivery) => {
                    let delivery = reported
                        .into_inner()
                        .unwrap_or_else(|e| e.into_inner())
                        .unwrap_or(delivery);
                    diag.record_ok(SubmissionPhase::Submitting);
                    (
                        json!({"result": {"v": delivery_receipt_with_diagnostics(delivery, &diag.build())}}),
                        true,
                    )
                }
                Err(crate::secrets::UseError::Secret(err)) => {
                    (map_secret_error(&err, &mut diag), false)
                }
                Err(crate::secrets::UseError::Fill((err_body, started))) => (
                    attach_error_diagnostics(err_body, None, &diag.build()),
                    started,
                ),
            }
        }
        TabMethod::FillOneTimeCode => {
            diag.record_ok(SubmissionPhase::Filling);
            diag.record_ok(SubmissionPhase::BeforeSubmit);
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let outcome = secrets
                .use_one_time_code(fill_target, |setup| {
                    let refused_slot = &refused_before_send;
                    async move {
                        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
                        let Some(code) =
                            crate::secrets::authenticator::generate_code(&setup, now_ms)
                                .and_then(ScreenRelaySecretValue::new)
                        else {
                            *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                refused(
                                    "credential_unavailable",
                                    "Could not generate a one-time code; nothing was sent.",
                                    "Ask the person for a one-time code with goat_handoff_create.",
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
                            value: code,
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
                let le = resolve_fill_locator_error(port, thread, &tab_id_for_diag, &err_body);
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
                Err(crate::secrets::UseError::Secret(err)) => {
                    (map_secret_error(&err, &mut diag), false)
                }
                Err(crate::secrets::UseError::Fill((err_body, started))) => (
                    attach_error_diagnostics(err_body, None, &diag.build()),
                    started,
                ),
            }
        }
        _ => unreachable!("handle_secret_fill only handles fill methods"),
    }
}
