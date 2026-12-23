//! Host-backed [SecretRequestLedger] and helpers for `Command::AnswerSecretRequest` (Blocker S6,
//! docs/structure/71 I-3).
//!
//! Bridges `crate::secrets::SecretRequests` to the thread store (`goat.jsonl` + fold) without ever
//! writing a secret value to any log event, error message, or cache.

use std::sync::Weak;

use async_trait::async_trait;
use goat2_contracts::{
    AgentSurfaceErrorCode, CommandError, LogEvent, RequestId, RequestKind, RequestOpened,
    RequestOutcome, RequestResolved, RequestSecret, SecretRequest, SecretRequestFailureReason,
    SecretRequestStatus, ThreadId,
};

use super::{Host, Inner};
use crate::secrets::{Clock, LedgerError, LedgerRequest, SecretRequestError, SecretRequestLedger};

const MAX_CAS_ATTEMPTS: usize = 16;

/// Thread-store-backed implementation of [SecretRequestLedger].
///
/// Holds only a `Weak<Inner>` so `Host -> SecretRequests -> HostSecretLedger` never forms a cycle.
pub(crate) struct HostSecretLedger {
    host: Weak<Inner>,
    clock: Clock,
}

impl HostSecretLedger {
    pub(crate) fn new(host: Weak<Inner>, clock: Clock) -> Self {
        Self { host, clock }
    }

    fn host(&self) -> Result<Host, LedgerError> {
        let inner = self
            .host
            .upgrade()
            .ok_or_else(|| LedgerError("host is stopping".to_owned()))?;
        Ok(Host { inner })
    }
}

/// Whether `opened`'s `expiresAt` has passed at `now_ms`.
pub fn is_expired_at(opened: &RequestOpened, now_ms: i64) -> bool {
    opened
        .expires_at
        .as_deref()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .is_some_and(|at| at.timestamp_millis() <= now_ms)
}

/// Remaining milliseconds until `opened.expires_at` at `now_ms`, or `None` when no valid expiry is
/// set. Returns `0` when already at or past expiry.
pub fn remaining_until_expiry_ms(opened: &RequestOpened, now_ms: i64) -> Option<u64> {
    let at = opened
        .expires_at
        .as_deref()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())?;
    let diff = at.timestamp_millis().saturating_sub(now_ms);
    Some(diff.max(0) as u64)
}

/// Scope that secret refs minted for `thread_id` are bound to (v1 `thread.projectId`).
///
/// Project-bound threads share `project:<id>`; standalone threads without a project get an
/// isolated `thread:<id>` scope so unrelated threads never share refs.
pub(crate) fn secret_scope(host: &Host, thread_id: &ThreadId) -> Result<String, LedgerError> {
    let card = host
        .inner
        .store
        .card(thread_id)
        .ok_or_else(|| LedgerError("thread not found".to_owned()))?;
    let scope = match &card.project_id {
        Some(project_id) => format!("project:{}", project_id.as_str()),
        None => format!("thread:{}", thread_id.as_str()),
    };
    // Every use of a stored secret asks for its scope first, so this one check covers them all.
    if let Some(intake) = host.secret_intake() {
        intake
            .check_scope(&scope, host.secret_now_ms())
            .map_err(|error| LedgerError(error.to_string()))?;
    }
    Ok(scope)
}

/// The scope of a value that another machine sent from its Vault. It is apart from the project's, so that a break in
/// the link to that machine blocks this value and no other.
pub(crate) fn other_vault_scope(host: &Host, thread_id: &ThreadId) -> Result<String, LedgerError> {
    let scope = crate::secrets::other_vault_scope(thread_id);
    if let Some(intake) = host.secret_intake() {
        intake
            .check_scope(&scope, host.secret_now_ms())
            .map_err(|error| LedgerError(error.to_string()))?;
    }
    Ok(scope)
}

const RUN_THERE: &str = "run_there:";

/// How the log records that a person chose to run the step on the machine that has the Vault item.
pub(crate) fn run_there_option(device_id: &str) -> String {
    format!("{RUN_THERE}{device_id}")
}

/// The machine of [run_there_option].
pub(crate) fn run_there_machine(resolved: &RequestResolved) -> Option<&str> {
    resolved.option_id.as_deref()?.strip_prefix(RUN_THERE)
}

/// Active run of `thread_id` according to live host runtime state exclusively.
///
/// Never falls back to `fold.active_run_id`: `actor::finish_run` clears `runtime.active_run`
/// before awaiting sign-in cleanup while `fold.active_run_id` still names the ending run, so falling
/// back to the fold would accept a secret answer for a run that has already ended.
fn active_run_of(host: &Host, thread_id: &ThreadId) -> Option<goat2_contracts::RunId> {
    host.inner
        .runtime
        .lock()
        .expect("runtime")
        .get(thread_id)
        .and_then(|rt| {
            (rt.fenced.is_none() && !rt.stopping)
                .then(|| rt.active_run.clone())
                .flatten()
        })
}

fn is_asker_active(host: &Host, thread_id: &ThreadId, opened: &RequestOpened) -> bool {
    let active_run = active_run_of(host, thread_id);
    match &opened.run_id {
        Some(req_run_id) => active_run.as_ref() == Some(req_run_id),
        None => active_run.is_some(),
    }
}

fn to_secret_request(
    thread_id: &ThreadId,
    opened: &RequestOpened,
    meta: &RequestSecret,
    status: SecretRequestStatus,
) -> SecretRequest {
    SecretRequest {
        request_id: opened.request_id.clone(),
        kind: meta.kind.clone(),
        label: meta.label.clone(),
        reason: meta.reason.clone(),
        placeholder: meta.placeholder.clone(),
        delivery: meta.delivery.clone(),
        status,
        site_origin: meta.site_origin.clone(),
        requested_by: thread_id.clone(),
        device: None,
    }
}

fn status_from_outcome(outcome: &RequestOutcome) -> SecretRequestStatus {
    match outcome {
        RequestOutcome::Saved => SecretRequestStatus::Saved,
        RequestOutcome::Decline => SecretRequestStatus::Declined,
        _ => SecretRequestStatus::Cancelled,
    }
}

/// Closes an open `RequestKind::Secret` with `outcome` (value-free `RequestResolved`) using CAS
/// (`Host::append_if`). Returns `true` if this call closed it, `false` if it was already closed or
/// the write could not be committed.
pub fn close_secret_request_if_open(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &RequestId,
    outcome: RequestOutcome,
) -> bool {
    close_secret_request_with(host, thread_id, request_id, outcome, None)
}

pub(crate) fn close_secret_request_with(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &RequestId,
    outcome: RequestOutcome,
    option_id: Option<String>,
) -> bool {
    for _ in 0..MAX_CAS_ATTEMPTS {
        let Some(card) = host.inner.store.card(thread_id) else {
            return false;
        };
        let Ok(Some(fold)) = host.inner.store.fold_checked(thread_id) else {
            return false;
        };
        let still_open = fold
            .open_requests
            .iter()
            .any(|r| r.request_id == *request_id && r.kind == RequestKind::Secret);
        if !still_open {
            return false;
        }
        let resolved = RequestResolved {
            request_id: request_id.clone(),
            outcome: outcome.clone(),
            option_id: option_id.clone(),
            text: None,
            answers: None,
        };
        match host.append_if(
            thread_id,
            &crate::store::card_cursor(&card),
            vec![LogEvent::RequestResolved(resolved)],
        ) {
            Ok(Some(_)) => return true,
            Ok(None) => continue,
            Err(_) => return false,
        }
    }
    false
}

#[async_trait]
impl SecretRequestLedger for HostSecretLedger {
    async fn load(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        let host = self.host()?;
        let Some(fold) = host
            .inner
            .store
            .fold_checked(thread_id)
            .map_err(|_| LedgerError("could not read thread state".to_owned()))?
        else {
            return Ok(None);
        };
        if let Some(opened) = fold
            .open_requests
            .iter()
            .find(|r| r.request_id == *request_id)
        {
            if opened.kind != RequestKind::Secret {
                return Ok(None);
            }
            let Some(meta) = opened.secret.as_ref() else {
                return Ok(None);
            };
            if is_expired_at(opened, (self.clock)()) {
                close_secret_request_if_open(&host, thread_id, request_id, RequestOutcome::Expired);
                return Ok(Some(LedgerRequest {
                    request: to_secret_request(
                        thread_id,
                        opened,
                        meta,
                        SecretRequestStatus::Cancelled,
                    ),
                    asker_active: false,
                }));
            }
            let asker_active = is_asker_active(&host, thread_id, opened);
            return Ok(Some(LedgerRequest {
                request: to_secret_request(thread_id, opened, meta, SecretRequestStatus::Pending),
                asker_active,
            }));
        }

        // Not in open_requests: check the thread log for an already-resolved secret request (needed
        // both to return `already_answered` and for `SecretRequests::answer`'s post-record confirm).
        let store = host.inner.store.clone();
        let tid = thread_id.clone();
        let lines = tokio::task::spawn_blocking(move || store.read_after(&tid, 0))
            .await
            .map_err(|_| LedgerError("could not read thread log".to_owned()))?
            .map_err(|_| LedgerError("could not read thread log".to_owned()))?;
        let Some(opened) = lines.iter().rev().find_map(|line| match &line.event {
            LogEvent::RequestOpened(r)
                if r.request_id == *request_id && r.kind == RequestKind::Secret =>
            {
                Some(r)
            }
            _ => None,
        }) else {
            return Ok(None);
        };
        let Some(meta) = opened.secret.as_ref() else {
            return Ok(None);
        };
        let resolved = lines.iter().rev().find_map(|line| match &line.event {
            LogEvent::RequestResolved(r) if r.request_id == *request_id => Some(r),
            _ => None,
        });
        let status = resolved
            .map(|r| status_from_outcome(&r.outcome))
            .unwrap_or(SecretRequestStatus::Cancelled);
        let asker_active = is_asker_active(&host, thread_id, opened);
        Ok(Some(LedgerRequest {
            request: to_secret_request(thread_id, opened, meta, status),
            asker_active,
        }))
    }

    async fn scope(&self, thread_id: &ThreadId) -> Result<String, LedgerError> {
        let host = self.host()?;
        secret_scope(&host, thread_id)
    }

    async fn other_vault_scope(&self, thread_id: &ThreadId) -> Result<String, LedgerError> {
        let host = self.host()?;
        other_vault_scope(&host, thread_id)
    }

    async fn record(
        &self,
        thread_id: &ThreadId,
        request: &SecretRequest,
    ) -> Result<(), LedgerError> {
        let host = self.host()?;
        let outcome = match request.status {
            SecretRequestStatus::Saved => RequestOutcome::Saved,
            SecretRequestStatus::Declined => RequestOutcome::Decline,
            SecretRequestStatus::Cancelled => RequestOutcome::Cancel,
            SecretRequestStatus::Pending | SecretRequestStatus::Unknown(_) => {
                return Err(LedgerError("invalid secret request status".to_owned()));
            }
        };

        // Serialize against `actor::finish_run` and `mcp_ops::handoff_withdraw` under the
        // thread's run fence so a concurrent close/withdraw can never overwrite `Saved`.
        let _fenced = host.fence_lock(thread_id).lock_owned().await;
        for _ in 0..MAX_CAS_ATTEMPTS {
            let Some(card) = host.inner.store.card(thread_id) else {
                return Err(LedgerError("thread not found".to_owned()));
            };
            let fold = host
                .inner
                .store
                .fold_checked(thread_id)
                .map_err(|_| LedgerError("could not read thread state".to_owned()))?
                .ok_or_else(|| LedgerError("thread not found".to_owned()))?;
            let Some(opened) = fold
                .open_requests
                .iter()
                .find(|r| r.request_id == request.request_id && r.kind == RequestKind::Secret)
            else {
                // Already closed (idempotent per SecretRequestLedger contract): leave its terminal
                // status intact so `SecretRequests::answer`'s confirmation read decides.
                return Ok(());
            };
            if is_expired_at(opened, (self.clock)()) {
                close_secret_request_if_open(
                    &host,
                    thread_id,
                    &request.request_id,
                    RequestOutcome::Expired,
                );
                return Ok(());
            }
            if !is_asker_active(&host, thread_id, opened) {
                return Ok(());
            }
            let event = LogEvent::RequestResolved(RequestResolved {
                request_id: request.request_id.clone(),
                outcome: outcome.clone(),
                option_id: None,
                text: None,
                answers: None,
            });
            match host.append_if(thread_id, &crate::store::card_cursor(&card), vec![event]) {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => continue,
                Err(_) => return Err(LedgerError("could not record secret request".to_owned())),
            }
        }
        Err(LedgerError(
            "could not record secret request after retries".to_owned(),
        ))
    }
}

/// Maps [SecretRequestError] to a value-free [CommandError] whose `reason` is the canonical
/// [SecretRequestFailureReason] literal and whose `message` is v1's fixed copy.
pub(crate) fn secret_request_command_error(error: SecretRequestError) -> CommandError {
    use SecretRequestFailureReason as R;
    let code = match &error.reason {
        R::AnswerMismatch
        | R::LoginRef
        | R::CardRef
        | R::InvalidCard
        | R::InvalidAuthenticatorSetupKey
        | R::InvalidRef
        | R::TooShortForSignIn => AgentSurfaceErrorCode::InvalidRequest,
        R::NotFound | R::RefUnavailable => AgentSurfaceErrorCode::NotFound,
        R::AlreadyAnswered => AgentSurfaceErrorCode::Conflict,
        R::AgentStopped => AgentSurfaceErrorCode::Cancelled,
        R::RefExpired => AgentSurfaceErrorCode::Expired,
        R::ReferenceUnreadable
        | R::NotAFileRequest
        | R::OriginRequired
        | R::OriginMismatch
        | R::OriginBound => AgentSurfaceErrorCode::FailedPrecondition,
        R::LoadFailed
        | R::StoreFailed
        | R::RecordFailed
        | R::ReadFailed
        | R::ConsumeFailed
        | R::Unknown(_) => AgentSurfaceErrorCode::Internal,
    };
    let retryable = matches!(error.reason, R::ReferenceUnreadable | R::ConsumeFailed);
    CommandError {
        code,
        reason: error.reason.as_str().to_owned(),
        message: error.to_string(),
        retryable,
        details: None,
    }
}
