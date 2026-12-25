//! Google Workspace content at the gateway: which requests mark their thread as holding private
//! content, and that no log line holds what a server answered or what a call asked.

use std::io::Write;
use std::sync::atomic::AtomicUsize;

use goat2_contracts::ToolApprovalTier;

use super::tiers::{CountingClassifier, Rig, call, post, rig};
use super::*;

/// An AI account that may receive Google Workspace data. These tests are about what happens then.
struct MayReceive;

impl McpOAuthScope for MayReceive {
    fn allows(&self, _thread_id: &str, _server: &str) -> bool {
        true
    }
    fn workspace_transfer(
        &self,
        _thread_id: &str,
        _connectors: &std::collections::BTreeSet<String>,
        _record: bool,
    ) -> Result<(), crate::oauth::TransferDenial> {
        Ok(())
    }
}

/// The rig's connector, installed from the Google Calendar preset.
fn as_google_calendar(r: &Rig) {
    r.e.broker.set_scope(Arc::new(MayReceive));
    let mut rec = r.svc.registry.get("fake").unwrap();
    rec.catalog_preset_id = Some("google-calendar".into());
    r.svc.registry.upsert(rec).unwrap();
}

#[tokio::test]
async fn a_google_content_request_marks_its_thread() {
    let r = rig(None).await;
    // Another connector never marks.
    let (status, body) = post(&r, &call(1, "list_messages", json!({}))).await;
    assert_eq!(status, 200, "{body}");
    assert!(!r.svc.has_private_output("thr-1"));

    as_google_calendar(&r);
    // Starting a session and listing tools reads nothing of the person's.
    for method in ["initialize", "tools/list", "notifications/initialized"] {
        post(
            &r,
            &json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": {}}),
        )
        .await;
    }
    assert!(!r.svc.has_private_output("thr-1"));

    let (status, body) = post(&r, &call(3, "list_messages", json!({}))).await;
    assert_eq!(status, 200, "{body}");
    assert!(r.svc.has_private_output("thr-1"));
    assert!(!r.svc.has_private_output("thr-2"));
}

#[tokio::test]
async fn a_call_held_for_approval_marks_its_thread_too() {
    let r = rig(None).await;
    as_google_calendar(&r);
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    let (status, body) = post(&r, &call(1, "create_page", json!({"title": "x"}))).await;
    assert_eq!(status, 403, "{body}");
    assert!(r.svc.has_private_output("thr-1"));
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every level of every crate on the path, the HTTP client included. The test runtime has one
/// thread, so the fake server, the gateway and the client all log into the capture.
#[tokio::test]
async fn no_log_level_holds_answers_arguments_or_classifier_words() {
    const BODY: &str = "BODY_CANARY Falcon launch with Dana";
    const ARGUMENT: &str = "ARGUMENT_CANARY offsite in Lisbon";
    const REASON: &str = "REASON_CANARY invites Dana to the offsite";
    let classifier = Arc::new(CountingClassifier {
        calls: AtomicUsize::new(0),
        answer: json!({"verdict": "ask", "confidence": 0.9, "reason": REASON}),
    });
    let r = rig(Some(classifier)).await;
    as_google_calendar(&r);

    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _capturing = tracing::subscriber::set_default(subscriber);

    let args = json!({"query": ARGUMENT});
    let result = |value: Value| json!({"jsonrpc": "2.0", "id": 7, "result": value}).to_string();
    for (status, body) in [
        (
            200,
            result(json!({"content": [{"type": "text", "text": BODY}]})),
        ),
        (
            200,
            result(json!({"isError": true, "content": [{"type": "text", "text": BODY}]})),
        ),
        (
            200,
            json!({"jsonrpc": "2.0", "id": 7, "error": {"code": -32000, "message": BODY}})
                .to_string(),
        ),
        (200, format!("<html>{BODY}</html>")),
        (400, json!({"error": {"message": BODY}}).to_string()),
        (403, json!({"error": {"message": BODY}}).to_string()),
        (500, format!("internal error: {BODY}")),
    ] {
        // A page sent as a successful JSON answer is refused, since no engine can read it.
        let expected = if status == 200 && body.starts_with('<') {
            "mcp_gateway_unreadable_answer"
        } else {
            "BODY_CANARY"
        };
        *r.e.fake.mcp_body_override.lock().unwrap() =
            Some((StatusCode::from_u16(status).unwrap(), body));
        let (_, answer) = post(&r, &call(7, "list_messages", args.clone())).await;
        assert!(
            answer.to_string().contains(expected),
            "the agent still gets the answer: {answer}"
        );
        // The host's own reads of the same answers: the tool list, a draft and a peer's call.
        let _ =
            r.e.broker
                .verify_and_sync_connector_surface("fake", None, true, None)
                .await;
        let url = format!("{}/mcp", base(&r.e.fake));
        let _ =
            r.e.broker
                .resolve_peer_draft("fake", None, true, &url, "d-1", None)
                .await;
        let _ =
            r.e.broker
                .forward_peer_mcp_call(
                    "fake",
                    None,
                    true,
                    false,
                    &url,
                    &call(8, "list_messages", args.clone()),
                )
                .await;
    }
    *r.e.fake.mcp_body_override.lock().unwrap() = None;

    // The classifier asks for a person and says why in its own words.
    r.svc
        .set_tool_tier("fake", "create_page", Some(ToolApprovalTier::AutoReview))
        .unwrap();
    r.svc
        .provenance
        .record_run_start("thr-1", "run-1", true, false, false, false, false, false);
    let (status, body) = post(&r, &call(9, "create_page", args)).await;
    assert_eq!(status, 403, "{body}");

    let log = String::from_utf8_lossy(&captured.0.lock().unwrap()).into_owned();
    assert!(
        log.contains("auto review escalated a connector call"),
        "the capture sees the gateway's own lines"
    );
    for canary in ["BODY_CANARY", "ARGUMENT_CANARY", "REASON_CANARY"] {
        let line = log.lines().find(|line| line.contains(canary));
        assert_eq!(line, None, "{canary} reached a log line");
    }
    assert!(log.contains("reason=\"classifier_reason\""));
}
