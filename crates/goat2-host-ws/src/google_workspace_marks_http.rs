//! Why a chat is marked as holding Google Workspace data, and taking a mark off that is not true.
//! Mounted on the local UI and owner-phone routers only: no agent tool, client frame or peer route
//! reaches it.

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use goat2_contracts::{
    GOOGLE_AI_TRANSFER_UNAVAILABLE, GOOGLE_WORKSPACE_MARK_KEPT, GoogleWorkspaceMarkReview,
    GoogleWorkspaceMarkReviewRequest, GoogleWorkspaceMarks,
};
use goat2_host_ports::api::WorkspaceMarkError;
use serde_json::json;

use super::{
    ConnectorsHttpState, check_auth, finish, json_response, read_json, reject_remote_mutation,
};

pub(super) async fn get_marks(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let host = s.host.clone();
    let marks = tokio::task::spawn_blocking(move || host.google_workspace_marks()).await;
    let response = match marks {
        Ok(marks) => json_response(StatusCode::OK, json!(GoogleWorkspaceMarks { marks })),
        Err(_) => answer(Err(WorkspaceMarkError::Unavailable)),
    };
    finish(&s, &headers, response)
}

pub(super) async fn post_review(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: GoogleWorkspaceMarkReviewRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let host = s.host.clone();
    let result = tokio::task::spawn_blocking(move || host.review_google_workspace_mark(&req))
        .await
        .unwrap_or(Err(WorkspaceMarkError::Unavailable));
    finish(&s, &headers, answer(result))
}

fn answer(result: Result<GoogleWorkspaceMarkReview, WorkspaceMarkError>) -> Response {
    let (status, body) = match result {
        Ok(review) => (StatusCode::OK, json!(review)),
        Err(WorkspaceMarkError::Kept(review)) => {
            let mut body = json!(review);
            body["code"] = json!(GOOGLE_WORKSPACE_MARK_KEPT);
            body["message"] = json!("The mark was not cleared. Look at where the data came from.");
            (StatusCode::CONFLICT, body)
        }
        Err(WorkspaceMarkError::UnknownThread) => (
            StatusCode::NOT_FOUND,
            json!({ "code": "thread_not_found", "message": "This chat is not on this machine." }),
        ),
        Err(WorkspaceMarkError::Unavailable) => (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "code": GOOGLE_AI_TRANSFER_UNAVAILABLE,
                "message": "GOAT could not look through this chat right now. Try again.",
            }),
        ),
    };
    json_response(status, body)
}
