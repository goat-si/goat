//! Declarative connectors end to end inside this crate: definitions, packages, installs, and calls against a real HTTP
//! server on this machine.

mod builtin_tests;
mod import_tests;
mod lifecycle_tests;
mod runtime_tests;
mod validate_tests;

use std::collections::BTreeSet;
use std::io::Write as _;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::manifest::ConnectorDefinition;
use super::{Connector, PackageSource, Refusal};
use crate::ConnectorService;

/// A small valid definition for `base_url`.
fn sample(base_url: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "id": "acme-tickets",
        "displayName": "Acme Tickets",
        "version": "1.0.0",
        "baseUrl": base_url,
        "auth": { "type": "bearer", "secret": "api_key" },
        "secrets": [{ "name": "api_key", "label": "API key" }],
        "tools": [
            {
                "name": "list_tickets", "description": "Lists tickets.", "effect": "read",
                "input": { "state": { "type": "string" }, "limit": { "type": "integer", "default": 10 } },
                "request": { "method": "GET", "path": "/tickets", "query": { "state": "{{state}}", "limit": "{{limit}}" } },
                "response": { "items": "$.data[*]", "fields": { "id": "$.id", "title": "$.attributes.title" } }
            },
            {
                "name": "create_ticket", "description": "Creates a ticket.", "effect": "write",
                "input": { "title": { "type": "string", "required": true } },
                "request": { "method": "POST", "path": "/tickets", "body": { "json": { "title": "{{title}}" } } }
            },
            {
                "name": "remove_ticket", "description": "Deletes a ticket.", "effect": "destructive",
                "input": { "ticket": { "type": "string", "required": true } },
                "request": { "method": "DELETE", "path": "/tickets/{{ticket}}" }
            }
        ]
    })
}

fn definition(value: Value) -> ConnectorDefinition {
    serde_json::from_value(value).expect("definition")
}

fn connector(value: Value) -> Connector {
    Connector::new(
        PackageSource::Archive {
            sha256: "0".repeat(64),
        },
        definition(value),
    )
}

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(bytes).expect("bytes");
    }
    writer.finish().expect("zip").into_inner()
}

fn package(value: &Value) -> Vec<u8> {
    zip_of(&[
        ("connector.json", value.to_string().as_bytes()),
        ("README.md", b"# Acme"),
    ])
}

fn nothing() -> BTreeSet<String> {
    BTreeSet::new()
}

/// A public address that needs no DNS.
const PUBLIC: &str = "https://1.1.1.1/v2";

fn service() -> (tempfile::TempDir, Arc<ConnectorService>) {
    let dir = tempfile::tempdir().expect("dir");
    let service = ConnectorService::open(dir.path()).expect("service");
    (dir, service)
}

async fn install(
    service: &ConnectorService,
    value: &Value,
) -> Result<goat2_contracts::ConnectorManifestRecord, Refusal> {
    let bytes = package(value);
    let preview = service.preview_package(&bytes, &nothing()).await?;
    service
        .install_package(&bytes, &preview.package_sha256, &nothing())
        .await
}

/// One request as the test server saw it.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    uri: String,
    headers: axum::http::HeaderMap,
    body: String,
}

/// A server that records every request and gives the scripted answers in order, then 200 `{}`.
struct TestServer {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

type Scripted = (u16, Vec<(&'static str, String)>, Vec<u8>);

impl TestServer {
    async fn start(answers: Vec<Scripted>) -> Self {
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let answers = Arc::new(Mutex::new(std::collections::VecDeque::from(answers)));
        let log = seen.clone();
        let app = axum::Router::new().fallback(move |request: axum::extract::Request| {
            let (log, answers) = (log.clone(), answers.clone());
            async move {
                let (parts, body) = request.into_parts();
                let body = axum::body::to_bytes(body, usize::MAX)
                    .await
                    .unwrap_or_default();
                log.lock().unwrap().push(Seen {
                    method: parts.method.to_string(),
                    uri: parts.uri.to_string(),
                    headers: parts.headers,
                    body: String::from_utf8_lossy(&body).into_owned(),
                });
                let (status, headers, body) = answers.lock().unwrap().pop_front().unwrap_or((
                    200,
                    vec![("content-type", "application/json".to_owned())],
                    b"{}".to_vec(),
                ));
                let mut response = axum::http::Response::builder().status(status);
                for (name, value) in headers {
                    response = response.header(name, value);
                }
                response.body(axum::body::Body::from(body)).unwrap()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}/v2", listener.local_addr().expect("address"));
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { base, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn json_answer(status: u16, body: Value) -> Scripted {
    (
        status,
        vec![("content-type", "application/json".to_owned())],
        body.to_string().into_bytes(),
    )
}
