//! Declarative connectors behind the gateway.
//!
//! Every policy of [super::gateway] has already run when these functions are reached: they replace only the last step,
//! where another connector's request would go to its MCP server. The engine is in goat2-host-connectors.

use axum::body::Bytes;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use goat2_contracts::McpOAuthErrorCode;
use goat2_host_ports::connectors::declarative::builtin::FETCH_DRAFT_TOOL;
use goat2_host_ports::connectors::declarative::manifest::AuthSpec;
use goat2_host_ports::connectors::declarative::store::vault_prefix;
use goat2_host_ports::connectors::declarative::{
    Access, Connector, Credentials, DeclarativeError, DeclarativeRuntime, Exchange, PreparedCalls,
};
use serde_json::{Value, json};

use super::McpOAuthBroker;

/// A request that passed every check, for either kind of connector.
pub(super) enum Prepared {
    Http(reqwest::Client, Box<reqwest::Request>),
    Declarative(PreparedCalls),
}

/// The two locks of one declarative connector.
#[derive(Clone, Default)]
pub(super) struct ChangeLocks {
    /// Held by a caller from its checks to its answer.
    turn: std::sync::Arc<tokio::sync::Mutex<()>>,
    /// Held while a change is on its way to the service. A caller that goes away gives up its turn, but the service may
    /// still be working on what was sent.
    on_its_way: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl McpOAuthBroker {
    /// The verified definition of `server`, when it is a declarative connector. Its address must be the one in the
    /// settings, which every policy was checked against.
    pub(super) fn declarative_connector(
        &self,
        server: &str,
    ) -> Result<Option<Connector>, DeclarativeError> {
        let Some(svc) = self.connectors_service() else {
            return Ok(None);
        };
        let Some(connector) = svc.declarative_connector(server)? else {
            return Ok(None);
        };
        let configured = Self::http_url(&self.settings.get(), server);
        if configured.as_deref() == Some(connector.definition.base_url.as_str()) {
            Ok(Some(connector))
        } else {
            Err(DeclarativeError::Changed)
        }
    }

    /// Deletes every saved secret of connector `server`, of this and earlier installations, with its redaction guards.
    pub fn remove_connector_install_secrets(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        let prefix = vault_prefix(server);
        self.store
            .remove_sealed_connector_secrets_of(&prefix)
            .map_err(super::flow::map_store_error)?;
        let guarded = format!("vault:{prefix}");
        self.live_redaction_guards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|name, _| !name.starts_with(&guarded));
        Ok(())
    }

    /// Waits until no other call changes anything through declarative connector `server`, and keeps it so while the
    /// guard lives. A draft is checked and sent under one guard, so no call through GOAT can edit it in between.
    /// `None` when `payload` changes nothing or `server` is not declarative.
    pub async fn hold_connector_changes(
        &self,
        server: &str,
        payload: &Value,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        let connector = self.declarative_connector(server).ok()??;
        if !connector.changes_something(payload) {
            return None;
        }
        let locks = self.change_locks_of(server);
        let turn = locks.turn.lock_owned().await;
        drop(locks.on_its_way.lock().await);
        Some(turn)
    }

    fn change_locks_of(&self, server: &str) -> ChangeLocks {
        self.change_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(server.to_owned())
            .or_default()
            .clone()
    }

    /// How many callers have the turn of `server` or wait for it.
    #[cfg(test)]
    pub(super) fn callers_at_turn(&self, server: &str) -> usize {
        // Each caller keeps one reference. The others are the map's and the one taken here.
        std::sync::Arc::strong_count(&self.change_locks_of(server).turn) - 2
    }

    /// Sends prepared calls. A change runs to its end also when the caller goes away, and the next one waits for it.
    pub(super) async fn dispatch_declarative(
        &self,
        server: &str,
        calls: PreparedCalls,
    ) -> Exchange {
        if !calls.changes_something() {
            return calls.dispatch().await;
        }
        let on_its_way = self.change_locks_of(server).on_its_way.lock_owned().await;
        let sending = tokio::spawn(async move {
            let _until_answered = on_its_way;
            calls.dispatch().await
        });
        sending.await.unwrap_or_else(|_| {
            Exchange::Answer(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32603, "message": "The call was interrupted. It may have been carried out, so check before trying again." },
            }))
        })
    }

    fn declarative_runtime(&self) -> DeclarativeRuntime {
        self.connectors_service()
            .map(|svc| svc.declarative.clone())
            .unwrap_or_default()
    }

    /// Reads the saved secret of this installation. It is registered for redaction on every read, so an answer that
    /// repeats it is cleaned also after a restart.
    fn declarative_credentials(
        &self,
        connector: &Connector,
        token: Option<&str>,
    ) -> Result<Credentials, String> {
        let mut credentials = Credentials::default();
        let auth = &connector.definition.auth;
        if let Some(slot) = auth.secret() {
            let key = connector.vault_key(slot);
            let saved = self
                .store
                .load_sealed_connector_secret(&key)
                .map_err(|_| "The saved secrets are locked or cannot be read.".to_owned())?;
            if let Some(bytes) = saved {
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| "The saved secret is not text.".to_owned())?
                    .trim();
                self.register_live_secret(&format!("vault:{key}"), text);
                if let AuthSpec::Basic { username, .. } = auth {
                    let pair = base64::engine::general_purpose::STANDARD
                        .encode(format!("{username}:{text}"));
                    self.register_live_secret(&format!("vault:{key}:basic"), &pair);
                }
                credentials.secret = Some(text.to_owned().into());
            }
        }
        if auth.is_oauth() {
            credentials.access_token = token.map(|t| t.to_owned().into());
        }
        Ok(credentials)
    }

    /// Builds the requests of one gateway call. `Err` is the answer when nothing will be sent.
    pub(super) async fn prepare_declarative(
        &self,
        connector: &Connector,
        token: Option<&str>,
        method: &Method,
        body: &Bytes,
    ) -> Result<PreparedCalls, Response> {
        // These connectors have no event stream and no session.
        if method != Method::POST {
            return Err(StatusCode::METHOD_NOT_ALLOWED.into_response());
        }
        let Ok(payload) = serde_json::from_slice::<Value>(body) else {
            return Err(StatusCode::BAD_REQUEST.into_response());
        };
        let credentials = self
            .declarative_credentials(connector, token)
            .map_err(|message| {
                super::gateway::refusal(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "connector_secret_unavailable",
                    message,
                )
            })?;
        self.declarative_runtime()
            .prepare(connector, &credentials, Access::Agent, &payload)
            .await
            .map_err(|answer| axum::Json(redacted(answer)).into_response())
    }

    /// One exchange the host starts itself, outside of a gateway call. The answer is as the service gave it: a draft must
    /// be hashed unchanged, so whoever passes the answer on redacts it. `None` when `server` is not declarative.
    async fn declarative_exchange(
        &self,
        server: &str,
        token: Option<&str>,
        access: Access,
        payload: &Value,
    ) -> Option<Result<Value, String>> {
        let connector = match self.declarative_connector(server) {
            Ok(connector) => connector?,
            Err(e) => return Some(Err(e.to_string())),
        };
        Some(self.exchange(&connector, token, access, payload).await)
    }

    async fn exchange(
        &self,
        connector: &Connector,
        token: Option<&str>,
        access: Access,
        payload: &Value,
    ) -> Result<Value, String> {
        let credentials = self.declarative_credentials(connector, token)?;
        let exchange = match self
            .declarative_runtime()
            .prepare(connector, &credentials, access, payload)
            .await
        {
            Ok(prepared) => {
                self.dispatch_declarative(&connector.definition.id, prepared)
                    .await
            }
            Err(answer) => Exchange::Answer(answer),
        };
        match exchange {
            Exchange::Answer(answer) => Ok(answer),
            Exchange::Accepted => Ok(Value::Null),
            Exchange::SignInExpired => {
                Err("The sign-in was refused. Sign in again in Settings.".to_owned())
            }
        }
    }

    /// Checks that a declarative connector has what it needs and records its tools. Nothing is sent: the definition is
    /// the whole truth about its tools. `None` when `server` is not declarative.
    pub(super) async fn verify_declarative_surface(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
    ) -> Option<Result<usize, String>> {
        let connector = match self.declarative_connector(server) {
            Ok(connector) => connector?,
            Err(e) => return Some(Err(e.to_string())),
        };
        let svc = self.connectors_service()?;
        let ready = async {
            if connector.definition.auth.is_oauth() {
                self.access_token_for_account(server, account_id, allow_legacy_fallback)
                    .await
                    .map_err(|e| e.message().to_owned())?;
            } else if let Some(slot) = connector.definition.auth.secret()
                && self
                    .declarative_credentials(&connector, None)?
                    .secret
                    .is_none()
            {
                return Err(format!("Add the secret '{slot}' in Settings first."));
            }
            svc.record_declarative_surface(&connector, account_id)
                .map(|_| connector.definition.tools.len())
                .map_err(|e| e.to_string())
        };
        Some(ready.await)
    }

    /// The draft as the approval card needs it. `None` when `server` is not declarative; `Some(None)` when the draft
    /// cannot be read, which refuses the send.
    pub(super) async fn declarative_draft(
        &self,
        server: &str,
        token: Option<&str>,
        draft_id: &str,
        mailbox: Option<&str>,
    ) -> Option<Option<Value>> {
        let mut arguments = json!({ "draftId": draft_id });
        if let Some(mailbox) = mailbox {
            arguments["mailbox"] = json!(mailbox);
        }
        let request = json!({
            "jsonrpc": "2.0",
            "id": "goat-host-resolve-draft",
            "method": "tools/call",
            "params": { "name": FETCH_DRAFT_TOOL, "arguments": arguments },
        });
        let answer = self
            .declarative_exchange(server, token, Access::Host, &request)
            .await?;
        Some(answer.ok().and_then(|answer| {
            let result = answer.get("result")?;
            (result.get("isError") == Some(&Value::Bool(false)))
                .then(|| result.get("structuredContent").cloned())
                .flatten()
        }))
    }

    /// Sends an approved draft once. `None` when `server` is not declarative.
    pub(super) async fn declarative_send(
        &self,
        server: &str,
        token: Option<&str>,
        request: &Value,
    ) -> Option<Result<Value, String>> {
        let answer = self
            .declarative_exchange(server, token, Access::Agent, request)
            .await?;
        Some(answer.map(redacted).and_then(|answer| {
            if answer.pointer("/result/isError") == Some(&Value::Bool(false)) {
                Ok(answer)
            } else {
                let said = answer
                    .pointer("/result/content/0/text")
                    .and_then(Value::as_str);
                Err(said.unwrap_or("The mail was not sent.").to_owned())
            }
        }))
    }

    /// A call from another of the person's machines. `None` when `server` is not declarative.
    pub(super) async fn declarative_peer_call(
        &self,
        server: &str,
        token: Option<&str>,
        payload: &Value,
    ) -> Option<Result<(u16, Vec<u8>), String>> {
        let answer = self
            .declarative_exchange(server, token, Access::Agent, payload)
            .await?;
        Some(answer.map(redacted).map(|answer| match answer {
            Value::Null => (202, Vec::new()),
            answer => (200, answer.to_string().into_bytes()),
        }))
    }
}

/// The engine's answer in the form the gateway passes on. A refused sign-in becomes the 401 it reacts to: it renews the
/// token and asks again only if the request can be repeated safely.
pub(super) fn as_upstream_response(exchange: Exchange) -> reqwest::Response {
    let (status, body) = match exchange {
        // Redacted while it is a value: inside the text of the answer a secret with a quote in it is escaped twice.
        Exchange::Answer(answer) => (StatusCode::OK, redacted(answer).to_string()),
        Exchange::Accepted => (StatusCode::ACCEPTED, String::new()),
        Exchange::SignInExpired => (StatusCode::UNAUTHORIZED, String::new()),
    };
    let mut response = axum::http::Response::new(body);
    *response.status_mut() = status;
    if status == StatusCode::OK {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        );
    }
    response.into()
}

/// Removes registered and recognisable secrets from every text of an answer.
fn redacted(mut value: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::String(text) => *text = goat2_secret_redaction::redact_text(text),
            Value::Array(items) => items.iter_mut().for_each(walk),
            Value::Object(map) => map.values_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut value);
    value
}
