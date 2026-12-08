//! ACP `session/list` for an agent instance, ported from GOAT v1 (goat-si/goat 916b5ccc1b2)
//! `packages/provider-acp-registry/src/server/probeManagement.ts:183-260` (`listAcpRegistrySessions`):
//! one fresh agent process that stops after `initialize` answers one `session/list` page, and
//! [SessionPageStore] slices it into contract-sized pages. An agent that does not advertise
//! `sessionCapabilities.list` is never asked; the caller gets [ListSessionsError::Unsupported].

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_engine_api::ProviderTarget;
use serde_json::Value;

use super::contracts::AcpRegistryListSessionsResult;
use super::session_pages::{
    PageStep, SessionPageError, SessionPageStore, parse_list_sessions_page,
};
use crate::engine::AcpEngineFactory;
use crate::sign_in::{SignInAction, SignInOutcome, SignInRun, run_on_agent};

/// Bound on one listing, process start included. Shorter than the host's 30 s bound on a driver
/// call a command waits on (`providers::DRIVER_CALL_DEADLINE`), like sign-out.
pub const LIST_SESSIONS_TIMEOUT: Duration = Duration::from_secs(25);

/// Why a session page could not be listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListSessionsError {
    /// The agent does not advertise `sessionCapabilities.list`; nothing was asked of it.
    Unsupported,
    /// A stored page expired, or the agent's cursor was too long or repeated.
    Page(SessionPageError),
    /// The agent did not start or answered `session/list` with an error (redacted detail).
    Agent(String),
    /// The agent did not answer within [LIST_SESSIONS_TIMEOUT].
    TimedOut,
}

impl std::fmt::Display for ListSessionsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("This ACP agent does not list its sessions."),
            Self::Page(error) => error.fmt(f),
            Self::Agent(detail) => f.write_str(detail),
            Self::TimedOut => f.write_str("The ACP agent did not list its sessions in time."),
        }
    }
}

impl std::error::Error for ListSessionsError {}

impl From<SessionPageError> for ListSessionsError {
    fn from(error: SessionPageError) -> Self {
        Self::Page(error)
    }
}

fn lock(store: &Mutex<SessionPageStore>) -> std::sync::MutexGuard<'_, SessionPageStore> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

/// One page of the sessions the agent of `target` keeps for `cwd`, from `cursor` (a cursor an
/// earlier page of the same `store` returned). `store` must belong to this instance and launch:
/// its tokens stand for that agent's sessions.
pub async fn list_sessions(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
    cursor: Option<&str>,
    store: &Mutex<SessionPageStore>,
) -> Result<AcpRegistryListSessionsResult, ListSessionsError> {
    let folder = cwd.to_string_lossy().into_owned();
    let agent_cursor = match lock(store).begin(Instant::now(), &folder, cursor)? {
        PageStep::Served(page) => return Ok(page),
        PageStep::Fetch { agent_cursor } => agent_cursor,
    };
    let run = Arc::new(SignInRun::new(SignInAction::ListSessions {
        cwd: folder.clone(),
        cursor: agent_cursor.clone(),
    }));
    let outcome = tokio::time::timeout(
        LIST_SESSIONS_TIMEOUT,
        run_on_agent(factory, target, cwd, &BTreeMap::new(), run, None),
    )
    .await
    .map_err(|_| ListSessionsError::TimedOut)?
    .map_err(ListSessionsError::Agent)?;
    let (initialize, page) = match outcome {
        Some(SignInOutcome::SessionsListed { initialize, page }) => (initialize, page),
        Some(SignInOutcome::SessionListUnsupported) => return Err(ListSessionsError::Unsupported),
        _ => {
            return Err(ListSessionsError::Agent(
                "The ACP agent did not answer session/list.".to_owned(),
            ));
        }
    };
    // v1 probeManagement.ts:254-256.
    let advertised = |pointer: &str| initialize.pointer(pointer).is_some_and(|v| !v.is_null());
    let fetched = parse_list_sessions_page(
        &page,
        initialize.pointer("/agentCapabilities/loadSession") == Some(&Value::Bool(true)),
        advertised("/agentCapabilities/sessionCapabilities/resume"),
        advertised("/agentCapabilities/sessionCapabilities/delete"),
    )?;
    Ok(lock(store).complete(Instant::now(), &folder, agent_cursor.as_deref(), fetched)?)
}
