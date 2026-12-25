//! Installing declarative connectors: importing a `.zip` package in two steps, and the templates of the catalog.
//!
//! Only the local UI router mounts these routes. A person looks at the preview first; the install names the SHA-256 of
//! the package that was shown.

use std::collections::BTreeSet;

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use goat2_contracts::{ConnectorAccessLevel, ConnectorManifestRecord};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::catalog::declarative_templates;
use goat2_host_ports::connectors::declarative::{MAX_ARCHIVE_BYTES, Refusal};
use serde_json::{Value, json};

use super::{
    ConnectorsHttpState, check_auth, finish, mcp_server_input_for_record, reject_remote_mutation,
    service_or_503,
};
use crate::account_http::{json_response, read_bounded_body};

/// `POST` a package: without a query for its preview, with `?install=<sha256>` to install what was shown.
pub const CONNECTORS_IMPORT_PATH: &str = "/api/connectors/import";
/// `GET` the connectors that need an address of the person's own, installed through the install route with `config`.
pub const CONNECTORS_TEMPLATES_PATH: &str = "/api/connectors/templates";

/// The names of every configured MCP server.
pub(super) fn configured_servers(s: &ConnectorsHttpState) -> BTreeSet<String> {
    s.host
        .watch_settings()
        .borrow()
        .mcp_servers
        .keys()
        .cloned()
        .collect()
}

pub(super) fn refusal_response(refusal: &Refusal) -> Response {
    json_response(StatusCode::BAD_REQUEST, json!(refusal))
}

pub(super) async fn get_templates(
    State(s): State<ConnectorsHttpState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    let answer = json!({ "templates": declarative_templates() });
    finish(&s, &headers, json_response(StatusCode::OK, answer))
}

pub(super) async fn post_import(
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
    let bytes = match read_bounded_body(&headers, body, MAX_ARCHIVE_BYTES).await {
        Ok(bytes) => bytes,
        Err(r) => return finish(&s, &headers, *r),
    };
    let svc = match service_or_503(&s, &headers) {
        Ok(svc) => svc,
        Err(r) => return *r,
    };
    let taken = configured_servers(&s);
    let reviewed = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "install")
        .map(|(_, sha256)| sha256.into_owned());
    let response = match reviewed {
        None => match svc.preview_package(&bytes, &taken).await {
            Ok(preview) => {
                let access = bots_with_access(&s, &preview.definition.id);
                json_response(
                    StatusCode::OK,
                    json!({ "preview": preview, "botsWithAccess": access }),
                )
            }
            Err(refusal) => refusal_response(&refusal),
        },
        Some(sha256) => match svc.install_package(&bytes, &sha256, &taken).await {
            Ok(record) => register(&s, &svc, record).await,
            Err(refusal) => refusal_response(&refusal),
        },
    };
    finish(&s, &headers, response)
}

/// Bots that could use the connector as soon as it is installed: through access left from an earlier connector with this
/// ID, or because they may use every connector.
fn bots_with_access(s: &ConnectorsHttpState, id: &str) -> Vec<Value> {
    s.host
        .bots()
        .into_iter()
        .filter(|bot| bot.archived_at.is_none())
        .filter_map(|bot| {
            // A bot without any connector setting is not limited.
            let access =
                bot.connectors
                    .as_ref()
                    .map_or(ConnectorAccessLevel::ReadWrite, |bindings| {
                        bindings
                            .connectors
                            .get(id)
                            .map_or(bindings.default_access, |own| own.access)
                    });
            (access != ConnectorAccessLevel::Off)
                .then(|| json!({ "botId": bot.bot_id, "name": bot.name, "access": access }))
        })
        .collect()
}

/// Adds an installed declarative connector to the MCP servers, undoing the install when that fails, and connects it when
/// nothing is missing.
pub(super) async fn register(
    s: &ConnectorsHttpState,
    svc: &ConnectorService,
    record: ConnectorManifestRecord,
) -> Response {
    let id = record.id.clone();
    if let Some(server) = mcp_server_input_for_record(&record) {
        let rid = format!("conn-install-{}", uuid::Uuid::new_v4().simple());
        let added = s
            .host
            .command(goat2_contracts::ClientFrame::UpsertMcpServer {
                req_id: rid.clone(),
                client_request_id: rid,
                name: id.clone(),
                server,
                machine: None,
            })
            .await;
        if let Err(err) = added {
            if let Err(error) = svc.remove_declarative(&id) {
                tracing::error!(connector = %id, %error, "a connector whose install failed could not be removed");
            }
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "mcp_upsert_failed", "message": err.message }),
            );
        }
    }
    verify(s, &id).await;
    let current = svc.registry.get(&id).unwrap_or(record);
    json_response(StatusCode::OK, json!({ "connector": current }))
}

/// Connects the connector if it has all it needs. What is missing stays in its record.
pub(super) async fn verify(s: &ConnectorsHttpState, id: &str) {
    if let Some(api) = s.host.mcp_oauth_api()
        && let Err(missing) = api.verify_connector(id).await
    {
        tracing::debug!(connector = %id, %missing, "a declarative connector is not ready yet");
    }
}
