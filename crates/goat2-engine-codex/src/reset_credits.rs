//! Redeeming an earned reset of a ChatGPT account's Codex limits
//! ([goat2_engine_api::EngineFactory::consume_reset_credit]): a short-lived app-server of the
//! instance answers account/read and account/rateLimits/read, which must name the account the person
//! chose the reset on, and then account/rateLimitResetCredit/consume (pinned schema codex-0.180.0).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use goat2_engine_api::{
    ConsumeResetCreditOutcome, ConsumeResetCreditRequest, EngineError, ProviderTarget,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::engine::fence::{self, Purpose};
use crate::engine::{
    CodexEngineOptions, base_launch, instance_layout, instance_options, materialize,
};
use crate::home_layout::Redactor;
use crate::process::ChildProcess;
use crate::program_fallback::ProgramAttempts;
use crate::protocol::client::InitializeParams;
use crate::protocol::{RpcError, methods};
use crate::transport::{CallError, Connection};
use goat2_usage::codex::usage::RateLimitsRead;

const CONSUME: &str = "account/rateLimitResetCredit/consume";
const METHOD_NOT_FOUND: i64 = -32601;
/// Starting Codex and reading the account. Nothing is spent yet.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const CONSUME_TIMEOUT: Duration = Duration::from_secs(30);

/// Lets one redemption per provider instance run at a time.
#[derive(Default)]
pub(crate) struct RedemptionGates(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl RedemptionGates {
    fn of(&self, instance: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut gates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(gates.entry(instance.to_owned()).or_default())
    }
}

pub(crate) async fn consume(
    own: &CodexEngineOptions,
    gates: &RedemptionGates,
    target: &ProviderTarget,
    req: ConsumeResetCreditRequest,
) -> Result<ConsumeResetCreditOutcome, EngineError> {
    let gate = gates.of(target.instance_id.as_str());
    let _one_at_a_time = gate.lock().await;
    let layout = instance_layout(own, Some(target));
    if let Some(layout) = &layout {
        materialize(layout).map_err(EngineError::StartFailed)?;
    }
    let redact = Redactor::for_layout(layout.as_ref());
    let options = instance_options(own, target.launch.as_ref());
    let mut launch = base_launch(
        &options,
        &options.program,
        std::env::temp_dir(),
        layout.as_ref(),
    );
    fence::set(&mut launch, own, Some(target), Purpose::Helper)
        .map_err(|reason| EngineError::StartFailed(redact.diagnostic(&reason)))?;

    // Like a session, a broken launcher on PATH does not hide a working one behind it.
    let mut attempts = ProgramAttempts::new(&launch);
    loop {
        let Some(candidate) = attempts.next() else {
            unreachable!("first attempt always exists")
        };
        let mut child = match ChildProcess::start(&candidate).await {
            Ok(child) => child,
            Err(error) => {
                attempts.failed("could not start");
                if attempts.has_more() {
                    continue;
                }
                let detail = redact.diagnostic(&candidate.spawn_error_detail(&error));
                let tried = attempts.tried_suffix();
                return Err(EngineError::StartFailed(format!("{detail}{tried}")));
            }
        };
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            child.terminate_group().await;
            return Err(EngineError::StartFailed("codex stdio unavailable".into()));
        };
        let (conn, mut inbound) =
            Connection::start_with(stdin, stdout, None, options.transport.clone());
        let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });
        let answer = exchange(&conn, &options, &redact, &req).await;
        conn.close_input();
        child.terminate_group().await;
        drain.abort();
        match answer {
            Err(Failure::ClosedAtStart) => {
                attempts.closed(None);
                if attempts.has_more() {
                    continue;
                }
                let tried = attempts.tried_suffix();
                return Err(EngineError::StartFailed(format!(
                    "Codex ended before it answered.{tried}"
                )));
            }
            Err(Failure::Engine(error)) => return Err(error),
            Ok(outcome) => return Ok(outcome),
        }
    }
}

enum Failure {
    /// Codex ended before the handshake, so another candidate may be tried.
    ClosedAtStart,
    Engine(EngineError),
}

impl From<EngineError> for Failure {
    fn from(error: EngineError) -> Self {
        Self::Engine(error)
    }
}

async fn exchange(
    conn: &Connection,
    options: &CodexEngineOptions,
    redact: &Redactor,
    req: &ConsumeResetCreditRequest,
) -> Result<ConsumeResetCreditOutcome, Failure> {
    timeout(CHECK_TIMEOUT, check_account(conn, options, redact, req))
        .await
        .unwrap_or_else(|_| {
            let message = "Codex did not name its account in time. No reset was used.";
            Err(EngineError::Transport(message.into()).into())
        })?;
    let mut params = json!({"idempotencyKey": req.idempotency_key});
    if let Some(credit) = &req.credit_id {
        params["creditId"] = json!(credit);
    }
    let answer = timeout(CONSUME_TIMEOUT, conn.request_value(CONSUME, &params)).await;
    let answer = match answer {
        Ok(Ok(answer)) => answer,
        Ok(Err(CallError::Rpc(RpcError { code, .. }))) if code == METHOD_NOT_FOUND => {
            return Err(EngineError::Unsupported(CONSUME.into()).into());
        }
        Ok(Err(error)) => return Err(failed(redact, CONSUME, &error)),
        Err(_) => {
            let message = "Codex did not say in time whether the reset was used.";
            return Err(EngineError::Transport(message.into()).into());
        }
    };
    outcome(&answer).ok_or_else(|| {
        let message = "Codex gave an unknown answer about the reset.";
        EngineError::Transport(message.into()).into()
    })
}

/// The handshake, and then the account Codex would spend the reset on.
async fn check_account(
    conn: &Connection,
    options: &CodexEngineOptions,
    redact: &Redactor,
    req: &ConsumeResetCreditRequest,
) -> Result<(), Failure> {
    let hello = InitializeParams::goat(&options.client_version);
    match conn.request_value(methods::INITIALIZE, &hello).await {
        Ok(_) => {}
        Err(CallError::Closed) => return Err(Failure::ClosedAtStart),
        Err(error) => return Err(failed(redact, methods::INITIALIZE, &error)),
    }
    conn.notify(methods::INITIALIZED, &Value::Null)
        .map_err(|error| failed(redact, methods::INITIALIZED, &error))?;
    let account = conn
        .request_value(methods::ACCOUNT_READ, &json!({}))
        .await
        .map_err(|error| failed(redact, methods::ACCOUNT_READ, &error))?;
    if account.pointer("/account/type").and_then(Value::as_str) != Some("chatgpt") {
        let message = "Only an account signed in with ChatGPT has limit resets.";
        return Err(EngineError::NotAllowed(message.into()).into());
    }
    let limits: RateLimitsRead = conn
        .request(methods::ACCOUNT_RATE_LIMITS_READ, &Value::Null)
        .await
        .map_err(|error| failed(redact, methods::ACCOUNT_RATE_LIMITS_READ, &error))?;
    if limits.account_id.is_none() || limits.account_id != req.expected_account_id {
        let message = "This provider is signed in to another account now. Check it again before you use a reset.";
        return Err(EngineError::NotAllowed(message.into()).into());
    }
    Ok(())
}

fn failed(redact: &Redactor, step: &str, error: &CallError) -> Failure {
    let message = redact.diagnostic(&format!("{step}: {error}"));
    Failure::Engine(EngineError::Transport(message))
}

fn outcome(answer: &Value) -> Option<ConsumeResetCreditOutcome> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    enum Wire {
        Reset,
        NothingToReset,
        NoCredit,
        AlreadyRedeemed,
    }
    Some(match Wire::deserialize(answer.get("outcome")?).ok()? {
        Wire::Reset => ConsumeResetCreditOutcome::Reset,
        Wire::NothingToReset => ConsumeResetCreditOutcome::NothingToReset,
        Wire::NoCredit => ConsumeResetCreditOutcome::NoCredit,
        Wire::AlreadyRedeemed => ConsumeResetCreditOutcome::AlreadyRedeemed,
    })
}
