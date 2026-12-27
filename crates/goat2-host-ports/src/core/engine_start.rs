//! What an engine start needs from the host and what a start that failed leaves behind: the resend hold, the
//! native subagent limit and the thread's scratch folder. Moved unchanged from goat2-host-core
//! `core/actor/support.rs`.

use goat2_contracts::{LogEvent, RequestKind, RequestOpened, RunId};
use goat2_engine_api::{EngineError, ProviderTarget};

/// The reason a failed engine start records: one "engine start failed:" prefix whatever the
/// error (a StartFailed error already names it in its Display).
pub fn start_failure(error: &EngineError) -> String {
    match error {
        EngineError::StartFailed(reason) => format!("engine start failed: {reason}"),
        other => format!("engine start failed: {other}"),
    }
}

/// The summary of the hold a run whose engine could not start opens: an agent may answer this
/// one over MCP (`thread.resend`), since nothing reached the engine (the screens match it too,
/// apps/web/src/host/cardSelectors.ts FAILED_START_SUMMARY).
pub const START_FAILED_SUMMARY: &str = "The engine could not start. Retry or drop?";

/// The resend request a run that never reached the engine opens (an engine start that failed
/// or was declined). Written before that run's run.finished in the same append: the store then
/// holds the run's still-queued inputs behind it (structure: Fold resend rule), and the person
/// chooses resend (safe, nothing was sent) or drop.
pub fn model_refused_hold(run_id: &RunId) -> LogEvent {
    let mut hold = start_failed_hold(run_id, None);
    if let LogEvent::RequestOpened(request) = &mut hold {
        request.summary =
            "The model could not run here, so nothing was sent. Retry or drop?".to_owned();
    }
    hold
}

/// `context` says why the start failed (missing worktree restore error or engine start failure).
pub fn start_failed_hold(run_id: &RunId, context: Option<&str>) -> LogEvent {
    let context = context.map(str::trim).filter(|c| !c.is_empty()).map(|c| {
        goat2_contracts::text::clamp_chars(c, goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS)
    });
    LogEvent::RequestOpened(RequestOpened {
        context,
        ..RequestOpened::new(
            crate::store::resend_request_id(run_id),
            Some(run_id.clone()),
            RequestKind::Resend,
            START_FAILED_SUMMARY.to_owned(),
        )
    })
}

/// v1's worker profile `maxLanes` (packages/contracts/src/permissionProfiles.ts:43 @ 916b5ccc1b2):
/// a worker's native subagents may research and review (RoleTemplates.ts:64), although it cannot
/// start GOAT children.
const WORKER_NATIVE_SUBAGENTS: u32 = 3;

/// The most engine-native subagents a thread's engine may run (GOAT v1 goatclaw `maxLanes` as
/// `nativeSubagentLimit`, apps/server/src/orchestration-v2/goatSessionConfig.ts:10-26 @
/// 916b5ccc1b2), as v1 with goatclaw on (lane E): a person's thread gets its child budget
/// (`max_children`, default `DEFAULT_MAX_CHILDREN_PER_PARENT` = 32); a worker gets v1's worker
/// profile ([WORKER_NATIVE_SUBAGENTS]); a bot thread none, as v1's bot session
/// (`sessionNativeSubagentLimit` 0), and delegates through workers; a kind this build does not
/// know none (fail closed).
pub fn native_subagent_limit(kind: &goat2_contracts::ThreadKind, max_children: usize) -> u32 {
    match kind {
        goat2_contracts::ThreadKind::User => u32::try_from(max_children).unwrap_or(u32::MAX),
        goat2_contracts::ThreadKind::Worker => WORKER_NATIVE_SUBAGENTS,
        _ => 0,
    }
}

/// Resolves the per-worktree scratch directory (`GOAT_SCRATCH`) consistently with
/// `crate::worktree::directory::resolve_worktree_scratch_dir`.
///
/// Scoped to threads with an explicit `worktree_path` so non-worktree threads (e.g. `$HOME`) do
/// not create unmanaged scratch directories that worktree cleanup would never reclaim.
pub fn resolve_thread_scratch_dir(
    workspace: Option<&goat2_contracts::ThreadWorkspace>,
    _cwd: &str,
    home: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let target = workspace
        .and_then(|w| w.worktree_path.as_deref())
        .map(str::trim)
        .filter(|p| !p.is_empty())?;
    crate::worktree::directory::resolve_worktree_scratch_dir(
        home,
        &data_dir.join("worktrees"),
        std::path::Path::new(target),
    )
    .ok()
}

/// Injects `GOAT_SCRATCH` into an engine provider target's launch environment without overriding
/// an explicitly configured value.
pub fn inject_engine_workspace_env(
    target: &mut ProviderTarget,
    workspace: Option<&goat2_contracts::ThreadWorkspace>,
    cwd: &str,
    home: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) {
    let Some(scratch_dir) = resolve_thread_scratch_dir(workspace, cwd, home, data_dir) else {
        return;
    };
    let _ = std::fs::create_dir_all(&scratch_dir);
    let launch = target.launch.get_or_insert_with(Default::default);
    launch
        .env
        .entry("GOAT_SCRATCH".to_owned())
        .or_insert_with(|| scratch_dir.to_string_lossy().into_owned());
}
