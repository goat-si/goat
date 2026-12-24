//! `POST /api/connectors/google-disconnect-preview` and `…/google-disconnect-purge`: what a disconnect
//! of a Google Workspace connector removes, and the disconnect itself. Mounted for the local UI (its
//! token and the origin guard) and for an owner phone (behind `require_owner_phone_account_access`,
//! so without either). Both act on this machine only: a request that names another machine is
//! refused. Requests are not logged, and every answer is `no-store`.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use goat2_contracts::{
    CONNECTORS_CLIENT_CAPABILITIES_PARAM, GOOGLE_DISCONNECT_PREVIEW_CAPABILITY,
    GOOGLE_DISCONNECT_PREVIEW_PATH, GOOGLE_DISCONNECT_PURGE_PATH, GoogleDisconnectPreviewRequest,
    GoogleDisconnectPurgeRequest,
};
use goat2_host_ports::google_disconnect::GoogleDisconnectApi;
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::{Reason, Refusal, WsHost};
use crate::http_guard::HttpGuard;

const MAX_BODY_BYTES: usize = 4 * 1024;

#[derive(Clone)]
struct DisconnectState {
    host: Arc<dyn WsHost>,
    /// The local UI's token and origin guard. None on the phone router, whose gate ran before.
    local: Option<(String, HttpGuard)>,
}

/// The local UI's routes.
pub fn router(host: Arc<dyn WsHost>, ui_token: String, http_guard: HttpGuard) -> Router {
    routes(DisconnectState {
        host,
        local: Some((ui_token, http_guard)),
    })
}

/// The owner phone's routes. The caller puts them behind the owner-phone gate.
pub fn phone_router(host: Arc<dyn WsHost>) -> Router {
    routes(DisconnectState { host, local: None })
}

fn routes(state: DisconnectState) -> Router {
    Router::new()
        .route(
            GOOGLE_DISCONNECT_PREVIEW_PATH,
            post(preview).options(preflight),
        )
        .route(GOOGLE_DISCONNECT_PURGE_PATH, post(purge).options(preflight))
        .with_state(state)
}

async fn preflight(State(s): State<DisconnectState>, headers: HeaderMap) -> Response {
    match &s.local {
        Some((_, guard)) => cors_preflight_response(
            guard,
            &headers,
            "POST, OPTIONS",
            "Authorization, Content-Type",
        ),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn preview(
    State(s): State<DisconnectState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let answer = async {
        let (api, req) =
            admit::<GoogleDisconnectPreviewRequest>(&s, query.as_deref(), &headers, body).await?;
        let preview = api.preview(&req.connector_id).await.map_err(refused)?;
        Ok(json_response(StatusCode::OK, json!(preview)))
    };
    finish(&s, &headers, answer.await)
}

async fn purge(
    State(s): State<DisconnectState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let answer = async {
        let (api, req) =
            admit::<GoogleDisconnectPurgeRequest>(&s, query.as_deref(), &headers, body).await?;
        if !req.confirm_purge {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "confirmation_required",
                "Nothing was changed. Send confirmPurge: true after the person confirmed the preview.",
            ));
        }
        let result = api.purge(&req.connector_id).await.map_err(refused)?;
        Ok(json_response(StatusCode::OK, json!(result)))
    };
    finish(&s, &headers, answer.await)
}

/// `googleDisconnectPurgeSupported` for the client that sent `query`. Native clients open new Google
/// connections on this alone, so each of the three has to hold.
pub(crate) fn purge_supported(host: &dyn WsHost, query: Option<&str>) -> bool {
    all_in_place(
        host.google_disconnect_api().is_some(),
        host.google_ai_transfer_enforced(),
        shows_preview(query),
    )
}

fn all_in_place(removes_data: bool, enforces_ai_transfer: bool, shows_preview: bool) -> bool {
    removes_data && enforces_ai_transfer && shows_preview
}

/// Whether the client said that it shows the preview. One that says nothing does not.
fn shows_preview(query: Option<&str>) -> bool {
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .filter(|(key, _)| key == CONNECTORS_CLIENT_CAPABILITIES_PARAM)
        .any(|(_, list)| {
            list.split(',')
                .any(|one| one == GOOGLE_DISCONNECT_PREVIEW_CAPABILITY)
        })
}

type Admitted<T> = Result<(Arc<dyn GoogleDisconnectApi>, T), Box<Response>>;

/// The checks both routes make before they touch anything: token, this machine, body, service.
async fn admit<T: serde::de::DeserializeOwned>(
    s: &DisconnectState,
    query: Option<&str>,
    headers: &HeaderMap,
    body: Body,
) -> Admitted<T> {
    if let Some((token, _)) = &s.local
        && !auth_ok(headers, token)
    {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Missing or invalid host UI bearer token.",
        ));
    }
    let other_machine = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .filter(|(key, _)| key == "machine" || key == "scopeMachine")
        .any(|(_, id)| s.host.this_machine().is_none_or(|m| m.node_id != *id));
    if other_machine {
        return Err(error(
            StatusCode::FORBIDDEN,
            "local_machine_only",
            "Disconnect this connector on the machine it is installed on.",
        ));
    }
    let bytes = read_bounded_body(headers, body, MAX_BODY_BYTES).await?;
    let request = serde_json::from_slice(&bytes).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_json",
            "Invalid JSON request body.",
        )
    })?;
    let api = s.host.google_disconnect_api().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "connectors_unavailable",
            "Connector service unavailable.",
        )
    })?;
    Ok((api, request))
}

fn error(status: StatusCode, code: &str, message: &str) -> Box<Response> {
    Box::new(json_response(
        status,
        json!({ "code": code, "message": message }),
    ))
}

fn refused(refusal: Refusal) -> Box<Response> {
    let (status, code) = match refusal.code {
        Reason::InvalidRequest => (StatusCode::BAD_REQUEST, "not_a_google_connector"),
        Reason::NotAvailable => (StatusCode::CONFLICT, "disconnect_unfinished"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "disconnect_failed"),
    };
    error(status, code, &refusal.message)
}

fn finish(
    s: &DisconnectState,
    headers: &HeaderMap,
    answer: Result<Response, Box<Response>>,
) -> Response {
    let mut response = answer.unwrap_or_else(|response| *response);
    attach_no_store_headers(&mut response);
    if let Some((_, guard)) = &s.local {
        attach_origin_cors(guard, headers, &mut response);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_google_connections_open_only_when_all_three_hold() {
        for n in 0..8u8 {
            let [removes, enforces, shows] = [n & 1 != 0, n & 2 != 0, n & 4 != 0];
            assert_eq!(all_in_place(removes, enforces, shows), n == 7, "{n}");
        }
        assert!(shows_preview(Some(
            "clientCapabilities=googleDisconnectPreview"
        )));
        assert!(shows_preview(Some(
            "machine=m&clientCapabilities=a%2CgoogleDisconnectPreview"
        )));
        for query in [
            None,
            Some(""),
            Some("clientCapabilities="),
            Some("clientCapabilities=googleDisconnectPreviewSoon"),
            Some("clientCapabilities=true"),
            Some("googleDisconnectPreview"),
        ] {
            assert!(!shows_preview(query), "{query:?}");
        }
    }
}
