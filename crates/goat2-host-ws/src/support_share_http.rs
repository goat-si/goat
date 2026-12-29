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

use crate::account_http::json_response;
use crate::api::WsHost;
use crate::diagnostics::{
    BotAutonomyDiagnostics, MAX_PROBLEM_REPORT_BODY_BYTES, SUPPORT_SHARE_ZIP_CONTENT_TYPE,
    SupportShareError, SupportShareRequest, build_support_share, support_share_zip_file_name,
};
use crate::http_common::{
    ErrorEnvelope, HttpSurfaceGuard, check_bearer_auth, finish_no_store, preflight,
    read_bounded_json,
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

impl HttpSurfaceGuard for SupportShareState {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::StatusOnly;
    fn http_guard(&self) -> Option<&HttpGuard> {
        Some(&self.guard)
    }
    fn ui_token(&self) -> Option<&str> {
        Some(&self.ui_token)
    }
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
    preflight(
        &state,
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
    let response = build_response(&state, &headers, body, false).await;
    finish_no_store(
        &state,
        &headers,
        response.unwrap_or_else(|refused| *refused),
    )
}

async fn handle_zip(
    State(state): State<SupportShareState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let response = build_response(&state, &headers, body, true).await;
    finish_no_store(
        &state,
        &headers,
        response.unwrap_or_else(|refused| *refused),
    )
}

async fn build_response(
    state: &SupportShareState,
    headers: &HeaderMap,
    body: Body,
    as_zip: bool,
) -> Result<Response, Box<Response>> {
    check_bearer_auth(state, headers)?;
    let request: SupportShareRequest =
        read_bounded_json(state, headers, body, MAX_PROBLEM_REPORT_BODY_BYTES, |err| {
            let why = json!({ "error": err.to_string() });
            json_response(StatusCode::UNPROCESSABLE_ENTITY, why)
        })
        .await?;
    if let Err(err) = request.validate() {
        return Ok(json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": err.to_string() }),
        ));
    }
    let Some(report) = state.host.build_problem_report(request.report).await else {
        return Ok(StatusCode::SERVICE_UNAVAILABLE.into_response());
    };
    let autonomy = request
        .include_autonomy_summary
        .then(BotAutonomyDiagnostics::default);
    let forbidden_needles = vec![state.ui_token.clone()];
    let host = Arc::clone(&state.host);
    let answer = match build_support_share(report, autonomy, &forbidden_needles, |s| {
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
    };
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    use goat2_contracts::ThreadId;
    use tokio::sync::broadcast;

    struct FakeSupportHost;

    #[async_trait::async_trait]
    impl WsHost for FakeSupportHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }
        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }
        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }
        fn ui_token(&self) -> String {
            "tok_secret_ui_123".to_owned()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            unimplemented!("not used in support share http tests")
        }
        fn bots(&self) -> Vec<crate::api::BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> broadcast::Receiver<crate::api::CardUpdate> {
            broadcast::channel(1).1
        }
        fn watch_thread(
            &self,
            _thread_id: &ThreadId,
        ) -> (
            broadcast::Receiver<crate::api::ThreadLive>,
            Vec<crate::api::StreamingItem>,
        ) {
            (broadcast::channel(1).1, Vec::new())
        }
        fn live_streams(
            &self,
            _thread_id: &ThreadId,
            _streams: &[u64],
        ) -> std::collections::HashSet<u64> {
            std::collections::HashSet::new()
        }
        fn running_items(&self, _thread_id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _thread_id: &ThreadId,
            _item: &Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
        async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
            unimplemented!("not used in support share http tests")
        }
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

    async fn spawn_app() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let guard = HttpGuard::for_server(addr.port());
        let app = router(
            Arc::new(FakeSupportHost),
            "tok_secret_ui_123".to_owned(),
            guard.clone(),
        )
        .layer(axum::middleware::from_fn_with_state(
            guard,
            crate::http_guard::middleware,
        ));
        let handle = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    #[tokio::test]
    async fn support_share_http_enforces_auth_redacts_secrets_and_serves_verified_zip() {
        let (base, server) = spawn_app().await;
        let client = reqwest::Client::new();

        // Unauthorized rejected.
        let unauth = client
            .post(format!("{base}{SUPPORT_SHARE_JSON_PATH}"))
            .header("content-type", "application/json")
            .body(r#"{"category":"broken","summary":"hi"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status().as_u16(), StatusCode::UNAUTHORIZED.as_u16());

        // Authenticated JSON preview returns manifest + redaction proof without leaked secrets.
        let res = client
            .post(format!("{base}{SUPPORT_SHARE_JSON_PATH}"))
            .header("authorization", "Bearer tok_secret_ui_123")
            .header("content-type", "application/json")
            .body(r#"{"category":"broken","summary":"bug VAULT_TOK_SECRET","includeDiagnostics":true}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), StatusCode::OK.as_u16());
        let text = res.text().await.unwrap();
        assert!(
            !text.contains("VAULT_TOK_SECRET"),
            "vault secret leaked: {text}"
        );
        assert!(
            !text.contains("tok_secret_ui_123"),
            "ui token leaked: {text}"
        );
        let preview: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(
            text.contains(r#""verified":true"#),
            "redaction proof missing: {preview}"
        );

        // Authenticated ZIP download returns valid archive with support-share.json manifest.
        let zip_res = client
            .post(format!("{base}{SUPPORT_SHARE_ZIP_PATH}"))
            .header("authorization", "Bearer tok_secret_ui_123")
            .header("content-type", "application/json")
            .body(r#"{"category":"broken","summary":"zip check","includeDiagnostics":true}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(zip_res.status().as_u16(), StatusCode::OK.as_u16());
        assert_eq!(
            zip_res
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap(),
            SUPPORT_SHARE_ZIP_CONTENT_TYPE
        );
        let zip_bytes = zip_res.bytes().await.unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
        assert!(archive.by_name("support-share.json").is_ok());
        assert!(archive.by_name("autonomy.json").is_ok());
        assert!(archive.by_name("report.json").is_ok());
        server.abort();
    }
}
