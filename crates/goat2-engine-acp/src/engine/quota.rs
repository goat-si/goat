//! Generalized ACP quota snapshots (`quota/status`, `quota/status_update`), gateway error
//! mapping (`-32012` incompatible model, `401` rejected gateway token), payload-free gateway
//! auth probe no-ops, and benign internal summary suppression (`post_turn_summary`, `task_summary`).

use serde_json::{Value, json};

use super::*;
use crate::stderr::sanitize_error_text;

/// JSON-RPC error code returned by gateways when the requested model is incompatible.
pub const GATEWAY_INCOMPATIBLE_MODEL_CODE: i32 = -32012;
/// HTTP/JSON-RPC status code returned by gateways when the gateway token is rejected.
pub const GATEWAY_UNAUTHORIZED_CODE: i32 = 401;

/// Snapshot of quota pools returned by ACP `quota/status` or `quota/status_update`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuotaSnapshot {
    pub pools: Vec<Value>,
}

impl QuotaSnapshot {
    pub fn from_wire(value: &Value) -> Option<Self> {
        let pools = value.get("pools")?.as_array()?.clone();
        Some(Self { pools })
    }
}

/// Structured immediate failure returned by a gateway without triggering retry loops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GatewayError {
    IncompatibleModel { message: String },
    RejectedToken { message: String },
}

impl GatewayError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::IncompatibleModel { message } | Self::RejectedToken { message } => message,
        }
    }

    pub(crate) fn is_auth(&self) -> bool {
        matches!(self, Self::RejectedToken { .. })
    }
}

/// Classify gateway `-32012` (incompatible model) and `401` (rejected gateway token) errors so
/// callers fail immediately into structured errors without retry loops.
pub(crate) fn classify_gateway_error(
    code: i32,
    message: &str,
    data: Option<&Value>,
    extra_secrets: &[String],
) -> Option<GatewayError> {
    if code == GATEWAY_INCOMPATIBLE_MODEL_CODE {
        let detail = sanitize_error_text(&crate::sign_in::error_text(message, data), extra_secrets);
        let formatted = if detail.is_empty() {
            "Incompatible model requested (-32012). Select a supported model and retry.".to_owned()
        } else {
            format!("Incompatible model (-32012): {detail}")
        };
        return Some(GatewayError::IncompatibleModel { message: formatted });
    }
    let data_status = data
        .and_then(|d| {
            d.get("status")
                .or_else(|| d.get("httpStatus"))
                .or_else(|| d.get("statusCode"))
        })
        .and_then(Value::as_i64);
    // Standard ACP `AUTH_REQUIRED` (-32000) goes through the normal sign-in / authenticate flow
    // even when its `data` payload mentions HTTP status 401.
    if code == GATEWAY_UNAUTHORIZED_CODE
        || (code != i32::from(agent_client_protocol::ErrorCode::AUTH_REQUIRED)
            && data_status == Some(i64::from(GATEWAY_UNAUTHORIZED_CODE)))
    {
        let detail = sanitize_error_text(&crate::sign_in::error_text(message, data), extra_secrets);
        let formatted = if detail.is_empty() {
            "Gateway authentication failed (401): token was rejected.".to_owned()
        } else {
            format!("Gateway authentication failed (401): {detail}")
        };
        return Some(GatewayError::RejectedToken { message: formatted });
    }
    None
}

/// True when an inbound `authenticate` or `auth/login` request carries no payload (`null` or `{}`
/// with no non-null fields), indicating a gateway liveness/auth probe that should be treated as a
/// no-op returning `{}`.
pub(crate) fn is_payload_free_auth_probe(method: &str, params: &Value) -> bool {
    if !matches!(method, "authenticate" | "auth/login") {
        return false;
    }
    match params {
        Value::Null => true,
        Value::Object(map) => map.is_empty() || map.values().all(Value::is_null),
        _ => false,
    }
}

/// True when an update or notification kind is a benign internal summary (`post_turn_summary`,
/// `task_summary`) that should be suppressed from error logs and treated as a silent no-op.
pub(crate) fn is_benign_internal_summary(name: &str) -> bool {
    matches!(
        name,
        "post_turn_summary"
            | "task_summary"
            | "session/post_turn_summary"
            | "session/task_summary"
            | "_session/post_turn_summary"
            | "_session/task_summary"
    )
}

/// True when a stderr/log line refers solely to a benign internal summary (`post_turn_summary` or
/// `task_summary`) and carries no fatal transport or process crash marker.
pub(crate) fn is_benign_summary_log_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    (lower.contains("post_turn_summary") || lower.contains("task_summary"))
        && ![
            "panic",
            "segfault",
            "connection reset",
            "broken pipe",
            "unexpected eof",
            "sigkill",
            "sigterm",
            "out of memory",
            "fatal",
        ]
        .iter()
        .any(|fatal| lower.contains(fatal))
}

impl Shared {
    /// Apply an ACP `quota/status` result or `quota/status_update` notification idempotently.
    /// Returns `true` only when the stored snapshot changed.
    pub(super) fn apply_quota_snapshot(&self, params: &Value) -> bool {
        let Some(snapshot) = QuotaSnapshot::from_wire(params) else {
            return false;
        };
        let mut state = self.state();
        if state.quota_snapshot.as_ref() == Some(&snapshot) {
            return false;
        }
        state.quota_snapshot = Some(snapshot);
        true
    }

    /// Request the current quota snapshot via ACP `quota/status` when the agent advertises
    /// `agentCapabilities.quota`.
    pub(super) async fn fetch_quota_status(&self) -> Result<Option<QuotaSnapshot>, EngineError> {
        let supports_quota = self.init.get().is_some_and(|init| init.quota);
        if !supports_quota {
            return Ok(None);
        }
        let response = self
            .request("quota/status", json!({}), self.timeouts.request)
            .await
            .map_err(|e| EngineError::Transport(format!("quota/status: {e}")))?;
        let snapshot = QuotaSnapshot::from_wire(&response);
        if let Some(ref snap) = snapshot {
            let mut state = self.state();
            if state.quota_snapshot.as_ref() != Some(snap) {
                state.quota_snapshot = Some(snap.clone());
            }
        }
        Ok(snapshot)
    }

    /// Map gateway `-32012` / `401` errors immediately into a permanent handshake failure.
    pub(super) fn gateway_handshake_failure(
        &self,
        error: &agent_client_protocol::Error,
    ) -> Option<HandshakeFailure> {
        let gateway_err = classify_gateway_error(
            i32::from(error.code),
            &error.message,
            error.data.as_ref(),
            &self.extra_secrets,
        )?;
        if gateway_err.is_auth() {
            self.auth_required(None, Some(gateway_err.message().to_owned()));
        }
        Some(HandshakeFailure::permanent(EngineError::StartFailed(
            gateway_err.message().to_owned(),
        )))
    }

    /// Settle a `session/prompt` error immediately without retries when it is a gateway `-32012`
    /// or `401` error. Returns `true` if handled.
    pub(super) fn settle_gateway_prompt_error(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        error: &agent_client_protocol::Error,
    ) -> bool {
        let Some(gateway_err) = classify_gateway_error(
            i32::from(error.code),
            &error.message,
            error.data.as_ref(),
            &self.extra_secrets,
        ) else {
            return false;
        };
        if gateway_err.is_auth() {
            let prompt_error = PromptError {
                code: error.code.into(),
                message: error.message.clone(),
                data: error.data.clone(),
            };
            let failure = self.read_account_failure(&prompt_error);
            if let Some(msg) = failure.sign_in_request() {
                self.auth_required(None, Some(msg));
            } else {
                self.auth_required(None, Some(gateway_err.message().to_owned()));
            }
            self.report_account_signal(&prompt_error, &failure);
        }
        self.settle_with_options(
            turn_id,
            prompt_seq,
            Err(gateway_err.message().to_owned()),
            false,
            None,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_errors_map_immediately_without_retries() {
        let model_err = classify_gateway_error(
            GATEWAY_INCOMPATIBLE_MODEL_CODE,
            "model foo not supported on route",
            None,
            &[],
        )
        .expect("incompatible model");
        assert!(matches!(model_err, GatewayError::IncompatibleModel { .. }));
        assert!(!model_err.is_auth());

        let token_err = classify_gateway_error(
            GATEWAY_UNAUTHORIZED_CODE,
            "rejected gateway token",
            None,
            &[],
        )
        .expect("rejected token");
        assert!(matches!(token_err, GatewayError::RejectedToken { .. }));
        assert!(token_err.is_auth());

        let nested_401 = classify_gateway_error(
            -32603,
            "gateway error",
            Some(&json!({"httpStatus": 401})),
            &[],
        )
        .expect("nested 401");
        assert!(nested_401.is_auth());
    }

    #[test]
    fn payload_free_auth_probes_and_benign_summaries_are_detected() {
        assert!(is_payload_free_auth_probe("authenticate", &Value::Null));
        assert!(is_payload_free_auth_probe("authenticate", &json!({})));
        assert!(is_payload_free_auth_probe(
            "auth/login",
            &json!({"methodId": null})
        ));
        assert!(!is_payload_free_auth_probe(
            "authenticate",
            &json!({"methodId": "oauth"})
        ));
        assert!(!is_payload_free_auth_probe("session/prompt", &json!({})));

        assert!(is_benign_internal_summary("post_turn_summary"));
        assert!(is_benign_internal_summary("task_summary"));
        assert!(is_benign_summary_log_line(
            "WARN failed to write post_turn_summary"
        ));
        assert!(is_benign_summary_log_line(
            "task_summary skipped: empty turn"
        ));
        assert!(!is_benign_summary_log_line("fatal transport error"));
    }

    #[tokio::test]
    async fn generalized_quota_status_idempotent_updates_minus_32003_probes_and_benign_summaries() {
        use super::super::test_support::*;
        use futures::StreamExt;
        let (shared, _events) = test_shared_with(
            None,
            Some(InitializeInfo {
                protocol_version: 2,
                quota: true,
                ..Default::default()
            }),
        );
        let (conn, _driver) = super::super::rewind::tests::mock_conn(|method, _| async move {
            Ok(if method == "quota/status" {
                json!({"pools": [{"poolId": "plan", "label": "Plan"}]})
            } else {
                json!({})
            })
        })
        .await;
        let _ = shared.conn.set(conn);
        let session = AcpSession {
            shared: Arc::clone(&shared),
        };
        let snap = session.quota_status().await.unwrap().expect("snapshot");
        assert_eq!(snap.pools.len(), 1);
        assert!(
            !shared.apply_quota_snapshot(&json!({"pools": [{"poolId": "plan", "label": "Plan"}]}))
        );
        assert!(
            shared
                .apply_quota_snapshot(&json!({"pools": [{"poolId": "plan", "label": "Updated"}]}))
        );
        assert_eq!(
            session.quota_snapshot().unwrap().pools[0]["label"],
            "Updated"
        );

        let err = PromptError {
            code: crate::usage_limit::ACP_QUOTA_EXCEEDED_CODE,
            message: "Quota exceeded".into(),
            data: Some(json!({"poolId": "plan", "resetsAt": "2027-01-02T00:00:00Z"})),
        };
        let limit = crate::usage_limit::classify_prompt_usage_limit("ACP agent", &err, &[])
            .expect("-32003");
        assert_eq!(limit.1.as_deref(), Some("2027-01-02T00:00:00Z"));
        let signal =
            crate::usage_limit::prompt_account_signal("acpRegistry", &err, false, Some(&limit), 0)
                .expect("signal");
        assert_eq!(
            signal.code,
            Some(goat2_engine_api::AccountErrorCode::UsageLimit)
        );

        for method in ["authenticate", "auth/login"] {
            let (responder, mut lines) = test_responder(method, json!({})).await;
            shared.on_request(method, json!({}), responder);
            let reply = lines.next().await.expect("reply");
            assert!(reply.contains(r#""result":{}"#), "{method}: {reply}");
        }

        let mut tail = crate::stderr::StderrTail::default();
        tail.push(
            b"ERROR failed to write post_turn_summary\nERROR task_summary skipped\nreal error\n",
        );
        assert_eq!(tail.text(), "real error");
        assert_eq!(
            crate::agents::antigravity_recovery::classify_stderr_line(
                "E0101 00:00:00 1 rpc.cc:1] post_turn_summary stream failed"
            ),
            StderrLine::Ignore
        );
    }
}
