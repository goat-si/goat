//! The two commands a person answers the Google Workspace AI-transfer policy with. Mounted on the
//! local UI and owner-phone routers only: no agent tool, client frame or peer route reaches them.

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use goat2_contracts::{
    GOOGLE_AI_TRANSFER_BLOCKED, GOOGLE_AI_TRANSFER_FINGERPRINT_STALE,
    GOOGLE_AI_TRANSFER_UNAVAILABLE, GoogleAiTransferConsentRequest, GoogleAiTransferPaidKeyRequest,
};
use goat2_host_ports::api::{TransferCommandError, WsHost};
use serde_json::json;

use super::{
    ConnectorsHttpState, check_auth, finish, json_response, read_json, reject_remote_mutation,
};

pub(super) async fn post_consent(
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
    let req: GoogleAiTransferConsentRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    run(&s, &headers, move |host| {
        host.set_google_ai_transfer_consent(&req.connector_id, &req.fingerprint, req.consented)
    })
    .await
}

pub(super) async fn post_paid_key(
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
    let req: GoogleAiTransferPaidKeyRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    run(&s, &headers, move |host| {
        host.set_google_ai_transfer_paid_key(
            &req.provider_instance_id,
            &req.fingerprint,
            req.attested,
        )
    })
    .await
}

/// Saves off the async threads: both commands write a file.
async fn run(
    s: &ConnectorsHttpState,
    headers: &HeaderMap,
    command: impl FnOnce(&dyn WsHost) -> Result<(), TransferCommandError> + Send + 'static,
) -> Response {
    let host = s.host.clone();
    let result = tokio::task::spawn_blocking(move || command(&*host))
        .await
        .unwrap_or(Err(TransferCommandError::Unavailable));
    let response = match result {
        Ok(()) => json_response(StatusCode::OK, json!({ "updated": true })),
        Err(error) => refusal(&error),
    };
    finish(s, headers, response)
}

fn refusal(error: &TransferCommandError) -> Response {
    let (status, code, message) = match error {
        TransferCommandError::InvalidConnector => (
            StatusCode::BAD_REQUEST,
            "invalid_connector_id",
            "This is not a Google Workspace connector.",
        ),
        TransferCommandError::UnknownProvider => (
            StatusCode::NOT_FOUND,
            "unknown_provider",
            "This provider is not set up on this machine.",
        ),
        TransferCommandError::FingerprintStale => (
            StatusCode::CONFLICT,
            GOOGLE_AI_TRANSFER_FINGERPRINT_STALE,
            "The AI account, plan or key changed. Review it and try again.",
        ),
        TransferCommandError::KeyNotAttestable => (
            StatusCode::BAD_REQUEST,
            "google_ai_transfer_key_not_attestable",
            "GOAT cannot tell which Gemini API key this provider uses.",
        ),
        TransferCommandError::Blocked(_) => (
            StatusCode::FORBIDDEN,
            GOOGLE_AI_TRANSFER_BLOCKED,
            "This AI account cannot receive Google Workspace data.",
        ),
        TransferCommandError::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            GOOGLE_AI_TRANSFER_UNAVAILABLE,
            "GOAT could not check or save this right now. Try again.",
        ),
    };
    let mut body = json!({ "code": code, "message": message });
    if let TransferCommandError::Blocked(Some(reason)) = error {
        body["reason"] = json!(reason);
    }
    json_response(status, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refusals_have_the_agreed_status_and_code() {
        for (error, status, code) in [
            (
                TransferCommandError::FingerprintStale,
                409,
                "google_ai_transfer_fingerprint_stale",
            ),
            (
                TransferCommandError::Blocked(Some("why".into())),
                403,
                "google_ai_transfer_blocked",
            ),
            (
                TransferCommandError::Unavailable,
                503,
                "google_ai_transfer_unavailable",
            ),
            (
                TransferCommandError::InvalidConnector,
                400,
                "invalid_connector_id",
            ),
            (
                TransferCommandError::UnknownProvider,
                404,
                "unknown_provider",
            ),
            (
                TransferCommandError::KeyNotAttestable,
                400,
                "google_ai_transfer_key_not_attestable",
            ),
        ] {
            let response = refusal(&error);
            assert_eq!(response.status().as_u16(), status, "{error:?}");
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["code"], code);
            if matches!(error, TransferCommandError::Blocked(_)) {
                assert_eq!(body["reason"], "why");
            }
        }
    }
}
