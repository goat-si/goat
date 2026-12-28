//! The two commands a person answers the Google Workspace AI-transfer policy with. Mounted on the
//! local UI and owner-phone routers only: no agent tool, client frame or peer route reaches them.

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use goat2_contracts::{
    CommandError, GOOGLE_AI_TRANSFER_BLOCKED, GOOGLE_AI_TRANSFER_CONSENT_REQUIRED,
    GOOGLE_AI_TRANSFER_FINGERPRINT_STALE, GOOGLE_AI_TRANSFER_UNAVAILABLE,
    GoogleAiTransferConsentRequest, GoogleAiTransferPaidKeyRequest, GoogleAiTransferPolicyState,
    McpOAuthErrorBody, McpOAuthErrorCode,
};
use goat2_host_ports::api::{TransferCommandError, WsHost};
use goat2_host_ports::core::google_ai_transfer::TransferRefusal;
use goat2_host_ports::mcp_oauth::McpOAuthApi;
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
    command: impl FnOnce(&dyn WsHost) -> Result<GoogleAiTransferPolicyState, TransferCommandError>
    + Send
    + 'static,
) -> Response {
    let host = s.host.clone();
    let result = tokio::task::spawn_blocking(move || command(&*host))
        .await
        .unwrap_or(Err(TransferCommandError::Unavailable));
    let response = match result {
        Ok(state) => updated(&state),
        Err(error) => refusal(&error),
    };
    finish(s, headers, response)
}

/// The state after the change. Clients that only look for the flag keep working.
fn updated(state: &GoogleAiTransferPolicyState) -> Response {
    let mut body = json!(state);
    body["updated"] = json!(true);
    json_response(StatusCode::OK, body)
}

/// The status of one of the policy's codes. None for any other code.
fn status_of(code: &str) -> Option<StatusCode> {
    match code {
        GOOGLE_AI_TRANSFER_BLOCKED | GOOGLE_AI_TRANSFER_CONSENT_REQUIRED => {
            Some(StatusCode::FORBIDDEN)
        }
        GOOGLE_AI_TRANSFER_FINGERPRINT_STALE => Some(StatusCode::CONFLICT),
        GOOGLE_AI_TRANSFER_UNAVAILABLE => Some(StatusCode::SERVICE_UNAVAILABLE),
        _ => None,
    }
}

/// Why an app's server was not saved or switched on: the policy's own code, or the general one.
pub(super) fn save_failure_body(
    error: &CommandError,
    general: &str,
) -> (StatusCode, serde_json::Value) {
    let Some(status) = status_of(&error.reason) else {
        let body = json!({ "code": general, "message": error.message });
        return (StatusCode::BAD_REQUEST, body);
    };
    let mut body = json!({ "code": error.reason, "message": error.message });
    if let Some(reason) = error.details.as_ref().and_then(|d| d.get("reason")) {
        body["reason"] = reason.clone();
    }
    (status, body)
}

pub(super) fn save_failure(error: &CommandError, general: &str) -> Response {
    let (status, body) = save_failure_body(error, general);
    json_response(status, body)
}

/// Why a sign-in did not start. The policy's code comes with the closed error enum older clients read.
pub(crate) fn login_failure(
    api: &dyn McpOAuthApi,
    server: &str,
    error: McpOAuthErrorCode,
    status: StatusCode,
) -> Response {
    let refusal = api.connect_refusal(server);
    let Some((status, refusal)) = refusal.and_then(|r| Some((status_of(r.code())?, r))) else {
        return json_response(status, McpOAuthErrorBody::from(error));
    };
    let mut body = json!({
        "error": McpOAuthErrorCode::InvalidRequest,
        "code": refusal.code(),
        "message": refusal.message(),
    });
    if let TransferRefusal::Blocked {
        reason: Some(reason),
        ..
    } = refusal
    {
        body["reason"] = json!(reason);
    }
    json_response(status, body)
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

    async fn body(response: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn a_command_answers_with_the_updated_state() {
        let state: GoogleAiTransferPolicyState = serde_json::from_value(json!({
            "policy": "commercial_or_api_confirm", "providerInstanceId": "antigravity",
            "fingerprint": "f2", "canAttestPaidGeminiKey": true, "paidGeminiKeyAttested": true
        }))
        .unwrap();
        let body = body(updated(&state)).await;
        assert_eq!(body["policy"], "commercial_or_api_confirm");
        assert_eq!(body["fingerprint"], "f2");
        assert_eq!(body["paidGeminiKeyAttested"], true);
        assert_eq!(body["updated"], true);
    }

    struct Refusing(Option<TransferRefusal>);

    #[async_trait::async_trait]
    impl McpOAuthApi for Refusing {
        fn status(&self) -> goat2_contracts::McpOAuthStatusResponse {
            unreachable!()
        }
        async fn begin_login(
            &self,
            _: goat2_contracts::McpOAuthLoginRequest,
            _: &str,
        ) -> Result<goat2_contracts::McpOAuthLoginResponse, McpOAuthErrorCode> {
            unreachable!()
        }
        async fn complete_login(
            &self,
            _: goat2_host_ports::mcp_oauth::McpOAuthCallback,
        ) -> Result<String, McpOAuthErrorCode> {
            unreachable!()
        }
        async fn revoke(&self, _: &str) -> Result<(), McpOAuthErrorCode> {
            unreachable!()
        }
        fn connect_refusal(&self, _: &str) -> Option<TransferRefusal> {
            self.0.clone()
        }
    }

    #[tokio::test]
    async fn a_refused_connection_names_the_policy_code_on_sign_in_and_install() {
        let blocked = TransferRefusal::Blocked {
            reason: Some("why".into()),
            about: Default::default(),
        };
        for (refusal, status) in [
            (blocked, 403),
            (
                TransferRefusal::ConsentRequired {
                    about: Default::default(),
                },
                403,
            ),
            (TransferRefusal::FingerprintStale, 409),
            (TransferRefusal::Unavailable, 503),
        ] {
            let error = CommandError::from(refusal.clone());
            let code = refusal.code();
            let sign_in = login_failure(
                &Refusing(Some(refusal)),
                "gmail",
                McpOAuthErrorCode::InvalidRequest,
                StatusCode::BAD_REQUEST,
            );
            for response in [sign_in, save_failure(&error, "mcp_sync_failed")] {
                assert_eq!(response.status().as_u16(), status, "{code}");
                let body = body(response).await;
                assert_eq!(body["code"], code);
                assert_eq!(
                    body.get("reason").is_some(),
                    code == GOOGLE_AI_TRANSFER_BLOCKED
                );
            }
        }
        // Any other failure keeps its own answer.
        let other = login_failure(
            &Refusing(None),
            "notion",
            McpOAuthErrorCode::Discovery,
            StatusCode::BAD_GATEWAY,
        );
        assert_eq!(other.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(body(other).await["error"], "discovery");
    }
}
