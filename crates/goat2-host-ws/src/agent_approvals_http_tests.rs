use std::sync::Mutex;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, header};
use goat2_contracts::ControlApprovalsSnapshot;
use tower_service::Service;

use super::*;

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl AgentApprovals for Fake {
    async fn control_approvals(&self) -> Result<ControlApprovalsSnapshot, SurfaceError> {
        self.calls.lock().unwrap().push("list".into());
        Ok(ControlApprovalsSnapshot {
            server_now_ms: 5,
            leases: Vec::new(),
            receipts: Vec::new(),
        })
    }

    async fn revoke_control_lease(&self, lease_id: String) -> Result<(), SurfaceError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("revoke {lease_id}"));
        Ok(())
    }

    async fn undo_control_run(&self, receipt_id: String) -> Result<(), SurfaceError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("undo {receipt_id}"));
        Err(SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "nothing_to_undo",
            "No step of this run can be taken back.",
            false,
        ))
    }
}

async fn call(host: &Arc<Fake>, method: &str, path: &str, token: &str, body: &str) -> Response {
    let mut app = router(host.clone(), "ui-token".into(), HttpGuard::for_server(1));
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap();
    app.call(request).await.unwrap()
}

async fn json_of(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024).await;
    serde_json::from_slice(&bytes.unwrap()).unwrap()
}

#[tokio::test]
async fn only_the_ui_token_reads_and_changes_approvals_and_nothing_is_stored() {
    let host = Arc::new(Fake::default());
    let calls = [
        ("GET", APPROVALS_PATH, ""),
        ("POST", REVOKE_PATH, r#"{"leaseId":"lease_1"}"#),
        ("POST", UNDO_PATH, r#"{"receiptId":"ctl_1"}"#),
    ];
    for (method, path, body) in calls {
        let refused = call(&host, method, path, "an-agents-token", body).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(refused.headers()[header::CACHE_CONTROL], "no-store");
    }
    assert!(host.calls.lock().unwrap().is_empty());

    let listed = call(&host, "GET", APPROVALS_PATH, "ui-token", "").await;
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(listed.headers()[header::CACHE_CONTROL], "no-store");
    let listed = json_of(listed).await;
    assert_eq!(
        listed,
        json!({ "serverNowMs": 5, "leases": [], "receipts": [] })
    );
    let revoked = call(&host, "POST", REVOKE_PATH, "ui-token", calls[1].2).await;
    assert_eq!(revoked.status(), StatusCode::OK);
    let undone = call(&host, "POST", UNDO_PATH, "ui-token", calls[2].2).await;
    assert_eq!(undone.status(), StatusCode::CONFLICT);
    assert_eq!(json_of(undone).await["code"], "nothing_to_undo");
    let calls = host.calls.lock().unwrap().clone();
    assert_eq!(calls, ["list", "revoke lease_1", "undo ctl_1"]);
}

#[tokio::test]
async fn a_body_with_anything_else_in_it_is_refused() {
    let host = Arc::new(Fake::default());
    for body in ["", "{}", r#"{"leaseId":"l","all":true}"#] {
        let refused = call(&host, "POST", REVOKE_PATH, "ui-token", body).await;
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    assert!(host.calls.lock().unwrap().is_empty());
}
