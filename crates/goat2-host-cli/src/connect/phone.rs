//! Headless phone pairing (`connect invite --phone --wait`) and pending phone admission
//! management (`connect phone list|pending|approve|deny`).
//!
//! Security invariants:
//! - Never auto-accepts a phone without human 6-digit SAS verification (`--verify-code` or
//!   interactive terminal prompt confirming the exact 6-digit SAS code).
//! - Gates `connect phone pending` and `connect phone approve` on `person_at_terminal(...)` so
//!   coding agents inside a GOAT thread (`GOAT_THREAD_ID`/`GOAT_MCP_URL`), pipes, or `--json`
//!   invocations cannot read SAS codes or self-approve a phone.
//! - Writes 6-digit SAS verification codes only to the verified interactive terminal's stderr,
//!   never to JSON payloads or stdout.
//! - Connects exclusively to the verified local `goat2-host` (`discover_verified_host`) with
//!   `Authorization: Bearer <token>` and `no_proxy()`.
//! - Never echoes Bearer tokens, QR secrets, or raw verify code inputs in errors or `Debug`.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use goat2_contracts::PhoneRow;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::validate::millis_to_rfc3339;
use crate::cli::CliOutcome;
use crate::cli::client::{HostClient, discover_verified_host, scrub_text};
use crate::connect::ConnectPhoneCommand;

#[path = "phone_wait.rs"]
mod wait;
pub use wait::execute_phone_invite_wait;
#[cfg(test)]
pub(crate) use wait::run_phone_invite_wait;

const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// A pending QR phone pairing received from `subscribe_phones` (`HostFrame::PhonePairing`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingQrPairing {
    pub(crate) pairing_id: String,
    pub(crate) invite_id: String,
    pub(crate) code: String,
    pub(crate) name: String,
    pub(crate) platform: String,
    pub(crate) expires_at: String,
}

/// A pending account-authenticated phone admission returned by `GET /api/account/phone-admits`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountPhoneAdmit {
    pub(crate) id: String,
    pub(crate) device_name: String,
    pub(crate) platform: String,
    #[serde(default)]
    pub(crate) email: Option<String>,
    pub(crate) code: String,
    pub(crate) fingerprint: String,
    pub(crate) at: u64,
    pub(crate) expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingPhoneRequest {
    AccountAdmit(AccountPhoneAdmit),
    QrPairing(PendingQrPairing),
}

impl PendingPhoneRequest {
    fn id(&self) -> &str {
        match self {
            Self::AccountAdmit(a) => &a.id,
            Self::QrPairing(q) => &q.pairing_id,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::AccountAdmit(_) => "account_admit",
            Self::QrPairing(_) => "qr_pairing",
        }
    }

    fn device_name(&self) -> &str {
        match self {
            Self::AccountAdmit(a) => &a.device_name,
            Self::QrPairing(q) => &q.name,
        }
    }

    fn platform(&self) -> &str {
        match self {
            Self::AccountAdmit(a) => &a.platform,
            Self::QrPairing(q) => &q.platform,
        }
    }

    fn code(&self) -> &str {
        match self {
            Self::AccountAdmit(a) => &a.code,
            Self::QrPairing(q) => &q.code,
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::AccountAdmit(a) => {
                let mut obj = Map::new();
                obj.insert("id".to_owned(), Value::String(a.id.clone()));
                obj.insert("kind".to_owned(), Value::String("account_admit".to_owned()));
                obj.insert(
                    "deviceName".to_owned(),
                    Value::String(a.device_name.clone()),
                );
                obj.insert("platform".to_owned(), Value::String(a.platform.clone()));
                if let Some(ref email) = a.email {
                    obj.insert("email".to_owned(), Value::String(email.clone()));
                }
                // Intentionally omit `code`: 6-digit SAS codes are shown only on an interactive
                // human terminal's stderr and must never appear in structured JSON or stdout.
                obj.insert(
                    "fingerprint".to_owned(),
                    Value::String(a.fingerprint.clone()),
                );
                obj.insert("at".to_owned(), json!(a.at));
                if let Some(rfc) = i64::try_from(a.expires_at).ok().and_then(millis_to_rfc3339) {
                    obj.insert("expiresAt".to_owned(), Value::String(rfc));
                }
                obj.insert("expiresAtMs".to_owned(), json!(a.expires_at));
                Value::Object(obj)
            }
            Self::QrPairing(q) => json!({
                "id": q.pairing_id,
                "kind": "qr_pairing",
                "inviteId": q.invite_id,
                "deviceName": q.name,
                "platform": q.platform,
                "expiresAt": q.expires_at,
            }),
        }
    }
}

fn format_pending_for_terminal(requests: &[PendingPhoneRequest]) -> String {
    let mut blocks = Vec::with_capacity(requests.len());
    for req in requests {
        let formatted_code = format_sas_code(req.code());
        let mut detail = format!(
            "Request {} [{}]: {} ({})\n  Verification code: {}",
            req.id(),
            req.kind(),
            req.device_name(),
            req.platform(),
            formatted_code
        );
        let expires_at = match req {
            PendingPhoneRequest::AccountAdmit(admit) => {
                if let Some(ref email) = admit.email {
                    detail.push_str(&format!("\n  Account: {email}"));
                }
                detail.push_str(&format!("\n  Fingerprint: {}", admit.fingerprint));
                i64::try_from(admit.expires_at)
                    .ok()
                    .and_then(millis_to_rfc3339)
                    .unwrap_or_else(|| "-".to_owned())
            }
            PendingPhoneRequest::QrPairing(pairing) => pairing.expires_at.clone(),
        };
        detail.push_str(&format!(
            "\n  Expires: {expires_at}\n  Approve: goat2 connect phone approve {} --verify-code <6-digit>\n  Deny:    goat2 connect phone deny {}",
            req.id(),
            req.id()
        ));
        blocks.push(detail);
    }
    format!("{}\n", blocks.join("\n\n"))
}

/// Validates a pending phone request ID (16-char base64url account admit ID or 26-char base32 pairing ID).
pub fn validate_phone_request_id(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !(8..=64).contains(&trimmed.len())
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(
            "phone request id must be 8..=64 ASCII identifier characters (letters, digits, '-', '_')",
        );
    }
    Ok(trimmed.to_owned())
}

/// Normalizes a 6-digit SAS verification code (allowing spaces like `"482 913"`).
pub fn normalize_verify_code(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| *c != ' ').collect();
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

fn verify_code_matches(expected: &str, provided: &str) -> bool {
    let Some(actual) = normalize_verify_code(expected) else {
        return false;
    };
    let Some(given) = normalize_verify_code(provided) else {
        return false;
    };
    crate::util::token_eq(&given, &actual)
}

pub(crate) fn format_sas_code(code: &str) -> String {
    if let Some(norm) = normalize_verify_code(code) {
        format!("{} {}", &norm[..3], &norm[3..])
    } else {
        code.to_owned()
    }
}

/// Terminal I/O abstraction for interactive SAS verification prompts (mockable in tests).
pub(crate) trait PhoneTerminal: Send {
    fn write_stderr(&mut self, text: &str);
    fn read_line(
        &mut self,
        prompt: &str,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>>;
}

pub(crate) struct StdioPhoneTerminal;

impl PhoneTerminal for StdioPhoneTerminal {
    fn write_stderr(&mut self, text: &str) {
        use std::io::Write as _;
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(text.as_bytes());
        let _ = err.flush();
    }

    fn read_line(
        &mut self,
        prompt: &str,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        let prompt = prompt.to_owned();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                use std::io::Write as _;
                {
                    let mut err = std::io::stderr().lock();
                    let _ = err.write_all(prompt.as_bytes());
                    let _ = err.flush();
                }
                let mut line = String::new();
                match std::io::stdin().read_line(&mut line) {
                    Ok(0) | Err(_) => None,
                    Ok(_) => Some(line),
                }
            })
            .await
            .ok()
            .flatten()
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccountPhoneAdmitResult {
    pub(crate) id: String,
    pub(crate) state: String,
    pub(crate) device_id: Option<String>,
}

/// Verified loopback HTTP client for local-only `/api/account/phone-admits*` endpoints.
#[derive(Clone)]
pub(crate) struct PhoneAdmitHttpClient {
    base_url: String,
    token: String,
    http: reqwest::Client,
}

impl PhoneAdmitHttpClient {
    pub(crate) fn new(base_url: String, token: String) -> Result<Self, CliOutcome> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|err| {
                CliOutcome::error(
                    "http_client_error",
                    scrub_text(
                        &format!("failed to build local HTTP client: {err}"),
                        std::slice::from_ref(&token),
                    ),
                )
            })?;
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            token,
            http,
        })
    }

    pub(crate) async fn from_data_dir(data_dir: &Path) -> Result<Self, CliOutcome> {
        let (port, token) = discover_verified_host(data_dir).await?;
        Self::new(format!("http://127.0.0.1:{port}"), token)
    }

    fn map_http_failure(&self, status: reqwest::StatusCode, body: &str) -> CliOutcome {
        let secrets = std::slice::from_ref(&self.token);
        let parsed = serde_json::from_str::<Value>(body).ok();
        let json_code = parsed
            .as_ref()
            .and_then(|val| val.get("error"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let json_message = parsed
            .as_ref()
            .and_then(|val| val.get("message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|m| scrub_text(m, secrets));

        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            // Inspect JSON error codes first so account-level errors (e.g. `sign_in_required`)
            // are preserved rather than misclassified as local UI bearer-token rejection.
            if let Some(code) = json_code
                && !code.eq_ignore_ascii_case("unauthorized")
                && !code.eq_ignore_ascii_case("forbidden")
            {
                let message = json_message
                    .unwrap_or_else(|| format!("host returned HTTP {}", status.as_u16()));
                return CliOutcome::error(scrub_text(code, secrets), message);
            }
            return CliOutcome::error("unauthorized", "host rejected local UI authentication");
        }

        let code = json_code.map_or_else(
            || {
                if status == reqwest::StatusCode::NOT_FOUND {
                    "request_not_found".to_owned()
                } else {
                    "host_http_error".to_owned()
                }
            },
            |c| scrub_text(c, secrets),
        );
        let message =
            json_message.unwrap_or_else(|| format!("host returned HTTP {}", status.as_u16()));
        CliOutcome::error(code, message)
    }

    /// Lists pending account phone admission requests.
    /// Returns `Ok(None)` when the endpoint returns HTTP 404 (older host without account phone admits).
    pub(crate) async fn list_pending(&self) -> Result<Option<Vec<AccountPhoneAdmit>>, CliOutcome> {
        let resp = self
            .http
            .get(format!("{}/api/account/phone-admits", self.base_url))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|err| {
                CliOutcome::error(
                    "connection_failed",
                    scrub_text(
                        &format!("failed to query pending phone admits: {err}"),
                        std::slice::from_ref(&self.token),
                    ),
                )
            })?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let text = resp.text().await.map_err(|err| {
            CliOutcome::error(
                "protocol_error",
                scrub_text(
                    &format!("failed to read pending phone admits response: {err}"),
                    std::slice::from_ref(&self.token),
                ),
            )
        })?;
        if !status.is_success() {
            return Err(self.map_http_failure(status, &text));
        }
        let parsed: Value = serde_json::from_str(&text).map_err(|err| {
            CliOutcome::error(
                "protocol_error",
                scrub_text(
                    &format!("invalid phone admits JSON from host: {err}"),
                    std::slice::from_ref(&self.token),
                ),
            )
        })?;
        let requests = parsed
            .get("requests")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let admits: Vec<AccountPhoneAdmit> = serde_json::from_value(requests).map_err(|err| {
            CliOutcome::error(
                "protocol_error",
                scrub_text(
                    &format!("malformed phone admit entry from host: {err}"),
                    std::slice::from_ref(&self.token),
                ),
            )
        })?;
        Ok(Some(admits))
    }

    pub(crate) async fn approve(
        &self,
        id: &str,
        code: &str,
    ) -> Result<AccountPhoneAdmitResult, CliOutcome> {
        self.answer(id, true, Some(code)).await
    }

    pub(crate) async fn deny(&self, id: &str) -> Result<AccountPhoneAdmitResult, CliOutcome> {
        self.answer(id, false, None).await
    }

    async fn answer(
        &self,
        id: &str,
        accept: bool,
        code: Option<&str>,
    ) -> Result<AccountPhoneAdmitResult, CliOutcome> {
        let path = if accept {
            "/api/account/phone-admits/approve"
        } else {
            "/api/account/phone-admits/deny"
        };
        let mut body = json!({ "id": id });
        if let Some(c) = code {
            body["code"] = Value::String(c.to_owned());
        }
        let resp = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .map_err(|err| {
                CliOutcome::error(
                    "connection_failed",
                    scrub_text(
                        &format!("failed to send phone admit decision: {err}"),
                        std::slice::from_ref(&self.token),
                    ),
                )
            })?;
        let status = resp.status();
        let text = resp.text().await.map_err(|err| {
            CliOutcome::error(
                "protocol_error",
                scrub_text(
                    &format!("failed to read phone admit decision response: {err}"),
                    std::slice::from_ref(&self.token),
                ),
            )
        })?;
        if !status.is_success() {
            return Err(self.map_http_failure(status, &text));
        }
        let parsed: Value = serde_json::from_str(&text).map_err(|err| {
            CliOutcome::error(
                "protocol_error",
                scrub_text(
                    &format!("invalid phone admit decision JSON from host: {err}"),
                    std::slice::from_ref(&self.token),
                ),
            )
        })?;
        let resp_id = parsed
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        let state = parsed
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("absent")
            .to_owned();
        let device_id = parsed
            .get("deviceId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(AccountPhoneAdmitResult {
            id: resp_id,
            state,
            device_id,
        })
    }
}

/// Runs `goat2 connect phone <list|pending|approve|deny>` against the verified local host.
pub async fn execute_phone_command(
    data_dir: &Path,
    command: &ConnectPhoneCommand,
    interactive: bool,
) -> CliOutcome {
    match command {
        ConnectPhoneCommand::List => {
            let mut client = match HostClient::connect(data_dir).await {
                Ok(c) => c,
                Err(err) => return err,
            };
            let outcome = run_phone_list(&mut client).await;
            client.close().await;
            outcome
        }
        ConnectPhoneCommand::Pending => {
            if !interactive {
                return CliOutcome::error(
                    "interactive_terminal_required",
                    "goat2 connect phone pending requires an interactive terminal (run without --json in your own terminal, never in a pipe or a GOAT agent's shell)",
                );
            }
            let http = match PhoneAdmitHttpClient::from_data_dir(data_dir).await {
                Ok(h) => h,
                Err(err) => return err,
            };
            let mut client = match HostClient::connect(data_dir).await {
                Ok(c) => c,
                Err(err) => return err,
            };
            let mut stdio = StdioPhoneTerminal;
            let outcome = run_phone_pending(&http, &mut client, Some(&mut stdio)).await;
            client.close().await;
            outcome
        }
        ConnectPhoneCommand::Approve {
            request_id,
            verify_code,
        } => {
            if !interactive {
                return CliOutcome::error(
                    "interactive_terminal_required",
                    "goat2 connect phone approve requires an interactive terminal (run without --json in your own terminal, never in a pipe or a GOAT agent's shell)",
                );
            }
            let http = match PhoneAdmitHttpClient::from_data_dir(data_dir).await {
                Ok(h) => h,
                Err(err) => return err,
            };
            let mut client = match HostClient::connect(data_dir).await {
                Ok(c) => c,
                Err(err) => return err,
            };
            let mut stdio = StdioPhoneTerminal;
            let outcome = run_phone_approve(
                &http,
                &mut client,
                request_id,
                verify_code.as_deref(),
                Some(&mut stdio),
            )
            .await;
            client.close().await;
            outcome
        }
        ConnectPhoneCommand::Deny { request_id } => {
            let http = match PhoneAdmitHttpClient::from_data_dir(data_dir).await {
                Ok(h) => h,
                Err(err) => return err,
            };
            let mut client = match HostClient::connect(data_dir).await {
                Ok(c) => c,
                Err(err) => return err,
            };
            let outcome = run_phone_deny(&http, &mut client, request_id).await;
            client.close().await;
            outcome
        }
    }
}

pub(crate) async fn run_phone_list(client: &mut HostClient) -> CliOutcome {
    let phones: Vec<PhoneRow> = match client.get_phones().await {
        Ok(p) => p,
        Err(err) => return err,
    };
    CliOutcome::Applied(json!({ "phones": phones }))
}

async fn collect_pending(
    http: &PhoneAdmitHttpClient,
    client: &mut HostClient,
) -> Result<Vec<PendingPhoneRequest>, CliOutcome> {
    let http_res = http.list_pending().await;
    let qr_pairings = client.get_pending_phone_pairings().await?;
    let mut combined: BTreeMap<String, PendingPhoneRequest> = BTreeMap::new();
    match http_res {
        Ok(Some(admits)) => {
            for admit in admits {
                combined.insert(admit.id.clone(), PendingPhoneRequest::AccountAdmit(admit));
            }
        }
        Ok(None) => {}
        Err(CliOutcome::Error { ref code, .. })
            if matches!(code.as_str(), "pen_unavailable" | "sign_in_required") => {}
        Err(err) => {
            if matches!(&err, CliOutcome::Error { code, .. } if code == "unauthorized")
                || qr_pairings.is_empty()
            {
                return Err(err);
            }
        }
    }
    for pairing in qr_pairings {
        combined
            .entry(pairing.pairing_id.clone())
            .or_insert_with(|| PendingPhoneRequest::QrPairing(pairing));
    }
    Ok(combined.into_values().collect())
}

pub(crate) async fn run_phone_pending(
    http: &PhoneAdmitHttpClient,
    client: &mut HostClient,
    terminal: Option<&mut dyn PhoneTerminal>,
) -> CliOutcome {
    let Some(term) = terminal else {
        return CliOutcome::error(
            "interactive_terminal_required",
            "goat2 connect phone pending requires an interactive terminal (run without --json in your own terminal, never in a pipe or a GOAT agent's shell)",
        );
    };
    let requests = match collect_pending(http, client).await {
        Ok(r) => r,
        Err(err) => return err,
    };
    let shown_on_terminal = !requests.is_empty();
    if shown_on_terminal {
        term.write_stderr(&format_pending_for_terminal(&requests));
    }
    let payload: Vec<Value> = requests.iter().map(PendingPhoneRequest::to_json).collect();
    CliOutcome::Applied(json!({
        "requests": payload,
        "shownOnTerminal": shown_on_terminal,
    }))
}

pub(crate) async fn run_phone_approve(
    http: &PhoneAdmitHttpClient,
    client: &mut HostClient,
    request_id: &str,
    verify_code: Option<&str>,
    terminal: Option<&mut dyn PhoneTerminal>,
) -> CliOutcome {
    let Some(term) = terminal else {
        return CliOutcome::error(
            "interactive_terminal_required",
            "goat2 connect phone approve requires an interactive terminal (run without --json in your own terminal, never in a pipe or a GOAT agent's shell)",
        );
    };
    let requests = match collect_pending(http, client).await {
        Ok(r) => r,
        Err(err) => return err,
    };
    let Some(target) = requests.into_iter().find(|r| r.id() == request_id) else {
        return CliOutcome::error(
            "request_not_found",
            format!("no pending phone request with id '{request_id}'"),
        );
    };

    let verified_code = match verify_code {
        Some(given) => {
            if !verify_code_matches(target.code(), given) {
                return CliOutcome::error(
                    "verification_code_mismatch",
                    "verification code does not match the pending phone request; approval refused",
                );
            }
            normalize_verify_code(given).unwrap_or_else(|| target.code().to_owned())
        }
        None => {
            let mut summary = format!(
                "Pending phone request ({}):\n  ID: {}\n  Device: {} ({})\n",
                target.kind(),
                target.id(),
                target.device_name(),
                target.platform(),
            );
            if let PendingPhoneRequest::AccountAdmit(ref admit) = target {
                if let Some(ref email) = admit.email {
                    summary.push_str(&format!("  Account: {email}\n"));
                }
                summary.push_str(&format!("  Fingerprint: {}\n", admit.fingerprint));
            }
            summary.push_str(&format!(
                "  Verification code: {}\n",
                format_sas_code(target.code())
            ));
            term.write_stderr(&summary);

            let line = term
                .read_line(
                    "Type the 6-digit verification code shown on your phone to approve (or press Enter to cancel): ",
                )
                .await;
            let Some(raw) = line else {
                return CliOutcome::error("cancelled", "phone approval cancelled");
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return CliOutcome::error("cancelled", "phone approval cancelled");
            }
            if !verify_code_matches(target.code(), trimmed) {
                return CliOutcome::error(
                    "verification_code_mismatch",
                    "verification code does not match the pending phone request; approval refused",
                );
            }
            normalize_verify_code(trimmed).unwrap_or_else(|| target.code().to_owned())
        }
    };

    match &target {
        PendingPhoneRequest::AccountAdmit(admit) => {
            let res = match http.approve(&admit.id, &verified_code).await {
                Ok(r) => r,
                Err(err) => return err,
            };
            if res.state != "approved" {
                return CliOutcome::error(
                    "request_not_found",
                    format!(
                        "pending phone request '{request_id}' is no longer pending ({})",
                        res.state
                    ),
                );
            }
            let mut out = json!({
                "id": res.id,
                "kind": "account_admit",
                "state": res.state,
                "deviceName": admit.device_name,
                "platform": admit.platform,
            });
            if let Some(device_id) = res.device_id {
                out["deviceId"] = Value::String(device_id);
            }
            CliOutcome::Applied(out)
        }
        PendingPhoneRequest::QrPairing(pairing) => {
            if let Err(err) = client.answer_phone_pairing(&pairing.pairing_id, true).await {
                return err;
            }
            CliOutcome::Applied(json!({
                "id": pairing.pairing_id,
                "kind": "qr_pairing",
                "inviteId": pairing.invite_id,
                "state": "approved",
                "deviceName": pairing.name,
                "platform": pairing.platform,
            }))
        }
    }
}

pub(crate) async fn run_phone_deny(
    http: &PhoneAdmitHttpClient,
    client: &mut HostClient,
    request_id: &str,
) -> CliOutcome {
    let requests = match collect_pending(http, client).await {
        Ok(r) => r,
        Err(err) => return err,
    };
    let Some(target) = requests.into_iter().find(|r| r.id() == request_id) else {
        return CliOutcome::error(
            "request_not_found",
            format!("no pending phone request with id '{request_id}'"),
        );
    };

    match &target {
        PendingPhoneRequest::AccountAdmit(admit) => {
            let res = match http.deny(&admit.id).await {
                Ok(r) => r,
                Err(err) => return err,
            };
            if res.state != "denied" {
                return CliOutcome::error(
                    "request_not_found",
                    format!(
                        "pending phone request '{request_id}' is no longer pending ({})",
                        res.state
                    ),
                );
            }
            CliOutcome::Applied(json!({
                "id": res.id,
                "kind": "account_admit",
                "state": res.state,
                "deviceName": admit.device_name,
                "platform": admit.platform,
            }))
        }
        PendingPhoneRequest::QrPairing(pairing) => {
            if let Err(err) = client
                .answer_phone_pairing(&pairing.pairing_id, false)
                .await
            {
                return err;
            }
            CliOutcome::Applied(json!({
                "id": pairing.pairing_id,
                "kind": "qr_pairing",
                "inviteId": pairing.invite_id,
                "state": "denied",
                "deviceName": pairing.name,
                "platform": pairing.platform,
            }))
        }
    }
}

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
