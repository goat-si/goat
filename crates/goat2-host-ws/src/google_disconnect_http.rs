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
use axum::response::Response;
use axum::routing::post;
use goat2_contracts::{
    CONNECTORS_CLIENT_CAPABILITIES_PARAM, GOOGLE_DISCONNECT_PREVIEW_CAPABILITY,
    GOOGLE_DISCONNECT_PREVIEW_PATH, GOOGLE_DISCONNECT_PURGE_PATH, GoogleDisconnectPreviewRequest,
    GoogleDisconnectPurgeRequest,
};
use goat2_host_ports::google_disconnect::GoogleDisconnectApi;

use crate::account_http::json_response;
use crate::api::{Reason, Refusal, WsHost};
use crate::http_common::{
    ErrorEnvelope, HttpAnswer, HttpSurfaceGuard, Refused, check_bearer_auth, error_json,
    finish_no_store, preflight, read_bounded_json,
};
use crate::http_guard::HttpGuard;

const MAX_BODY_BYTES: usize = 4 * 1024;

#[derive(Clone)]
struct DisconnectState {
    host: Arc<dyn WsHost>,
    /// The local UI's token and origin guard. None on the phone router, whose gate ran before.
    local: Option<(String, HttpGuard)>,
}

impl HttpSurfaceGuard for DisconnectState {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Flat;
    fn http_guard(&self) -> Option<&HttpGuard> {
        self.local.as_ref().map(|(_, guard)| guard)
    }
    fn ui_token(&self) -> Option<&str> {
        self.local.as_ref().map(|(token, _)| token.as_str())
    }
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
        .route(GOOGLE_DISCONNECT_PREVIEW_PATH, post(preview).options(allow))
        .route(GOOGLE_DISCONNECT_PURGE_PATH, post(purge).options(allow))
        .with_state(state)
}

async fn allow(State(s): State<DisconnectState>, headers: HeaderMap) -> Response {
    preflight(&s, &headers, "POST, OPTIONS", "Authorization, Content-Type")
}

async fn preview(
    State(s): State<DisconnectState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let (api, req) =
        admit::<GoogleDisconnectPreviewRequest>(&s, query.as_deref(), &headers, body).await?;
    let preview = api.preview(&req.connector_id).await;
    let preview = preview.map_err(|refusal| refused(&s, &headers, &refusal))?;
    let answer = json_response(StatusCode::OK, preview);
    Ok(finish_no_store(&s, &headers, answer))
}

async fn purge(
    State(s): State<DisconnectState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let (api, req) =
        admit::<GoogleDisconnectPurgeRequest>(&s, query.as_deref(), &headers, body).await?;
    if !req.confirm_purge {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "confirmation_required",
            "Nothing was changed. Send confirmPurge: true after the person confirmed the preview.",
        ));
    }
    let result = api.purge(&req.connector_id).await;
    let result = result.map_err(|refusal| refused(&s, &headers, &refusal))?;
    let answer = json_response(StatusCode::OK, result);
    Ok(finish_no_store(&s, &headers, answer))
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

type Admitted<T> = Result<(Arc<dyn GoogleDisconnectApi>, T), Refused>;

/// The checks both routes make before they touch anything: token, this machine, body, service.
async fn admit<T: serde::de::DeserializeOwned>(
    s: &DisconnectState,
    query: Option<&str>,
    headers: &HeaderMap,
    body: Body,
) -> Admitted<T> {
    check_bearer_auth(s, headers)?;
    let error = |status, code, message| error_json(s, headers, status, code, message);
    let other_machine = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .filter(|(key, _)| key == "machine" || key == "scopeMachine")
        .any(|(_, id)| s.host.this_machine().is_none_or(|m| m.node_id != *id));
    if other_machine {
        let message = "Disconnect this connector on the machine it is installed on.";
        return Err(error(StatusCode::FORBIDDEN, "local_machine_only", message).into());
    }
    let request = read_bounded_json(s, headers, body, MAX_BODY_BYTES, |_| {
        let message = "Invalid JSON request body.";
        error(StatusCode::BAD_REQUEST, "invalid_json", message)
    })
    .await?;
    let api = s.host.google_disconnect_api().ok_or_else(|| {
        let message = "Connector service unavailable.";
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "connectors_unavailable",
            message,
        )
    })?;
    Ok((api, request))
}

fn refused(s: &DisconnectState, headers: &HeaderMap, refusal: &Refusal) -> Response {
    let (status, code) = match refusal.code {
        Reason::InvalidRequest => (StatusCode::BAD_REQUEST, "not_a_google_connector"),
        Reason::NotAvailable => (StatusCode::CONFLICT, "disconnect_unfinished"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "disconnect_failed"),
    };
    error_json(s, headers, status, code, &refusal.message)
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
