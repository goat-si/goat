//! End-to-end Wave B3b tests:
//! - Opaque `[otp-handle:<id>]` fill through `handle_secret_fill` (snapshot-pinned approval,
//!   originating-origin check, cross-site rejection, zero plaintext OTP leak in frame/diagnostics).
//! - Pre-release `locator_error` max-1 automatic retry with fresh element resolution, and strict
//!   no-retry after `origin_changed` or post-release refusal.

use super::*;
use crate::secrets::{
    HeldStore, LedgerError, LedgerRequest, OtpSnapshotPin, SecretRequestLedger, SecretRequests,
    SecretValue, system_clock,
};
use goat2_contracts::screen_relay::ScreenTabRefusalReason;
use goat2_contracts::{
    RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
    SecretRequestStatus, ThreadId,
};
use std::sync::Mutex;
use std::time::Duration;

const SIGNIN_URL: &str = "https://signin.example.test/mfa";
const SIGNIN_ORIGIN: &str = "https://signin.example.test";
const OTP_CANARY: &str = "739104";
const SECRET_CANARY: &str = "CANARY-B3B-SECRET-4411";

struct SingleReqLedger(Mutex<SecretRequest>);

#[async_trait::async_trait]
impl SecretRequestLedger for SingleReqLedger {
    async fn load(
        &self,
        _thread_id: &ThreadId,
        _request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        Ok(Some(LedgerRequest {
            request: self.0.lock().unwrap().clone(),
            asker_active: true,
        }))
    }
    async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
        Ok("proj-b3b".into())
    }
    async fn record(
        &self,
        _thread_id: &ThreadId,
        request: &SecretRequest,
    ) -> Result<(), LedgerError> {
        *self.0.lock().unwrap() = request.clone();
        Ok(())
    }
}

async fn make_secret_service(
    origin: &str,
) -> (
    tempfile::TempDir,
    Arc<SecretRequests>,
    crate::secrets::SecretRef,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HeldStore::open(dir.path()).unwrap());
    let (thread, id) = (ThreadId::new("t"), RequestId::from("req-b3b"));
    let ledger = Arc::new(SingleReqLedger(Mutex::new(SecretRequest {
        request_id: id.clone(),
        kind: SecretRequestKind::Secret,
        label: "pw".into(),
        reason: "login".into(),
        placeholder: None,
        delivery: None,
        status: SecretRequestStatus::Pending,
        site_origin: Some(origin.into()),
        requested_by: thread.clone(),
        device: None,
    })));
    let secrets = Arc::new(SecretRequests::new(store, ledger, None, system_clock()).unwrap());
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: thread.clone(),
            request_id: id.clone(),
            answer: SecretRequestAnswer::Save {
                secret: SECRET_CANARY.into(),
            },
        })
        .await
        .unwrap();
    let secret_ref = secrets.saved_ref(&thread, &id).unwrap();
    (dir, secrets, secret_ref)
}

#[tokio::test]
async fn otp_handle_fill_requires_snapshot_approval_blocks_cross_site_and_never_leaks_code() {
    let (_dir, secrets, _unused_ref) = make_secret_service(SIGNIN_ORIGIN).await;
    let thread = ThreadId::new("t");
    let handle = secrets
        .otp_handles()
        .issue(
            &thread,
            SIGNIN_ORIGIN,
            SecretValue::new(OTP_CANARY),
            Duration::from_secs(300),
        )
        .expect("issue otp handle");
    let token = handle.as_str().to_owned();

    let live_url = Arc::new(Mutex::new(SIGNIN_URL.to_owned()));
    let live_url_for_desktop = live_url.clone();
    let live_surface_gen = Arc::new(Mutex::new(Some(7u64)));
    let live_sg_for_desktop = live_surface_gen.clone();
    let sent_values: Arc<Mutex<Vec<String>>> = Arc::default();
    let sent_for_desktop = sent_values.clone();
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Status { .. } => {
            let url = live_url_for_desktop.lock().unwrap().clone();
            let sg = *live_sg_for_desktop.lock().unwrap();
            let mut obj = json!({"url": url, "title": "MFA", "phase": "loaded"});
            if let Some(sg) = sg {
                obj["surfaceGeneration"] = json!(sg);
            }
            Some(ok(Some(obj)))
        }
        ScreenTabRequest::FillSecret { value, .. } => {
            sent_for_desktop
                .lock()
                .unwrap()
                .push(value.as_str().to_owned());
            Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets.clone()));

    // Call 1: Without snapshot approval, fill MUST fail closed and send nothing.
    let unapproved = cell(
        &s,
        "turn-otp",
        "c-unapproved",
        &format!(
            "const t = await screen.openTab({{url: '{SIGNIN_URL}'}}); \
             try {{ await t.fillOneTimeCode('{token}'); return 'unexpected'; }} \
             catch (e) {{ return {{ code: e.code, detail: e.detail }}; }}"
        ),
    )
    .await;
    assert_eq!(
        unapproved.frame["status"], "completed",
        "{}",
        unapproved.frame
    );
    assert_eq!(unapproved.frame["value"]["code"], "otp_approval_required");
    assert_eq!(
        unapproved.frame["value"]["detail"]["submission_diagnostics"]["schema_version"],
        1
    );
    assert!(!unapproved.frame.to_string().contains(OTP_CANARY));
    assert!(sent_values.lock().unwrap().is_empty());

    // Record snapshot-pinned approval bound to the tab, host-owned snapshot, and originating sign-in origin.
    let host_snapshot = super::super::HostTabSnapshot {
        observation_id: "snap-mfa-1".into(),
        generation: 1,
        surface_generation: Some(7),
        observed_url: Some(SIGNIN_URL.into()),
        frames: None,
        rows: std::collections::HashMap::new(),
    };
    let pin = OtpSnapshotPin {
        snapshot_id: "snap-mfa-1".into(),
        origin: SIGNIN_ORIGIN.into(),
        tab_id: "tab-1".into(),
        frame_id: None,
        surface_generation: Some(7),
    };
    let approval = secrets
        .approve_otp_handle(&handle, &thread, &pin)
        .expect("approve otp handle");
    assert!(approval.approved);
    assert!(!format!("{approval:?}").contains(OTP_CANARY));

    // P1-5 regression: caller-forged snapshotId MUST be rejected when host has no live snapshot
    // or when live document surfaceGeneration advanced past the approved pin.
    let tab_ref = tab("env:t", "tab-1", 1);
    let policy = Arc::new(crate::screen::browser_policy::AllowAllBrowserPolicy);
    let hints = crate::screen::ScreenBindingHints::default();
    let ctx = super::super::TabCallCtx {
        thread: "t",
        run_id: "run-b3b",
        turn_id: "turn-b3b",
        cell_id: "cell-b3b",
        call_id: 1,
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        return_bytes: 65_536,
        image_bytes: 0,
        cursor_phases: None,
        secret_requests: Some(secrets.as_ref()),
        binding_hints: &hints,
        upload_roots: &[],
        site_notes: None,
        browser_policy: policy.as_ref(),
    };
    let (no_host_snap, no_host_started) = super::super::handle_secret_fill(
        relay.as_ref(),
        &ctx,
        &thread,
        super::super::TabMethod::FillOneTimeCode,
        &json!({
            "secretRef": token,
            "snapshotId": "snap-mfa-1",
            "surfaceGeneration": 7
        }),
        tab_ref.clone(),
        None,
    )
    .await;
    assert!(!no_host_started);
    assert_eq!(no_host_snap["error"]["code"], "otp_approval_required");

    let stale_host_snapshot = super::super::HostTabSnapshot {
        observation_id: "snap-mfa-2".into(),
        generation: 1,
        surface_generation: Some(8),
        observed_url: Some(SIGNIN_URL.into()),
        frames: None,
        rows: std::collections::HashMap::new(),
    };
    let (forged_pin_res, forged_started) = super::super::handle_secret_fill(
        relay.as_ref(),
        &ctx,
        &thread,
        super::super::TabMethod::FillOneTimeCode,
        &json!({
            "secretRef": token,
            "snapshotId": "snap-mfa-1",
            "surfaceGeneration": 7
        }),
        tab_ref.clone(),
        Some(&stale_host_snapshot),
    )
    .await;
    assert!(!forged_started);
    assert_eq!(
        forged_pin_res["error"]["code"], "stale_generation",
        "old approved pin must not replay after document snapshot changed: {forged_pin_res}"
    );
    assert!(sent_values.lock().unwrap().is_empty());

    // R2 P1-3 regression: missing live `surfaceGeneration` MUST fail closed (`stale_generation`).
    *live_surface_gen.lock().unwrap() = None;
    let (missing_sg_res, missing_sg_started) = super::super::handle_secret_fill(
        relay.as_ref(),
        &ctx,
        &thread,
        super::super::TabMethod::FillOneTimeCode,
        &json!({
            "secretRef": token
        }),
        tab_ref.clone(),
        Some(&host_snapshot),
    )
    .await;
    assert!(!missing_sg_started);
    assert_eq!(
        missing_sg_res["error"]["code"], "stale_generation",
        "missing live surfaceGeneration must fail closed: {missing_sg_res}"
    );
    *live_surface_gen.lock().unwrap() = Some(7);

    // Call 2: Cross-site live origin drift MUST reject fill and never release OTP bytes.
    *live_url.lock().unwrap() = "https://phishing.example.test/mfa".into();
    let (cross_site, cross_started) = super::super::handle_secret_fill(
        relay.as_ref(),
        &ctx,
        &thread,
        super::super::TabMethod::FillOneTimeCode,
        &json!({
            "secretRef": token,
            "snapshotId": "snap-mfa-1"
        }),
        tab_ref.clone(),
        Some(&host_snapshot),
    )
    .await;
    assert!(!cross_started);
    assert_eq!(
        cross_site["error"]["code"], "origin_mismatch",
        "{cross_site}"
    );
    assert_eq!(
        cross_site["error"]["detail"]["submission_diagnostics"]["terminal_rejection"],
        "request_origin"
    );
    assert!(!cross_site.to_string().contains(OTP_CANARY));
    assert!(sent_values.lock().unwrap().is_empty());

    // Call 3: Direct host fill on matching originating origin + host-owned snapshot pin succeeds once,
    // delivers OTP to browser, never echoes OTP into frame/diagnostics, and spends handle.
    *live_url.lock().unwrap() = SIGNIN_URL.into();
    let (reply, started) = super::super::handle_secret_fill(
        relay.as_ref(),
        &ctx,
        &thread,
        super::super::TabMethod::FillOneTimeCode,
        &json!({
            "secretRef": token,
            "submissionMode": "private"
        }),
        tab_ref.clone(),
        Some(&host_snapshot),
    )
    .await;
    assert!(started, "fill must report effect started: {reply}");
    assert_eq!(reply["result"]["v"]["filled"], true);
    assert_eq!(reply["result"]["v"]["delivery"], "complete");
    assert_eq!(
        reply["result"]["v"]["submission_diagnostics"]["schema_version"],
        1
    );
    assert_eq!(
        reply["result"]["v"]["submission_diagnostics"]["submission_mode"],
        "private"
    );
    assert!(!reply.to_string().contains(OTP_CANARY));
    assert_eq!(*sent_values.lock().unwrap(), vec![OTP_CANARY.to_owned()]);

    // Call 4: Reuse after spend fails closed.
    let (reuse, reuse_started) = super::super::handle_secret_fill(
        relay.as_ref(),
        &ctx,
        &thread,
        super::super::TabMethod::FillOneTimeCode,
        &json!({
            "secretRef": token
        }),
        tab_ref,
        Some(&host_snapshot),
    )
    .await;
    assert!(!reuse_started);
    assert_eq!(reuse["error"]["code"], "credential_unavailable");
    assert!(!reuse.to_string().contains(OTP_CANARY));
}

#[tokio::test]
async fn secret_fill_retries_once_with_fresh_ref_never_focused_fallback_and_fails_closed_on_status_err()
 {
    let (_dir, secrets, secret_ref) = make_secret_service(SIGNIN_ORIGIN).await;
    let thread = ThreadId::new("t");
    let seen_targets: Arc<Mutex<Vec<Option<u64>>>> = Arc::default();
    let seen_targets_desktop = seen_targets.clone();
    let read_in_part = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let read_in_part_desktop = read_in_part.clone();
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Status { .. } => Some(ok(Some(
            json!({"url": SIGNIN_URL, "title": "Sign in", "phase": "loaded"}),
        ))),
        ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
            "url": SIGNIN_URL,
            "title": "Sign in",
            "surfaceGeneration": 2,
            "truncated": read_in_part_desktop.load(std::sync::atomic::Ordering::SeqCst),
            "frames": [{"frameId": "main", "parentFrameId": null, "url": SIGNIN_URL}],
            "elements": [
                {"backendNodeId": 42, "role": "textbox", "name": "Password", "field": {"kind": "password"}}
            ]
        })))),
        ScreenTabRequest::FillSecret { target, .. } => {
            let node_id = match target {
                Some(goat2_contracts::screen_relay::ScreenTabTarget::Ref { element_ref }) => {
                    Some(element_ref.backend_node_id)
                }
                _ => None,
            };
            let mut list = seen_targets_desktop.lock().unwrap();
            list.push(node_id);
            if list.len() == 1 {
                Some(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::Unknown(
                        "locator_error:v1:stale_reference:element_not_found".into(),
                    ),
                    receipt: None,
                    diagnostic: None,
                })
            } else {
                Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
            }
        }
        other => desktop(other),
    });

    let s = supervisor(&relay, None);
    let _opened = cell(
        &s,
        "turn-retry",
        "c-open-1",
        &format!("await screen.openTab({{url: '{SIGNIN_URL}'}}); return 'ok';"),
    )
    .await;

    let policy = Arc::new(crate::screen::browser_policy::AllowAllBrowserPolicy);
    let hints = crate::screen::ScreenBindingHints::default();
    let ctx = super::super::TabCallCtx {
        thread: "t",
        run_id: "run-b3b",
        turn_id: "turn-b3b",
        cell_id: "cell-b3b",
        call_id: 1,
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        return_bytes: 65_536,
        image_bytes: 0,
        cursor_phases: None,
        secret_requests: Some(secrets.as_ref()),
        binding_hints: &hints,
        upload_roots: &[],
        site_notes: None,
        browser_policy: policy.as_ref(),
    };
    let original_el = json!({"backendNodeId": 10, "role": "textbox", "name": "Password", "field": {"kind": "password"}});
    let mut expected_body = String::new();
    super::super::observation::render_element_body(&mut expected_body, &original_el);
    let expected_sig = super::super::observation::row_metadata_sig(&original_el);
    let mut rows = std::collections::HashMap::new();
    rows.insert((None, 10), (expected_body, expected_sig));
    let host_snapshot = super::super::HostTabSnapshot {
        observation_id: "obs-1".into(),
        generation: 1,
        surface_generation: Some(1),
        observed_url: Some(SIGNIN_URL.into()),
        frames: None,
        rows,
    };

    let (reply, started) = super::super::handle_secret_fill(
        relay.as_ref(),
        &ctx,
        &thread,
        super::super::TabMethod::FillSecret,
        &json!({
            "secretRef": secret_ref.as_str(),
            "ref": {"backendNodeId": 10},
            "requestId": "req-retry-host-1"
        }),
        tab("env:t", "tab-1", 1),
        Some(&host_snapshot),
    )
    .await;
    assert!(started, "{reply}");
    // P1-7 proof: attempt 1 used stale node 10; retry resolved fresh node 42 via Observe (NEVER None!).
    assert_eq!(
        *seen_targets.lock().unwrap(),
        vec![Some(10), Some(42)],
        "retry must resolve fresh element index for the exact approved field and NEVER drop to focused field"
    );
    assert_eq!(reply["result"]["v"]["filled"], true);
    let events = reply["result"]["v"]["submission_diagnostics"]["attempt_events"]
        .as_array()
        .expect("attempt_events array");
    assert!(
        events.iter().any(|ev| ev["outcome"] == "retry_scheduled"
            && ev["locator_error"]["reason"] == "element_not_found"),
        "expected retry_scheduled event with element_not_found: {events:?}"
    );
    assert!(!reply.to_string().contains(SECRET_CANARY));
    // A fresh read that was cut may miss a second field like it: nothing is sent again.
    read_in_part.store(true, std::sync::atomic::Ordering::SeqCst);
    seen_targets.lock().unwrap().clear();
    // A secret is good for one fill.
    let (_dir_cut, secrets_cut, secret_cut) = make_secret_service(SIGNIN_ORIGIN).await;
    let ctx = super::super::TabCallCtx {
        call_id: 2,
        secret_requests: Some(secrets_cut.as_ref()),
        ..ctx
    };
    let args = json!({"secretRef": secret_cut.as_str(), "ref": {"backendNodeId": 10}, "requestId": "req-retry-host-2"});
    let method = super::super::TabMethod::FillSecret;
    let (tab_ref, known) = (tab("env:t", "tab-1", 1), Some(&host_snapshot));
    super::super::handle_secret_fill(relay.as_ref(), &ctx, &thread, method, &args, tab_ref, known)
        .await;
    assert_eq!(*seen_targets.lock().unwrap(), vec![Some(10)]);

    // P1-6 + P1-7 proof: if Status recheck fails, MUST fail closed (1 attempt) AND preserve
    // wire-encoded granular `not_user_visible` locator_error in error.detail.locator_error.
    let (_dir2, secrets2, secret_ref2) = make_secret_service(SIGNIN_ORIGIN).await;
    let attempts2 = Arc::new(Mutex::new(0u32));
    let attempts2_desktop = attempts2.clone();
    let status_calls = Arc::new(Mutex::new(0u32));
    let status_calls_desktop = status_calls.clone();
    let relay2 = super::relay();
    let _desktop2 = FakeDesktop::attach(&relay2, move |req| match req {
        ScreenTabRequest::Status { .. } => {
            let mut n = status_calls_desktop.lock().unwrap();
            *n += 1;
            if *n == 1 {
                Some(ok(Some(
                    json!({"url": SIGNIN_URL, "title": "Sign in", "phase": "loaded"}),
                )))
            } else {
                Some(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::Unavailable,
                    receipt: None,
                    diagnostic: None,
                })
            }
        }
        ScreenTabRequest::FillSecret { .. } => {
            *attempts2_desktop.lock().unwrap() += 1;
            Some(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unknown(
                    "locator_error:v1:stale_reference:not_user_visible:pwd-input".into(),
                ),
                receipt: None,
                diagnostic: None,
            })
        }
        other => desktop(other),
    });
    let s2 = supervisor(&relay2, None);
    let _opened2 = cell(
        &s2,
        "turn-retry-2",
        "c-open-2",
        &format!("await screen.openTab({{url: '{SIGNIN_URL}'}}); return 'ok';"),
    )
    .await;
    let ctx2 = super::super::TabCallCtx {
        thread: "t",
        run_id: "run-b3b",
        turn_id: "turn-b3b",
        cell_id: "cell-b3b",
        call_id: 3,
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        return_bytes: 65_536,
        image_bytes: 0,
        cursor_phases: None,
        secret_requests: Some(secrets2.as_ref()),
        binding_hints: &hints,
        upload_roots: &[],
        site_notes: None,
        browser_policy: policy.as_ref(),
    };
    let (reply2, started2) = super::super::handle_secret_fill(
        relay2.as_ref(),
        &ctx2,
        &thread,
        super::super::TabMethod::FillSecret,
        &json!({
            "secretRef": secret_ref2.as_str(),
            "ref": {"backendNodeId": 10},
            "requestId": "req-status-fail-closed"
        }),
        tab("env:t", "tab-1", 1),
        Some(&host_snapshot),
    )
    .await;
    assert!(!started2);
    assert_eq!(
        *attempts2.lock().unwrap(),
        1,
        "must fail closed and NEVER retry when Status recheck fails"
    );
    assert_eq!(reply2["error"]["code"], "stale_reference");
    assert_eq!(
        reply2["error"]["detail"]["locator_error"],
        json!({"field_id": "pwd-input", "reason": "not_user_visible"})
    );
    assert_eq!(
        reply2["error"]["detail"]["submission_diagnostics"]["terminal_rejection"],
        "request_origin"
    );
    assert!(!reply2.to_string().contains(SECRET_CANARY));
}
