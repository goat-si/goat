//! Support Share HTTP routes (`POST /diagnostics/support-share` and
//! `POST /diagnostics/support-share.zip`): authenticated, CORS-guarded, `no-store` redacted
//! diagnostic bundle endpoints backed by `goat2-host-diagnostics::support_share`.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::diagnostics::{
    BotAutonomyDiagnostics, MAX_PROBLEM_REPORT_BODY_BYTES, SUPPORT_SHARE_ZIP_CONTENT_TYPE,
    SupportShareError, SupportShareRequest, build_support_share, support_share_zip_file_name,
};
use crate::http_guard::HttpGuard;

/// JSON preview + manifest route.
pub const SUPPORT_SHARE_JSON_PATH: &str = "/diagnostics/support-share";
/// Verified `.zip` archive download route.
pub const SUPPORT_SHARE_ZIP_PATH: &str = "/diagnostics/support-share.zip";

#[derive(Clone)]
struct SupportShareState {
    host: Arc<dyn WsHost>,
    ui_token: String,
    guard: HttpGuard,
}

pub(crate) fn router(host: Arc<dyn WsHost>, ui_token: String, guard: HttpGuard) -> Router {
    Router::new()
        .route(
            SUPPORT_SHARE_JSON_PATH,
            post(handle_json).options(handle_preflight),
        )
        .route(
            SUPPORT_SHARE_ZIP_PATH,
            post(handle_zip).options(handle_preflight),
        )
        .with_state(SupportShareState {
            host,
            ui_token,
            guard,
        })
}

async fn handle_preflight(State(state): State<SupportShareState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.guard,
        &headers,
        "POST, OPTIONS",
        "authorization, content-type",
    )
}

async fn handle_json(
    State(state): State<SupportShareState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = build_response(&state, &headers, body, false).await;
    attach_no_store_headers(&mut response);
    attach_origin_cors(&state.guard, &headers, &mut response);
    response
}

async fn handle_zip(
    State(state): State<SupportShareState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = build_response(&state, &headers, body, true).await;
    attach_no_store_headers(&mut response);
    attach_origin_cors(&state.guard, &headers, &mut response);
    response
}

async fn build_response(
    state: &SupportShareState,
    headers: &HeaderMap,
    body: Body,
    as_zip: bool,
) -> Response {
    if !auth_ok(headers, &state.ui_token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let bytes = match read_bounded_body(headers, body, MAX_PROBLEM_REPORT_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(refused) => return *refused,
    };
    let request: SupportShareRequest = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(err) => {
            return json_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": err.to_string() }),
            );
        }
    };
    if let Err(err) = request.validate() {
        return json_response(StatusCode::BAD_REQUEST, json!({ "error": err.to_string() }));
    }
    let Some(report) = state.host.build_problem_report(request.report).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let autonomy = request
        .include_autonomy_summary
        .then(BotAutonomyDiagnostics::default);
    let forbidden_needles = vec![state.ui_token.clone()];
    let host = Arc::clone(&state.host);
    match build_support_share(report, autonomy, &forbidden_needles, |s| {
        host.redact_dynamic_secrets(s)
    }) {
        Ok((bundle, zip_bytes)) => {
            if as_zip {
                let mut response = zip_bytes.into_response();
                let h = response.headers_mut();
                h.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(SUPPORT_SHARE_ZIP_CONTENT_TYPE),
                );
                if let Ok(value) = HeaderValue::from_str(&format!(
                    "attachment; filename=\"{}\"",
                    support_share_zip_file_name(&bundle.manifest.report_id)
                )) {
                    h.insert(header::CONTENT_DISPOSITION, value);
                }
                h.insert(
                    header::ACCESS_CONTROL_EXPOSE_HEADERS,
                    HeaderValue::from_static("content-disposition"),
                );
                response
            } else {
                json_response(StatusCode::OK, json!(bundle))
            }
        }
        Err(SupportShareError::RedactionVerificationFailed) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "support share refused: post-redaction verification failed" }),
        ),
        Err(SupportShareError::ArchiveTooLarge) => json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "error": "support share refused: diagnostic archive exceeds size limit" }),
        ),
        Err(SupportShareError::ArchiveWriteFailed(_)) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "support share archive build failed" }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::Request;
    use tower::ServiceExt as _;

    struct FakeSupportHost;

    #[async_trait::async_trait]
    impl WsHost for FakeSupportHost {
        async fn build_problem_report(
            &self,
            request: crate::diagnostics::ProblemReportRequest,
        ) -> Option<crate::diagnostics::ProblemReportBundle> {
            Some(crate::diagnostics::build_problem_report(
                crate::diagnostics::ProblemReportInput {
                    request,
                    diagnostics: Some(json!({
                        "detail": "vault VAULT_TOK_SECRET and ui tok_secret_ui_123"
                    })),
                    thread_outline: None,
                    transcript_turns: Vec::new(),
                    private_literals: crate::diagnostics::PrivateLiterals::default(),
                },
            ))
        }

        fn redact_dynamic_secrets(&self, text: &str) -> String {
            text.replace("VAULT_TOK_SECRET", "[REDACTED_VAULT]")
        }
    }

    #[tokio::test]
    async fn support_share_http_enforces_auth_redacts_secrets_and_serves_verified_zip() {
        let app = router(
            Arc::new(FakeSupportHost),
            "tok_secret_ui_123".to_owned(),
            HttpGuard::default(),
        );

        // Unauthorized rejected.
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(SUPPORT_SHARE_JSON_PATH)
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"category":"broken","summary":"hi"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Authenticated JSON preview returns manifest + redaction proof without leaked secrets.
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(SUPPORT_SHARE_JSON_PATH)
                    .header("authorization", "Bearer tok_secret_ui_123")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"category":"broken","summary":"bug VAULT_TOK_SECRET","includeDiagnostics":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(!text.contains("VAULT_TOK_SECRET"), "vault secret leaked: {text}");
        assert!(!text.contains("tok_secret_ui_123"), "ui token leaked: {text}");
        assert!(text.contains("\"verified\":true") || text.contains("\"verified\": true"));

        // Authenticated ZIP download returns valid archive with support-share.json manifest.
        let zip_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(SUPPORT_SHARE_ZIP_PATH)
                    .header("authorization", "Bearer tok_secret_ui_123")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"category":"broken","summary":"zip check","includeDiagnostics":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(zip_res.status(), StatusCode::OK);
        assert_eq!(
            zip_res.headers().get(header::CONTENT_TYPE).unwrap(),
            SUPPORT_SHARE_ZIP_CONTENT_TYPE
        );
        let zip_bytes = to_bytes(zip_res.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
        assert!(archive.by_name("support-share.json").is_ok());
        assert!(archive.by_name("autonomy.json").is_ok());
        assert!(archive.by_name("report.json").is_ok());
    }
}
