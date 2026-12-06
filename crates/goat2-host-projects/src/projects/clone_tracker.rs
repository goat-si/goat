//! Clone progress and cancellation, ported from v1 ProjectCloneTracker.ts (916b5ccc1b2).

use super::{
    ProjectCreate, Projects, ProjectsError,
    clone::{self, CloneOptions},
};
use goat2_contracts::{
    AgentSurfaceErrorCode as Code, CommandError, PROJECT_CLONE_DETAIL_MAX_LENGTH,
    PROJECT_CLONE_ERROR_MAX_LENGTH, ProjectCloneActionResult, ProjectCloneFailureReason as Reason,
    ProjectCloneInput, ProjectClonePhase as Phase, ProjectCloneSnapshot, ProjectCloneStage,
    ProjectCloneStarted, ProjectId, ProjectText, SourceControlCloneProtocol,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;

#[derive(Clone, PartialEq, Eq)]
pub struct StartProjectCloneRequest {
    pub client_request_id: String,
    pub remote_url: ProjectText,
    pub destination_path: ProjectText,
    pub title: Option<ProjectText>,
    pub protocol: Option<SourceControlCloneProtocol>,
}
struct Entry {
    snapshot: ProjectCloneSnapshot,
    cancel: watch::Sender<bool>,
    settled: watch::Sender<bool>,
    cancel_requested: bool,
    completing: bool,
    pulse: watch::Sender<u64>,
}
#[derive(Default)]
struct State {
    seq: u64,
    entries: Vec<Entry>,
    receipts: HashMap<String, ([u8; 32], ProjectCloneStarted)>,
    receipt_order: VecDeque<String>,
    shutdown: bool,
}
pub struct ProjectCloneTracker {
    projects: Result<Arc<Projects>, String>,
    data_dir: PathBuf,
    roots: Option<Vec<PathBuf>>,
    git: Option<PathBuf>,
    stall_after: Duration,
    stall_timeout: Duration,
    done_retention: Duration,
    state: Mutex<State>,
    changes: watch::Sender<Vec<ProjectCloneSnapshot>>,
}
fn error(code: Code, reason: &str, message: &str) -> Box<CommandError> {
    Box::new(CommandError {
        code,
        reason: reason.into(),
        message: message.into(),
        retryable: false,
        details: None,
    })
}
fn clone_error(e: clone::CloneError) -> Box<CommandError> {
    let (code, reason) = match e.reason {
        Reason::InvalidUrl => (Code::InvalidRequest, "invalid_url"),
        Reason::DestinationOutsideAllowedRoots => {
            (Code::InvalidRequest, "destination_outside_allowed_roots")
        }
        Reason::DestinationNotEmpty => (Code::FailedPrecondition, "destination_not_empty"),
        Reason::DestinationNotDirectory => (Code::FailedPrecondition, "destination_not_directory"),
        Reason::CloneInProgress => (Code::Conflict, "clone_in_progress"),
        _ => (Code::InvalidRequest, "invalid_request"),
    };
    error(code, reason, &clone::redact_url_credentials(&e.detail))
}
fn clamp(text: &str, max: usize) -> String {
    let text = clone::redact_url_credentials(text);
    if text.chars().count() <= max {
        text
    } else {
        format!(
            "{}…",
            text.chars().take(max.saturating_sub(1)).collect::<String>()
        )
    }
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
fn request_digest(req: &StartProjectCloneRequest) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in [
        Some(req.remote_url.as_str()),
        Some(req.destination_path.as_str()),
        req.title.as_ref().map(ProjectText::as_str),
        req.protocol.as_ref().map(|p| match p {
            SourceControlCloneProtocol::Ssh => "ssh",
            SourceControlCloneProtocol::Https => "https",
            SourceControlCloneProtocol::Auto => "auto",
        }),
    ] {
        match part {
            Some(value) => {
                hash.update([1]);
                hash.update((value.len() as u64).to_be_bytes());
                hash.update(value.as_bytes());
            }
            None => hash.update([0]),
        }
    }
    hash.finalize().into()
}
impl ProjectCloneTracker {
    pub fn new(
        projects: Result<Arc<Projects>, String>,
        data_dir: PathBuf,
        roots: Option<Vec<PathBuf>>,
        git: Option<PathBuf>,
    ) -> Arc<Self> {
        let (changes, _) = watch::channel(Vec::new());
        Arc::new(Self {
            projects,
            data_dir,
            roots,
            git,
            stall_after: Duration::from_secs(20),
            stall_timeout: clone::DEFAULT_CLONE_STALL_TIMEOUT,
            done_retention: Duration::from_secs(30),
            state: Mutex::new(State::default()),
            changes,
        })
    }
    pub fn subscribe(&self) -> watch::Receiver<Vec<ProjectCloneSnapshot>> {
        self.changes.subscribe()
    }
    fn publish(&self, state: &State) {
        self.changes
            .send_replace(state.entries.iter().map(|e| e.snapshot.clone()).collect());
    }
    fn update(&self, id: &str, f: impl FnOnce(&mut Entry)) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(i) = s
            .entries
            .iter()
            .position(|e| e.snapshot.clone_id == id && e.snapshot.phase == Phase::Running)
        {
            s.seq += 1;
            let seq = s.seq;
            f(&mut s.entries[i]);
            s.entries[i].snapshot.sequence = seq;
            self.publish(&s);
        }
    }
    pub fn start(
        self: &Arc<Self>,
        req: StartProjectCloneRequest,
    ) -> Result<ProjectCloneStarted, Box<CommandError>> {
        let projects = self
            .projects
            .as_ref()
            .map_err(|_| {
                error(
                    Code::Unavailable,
                    "not_available",
                    "Projects are unavailable.",
                )
            })?
            .clone();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.shutdown {
            return Err(error(
                Code::Unavailable,
                "not_available",
                "Host is shutting down.",
            ));
        }
        let digest = request_digest(&req);
        if let Some((old, started)) = state.receipts.get(&req.client_request_id) {
            return if *old == digest {
                Ok(started.clone())
            } else {
                Err(error(
                    Code::Conflict,
                    "idempotency_conflict",
                    "Request ID was already used with different arguments.",
                ))
            };
        }
        let url = clone::validate_and_normalize_ws_clone_url(req.remote_url.as_str(), req.protocol)
            .map_err(clone_error)?;
        let title = match req.title.clone() {
            Some(title) => title,
            None => ProjectText::parse(&url.repo_name).map_err(|_| {
                error(
                    Code::InvalidRequest,
                    "invalid_url",
                    "Invalid repository name.",
                )
            })?,
        };
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let named = projects.named_projects_root();
        let roots = self
            .roots
            .clone()
            .unwrap_or_else(|| clone::default_clone_allowed_roots(&named, home.as_deref()));
        let managed_worktrees = crate::worktree::directory::managed_worktrees_directories(
            "",
            &[],
            &self.data_dir.join("worktrees"),
            home.as_deref(),
        );
        let policy = clone::ClonePathPolicy::new(
            home.clone(),
            roots.clone(),
            self.data_dir.clone(),
            named.clone(),
            managed_worktrees,
        );
        let dest =
            clone::validate_clone_path_with_policy_struct(req.destination_path.as_str(), &policy)
                .map_err(clone_error)?;
        let dest_text = dest.to_string_lossy().into_owned();
        let matches_destination = |other: &str| {
            super::paths::same_folder(other, &dest_text)
                || clone::canonicalize_with_nonexistent_tail(std::path::Path::new(other)).is_ok_and(
                    |path| {
                        clone::path_components_equal(&path, &dest, clone::CASE_INSENSITIVE_PATHS)
                    },
                )
        };
        if state.entries.iter().any(|e| {
            e.snapshot.phase == Phase::Running && matches_destination(&e.snapshot.destination_path)
        }) {
            return Err(error(
                Code::Conflict,
                "clone_in_progress",
                "A clone into this destination is already in progress.",
            ));
        }
        if projects
            .list(false)
            .iter()
            .any(|p| matches_destination(p.workspace_root.as_str()))
        {
            return Err(error(
                Code::Conflict,
                "project_conflict",
                "Destination already belongs to a project.",
            ));
        }
        clone::validate_ws_clone_destination_with_policy_struct(
            req.destination_path.as_str(),
            &policy,
        )
        .map_err(clone_error)?;
        let input = ProjectCloneInput {
            provider: None,
            repository: None,
            remote_url: Some(ProjectText::parse(&url.clone_url).map_err(|_| {
                error(
                    Code::InvalidRequest,
                    "invalid_url",
                    "Invalid repository URL.",
                )
            })?),
            destination_path: ProjectText::parse(&dest_text).map_err(|_| {
                error(
                    Code::InvalidRequest,
                    "invalid_request",
                    "Invalid destination.",
                )
            })?,
            protocol: req.protocol,
        };
        let permit = clone::admit_clone_with_policy(&input, policy).map_err(clone_error)?;
        let id = format!("clone_{}", uuid::Uuid::new_v4().simple());
        state.seq += 1;
        let snapshot = ProjectCloneSnapshot {
            clone_id: id.clone(),
            project_id: None,
            remote_url: url.redacted_url,
            destination_path: dest_text,
            phase: Phase::Running,
            stage: ProjectCloneStage::Connecting,
            percent: None,
            detail: None,
            stalled: false,
            error: None,
            error_reason: None,
            started_at: now(),
            ended_at: None,
            sequence: state.seq,
        };
        let started = ProjectCloneStarted {
            clone_id: id.clone(),
            snapshot: snapshot.clone(),
        };
        let (cancel, cancel_rx) = watch::channel(false);
        let (settled, _) = watch::channel(false);
        let (pulse, pulse_rx) = watch::channel(0);
        state.entries.push(Entry {
            snapshot,
            cancel,
            settled,
            cancel_requested: false,
            completing: false,
            pulse,
        });
        state
            .receipts
            .insert(req.client_request_id.clone(), (digest, started.clone()));
        state.receipt_order.push_back(req.client_request_id.clone());
        while state.receipt_order.len() > 256 {
            if let Some(key) = state.receipt_order.pop_front() {
                state.receipts.remove(&key);
            }
        }
        self.publish(&state);
        drop(state);
        let tracker = self.clone();
        tokio::spawn(async move {
            let stall_tracker = tracker.clone();
            let stall_id = id.clone();
            let stall_task = tokio::spawn(async move {
                let mut pulse_rx = pulse_rx;
                loop {
                    if tokio::time::timeout(stall_tracker.stall_after, pulse_rx.changed())
                        .await
                        .is_err()
                    {
                        stall_tracker.update(&stall_id, |e| e.snapshot.stalled = true);
                        if pulse_rx.changed().await.is_err() {
                            break;
                        }
                    }
                }
            });
            let progress_tracker = tracker.clone();
            let progress_id = id.clone();
            let opts = CloneOptions {
                stall_timeout: Some(tracker.stall_timeout),
                git: tracker.git.clone(),
                on_progress: Some(Arc::new(move |p| {
                    progress_tracker.update(&progress_id, |e| {
                        e.snapshot.stage = p.stage;
                        e.snapshot.percent = p.percent;
                        e.snapshot.detail = p
                            .detail
                            .as_deref()
                            .map(|x| clamp(x, PROJECT_CLONE_DETAIL_MAX_LENGTH));
                        e.snapshot.stalled = false;
                        e.pulse.send_modify(|v| *v += 1);
                    });
                })),
                ..CloneOptions::default()
            };
            let result = clone::execute_ws_clone_with_cleanup(
                permit,
                opts,
                cancel_rx,
                roots,
                tracker.data_dir.clone(),
                named,
            )
            .await;
            stall_task.abort();
            let result = result.map(|(r, _)| r).map_err(|(e, _)| e);
            #[cfg(test)]
            if let Ok(ref cloned) = result {
                let pause_path = PathBuf::from(cloned.cwd.as_str());
                let _ = tokio::task::spawn_blocking(move || {
                    super::clone_race_tests::pause_at(&pause_path, "post_clone_before_lock");
                })
                .await;
            }
            let cancelled = {
                let mut s = tracker.state.lock().unwrap_or_else(|p| p.into_inner());
                let e = s
                    .entries
                    .iter_mut()
                    .find(|e| e.snapshot.clone_id == id)
                    .expect("running clone retained");
                let cancelled = e.cancel_requested;
                if result.is_ok() {
                    e.completing = true;
                }
                cancelled
            };
            let outcome = match result {
                Ok(cloned) => {
                    let pid = ProjectId::new(format!("project_{}", uuid::Uuid::new_v4().simple()));
                    match tokio::task::spawn_blocking(move || {
                        let project = projects.create_verified(ProjectCreate {
                            project_id: pid,
                            title,
                            workspace_root: cloned.cwd.as_str().to_owned(),
                            create_workspace_root_if_missing: false,
                            scripts: None,
                            key: None,
                        })?;
                        projects.seed_setup_script_approval_if_unapproved(&project);
                        Ok::<_, ProjectsError>(project)
                    })
                    .await
                    {
                        Ok(Ok(project)) => (Phase::Done, Some(project.id), None, None),
                        Ok(Err(e)) => {
                            let reason = if matches!(e, ProjectsError::Conflict { .. }) {
                                Reason::ProjectConflict
                            } else {
                                Reason::CloneFailed
                            };
                            (
                                Phase::Failed,
                                None,
                                Some(reason),
                                Some(clamp(&e.to_string(), PROJECT_CLONE_ERROR_MAX_LENGTH)),
                            )
                        }
                        Err(_) => (
                            Phase::Failed,
                            None,
                            Some(Reason::CloneFailed),
                            Some("Project registration failed.".into()),
                        ),
                    }
                }
                Err(e) => match e {
                    e if !cancelled && e.reason != Reason::Cancelled => {
                        let detail = if let Some(leftover) = e.leftover_notice.as_deref() {
                            if e.detail.contains(leftover) {
                                clamp(
                                    &clone::redact_url_credentials(&e.detail),
                                    PROJECT_CLONE_ERROR_MAX_LENGTH,
                                )
                            } else {
                                super::clone_cleanup::format_error_with_leftover(
                                    &e.detail,
                                    leftover,
                                    PROJECT_CLONE_ERROR_MAX_LENGTH,
                                )
                            }
                        } else {
                            clamp(
                                &clone::redact_url_credentials(&e.detail),
                                PROJECT_CLONE_ERROR_MAX_LENGTH,
                            )
                        };
                        (Phase::Failed, None, Some(e.reason), Some(detail))
                    }
                    e => {
                        let leftover = e.leftover_notice.as_deref().map(|note| {
                            super::clone_cleanup::format_error_with_leftover(
                                "",
                                note,
                                PROJECT_CLONE_ERROR_MAX_LENGTH,
                            )
                        });
                        (Phase::Cancelled, None, Some(Reason::Cancelled), leftover)
                    }
                },
            };
            tracker.update(&id, |e| {
                e.snapshot.phase = if e.cancel_requested && !e.completing {
                    Phase::Cancelled
                } else {
                    outcome.0
                };
                e.snapshot.project_id = outcome.1;
                e.snapshot.error_reason = if e.snapshot.phase == Phase::Cancelled {
                    Some(Reason::Cancelled)
                } else {
                    outcome.2
                };
                // On clean cancellation `outcome.3` is `None`; when staging cleanup left a folder
                // on disk, surface the redacted leftover notice in `error` (1,000-char budget).
                e.snapshot.error = outcome.3;
                e.snapshot.stalled = false;
                e.snapshot.ended_at = Some(now());
                if e.snapshot.phase == Phase::Done {
                    e.snapshot.percent = Some(100);
                }
            });
            {
                let mut s = tracker.state.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(e) = s.entries.iter().find(|e| e.snapshot.clone_id == id) {
                    e.settled.send_replace(true);
                }
                while s
                    .entries
                    .iter()
                    .filter(|e| e.snapshot.phase != Phase::Running)
                    .count()
                    > 32
                {
                    if let Some(i) = s
                        .entries
                        .iter()
                        .position(|e| e.snapshot.phase != Phase::Running)
                    {
                        s.entries.remove(i);
                    }
                }
                tracker.publish(&s);
            }
            if outcome.0 == Phase::Done {
                tokio::time::sleep(tracker.done_retention).await;
                let mut s = tracker.state.lock().unwrap_or_else(|p| p.into_inner());
                s.entries.retain(|e| e.snapshot.clone_id != id);
                tracker.publish(&s);
            }
        });
        Ok(started)
    }
    pub async fn cancel(&self, id: &str) -> ProjectCloneActionResult {
        let mut settled = {
            let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let Some(e) = s.entries.iter_mut().find(|e| {
                e.snapshot.clone_id == id && e.snapshot.phase == Phase::Running && !e.completing
            }) else {
                return ProjectCloneActionResult { applied: false };
            };
            e.cancel_requested = true;
            e.cancel.send_replace(true);
            e.settled.subscribe()
        };
        let finished = tokio::time::timeout(Duration::from_secs(60), async {
            while !*settled.borrow_and_update() {
                if settled.changed().await.is_err() {
                    return false;
                }
            }
            true
        })
        .await
        .unwrap_or(false);
        let applied = finished
            && self
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entries
                .iter()
                .any(|e| e.snapshot.clone_id == id && e.snapshot.phase == Phase::Cancelled);
        ProjectCloneActionResult { applied }
    }
    #[cfg(test)]
    pub fn is_cancel_requested(&self, id: &str) -> bool {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.entries
            .iter()
            .any(|e| e.snapshot.clone_id == id && e.cancel_requested)
    }
    pub fn shutdown(&self) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.shutdown = true;
        for e in &mut s.entries {
            if e.snapshot.phase == Phase::Running && !e.completing {
                e.cancel_requested = true;
                e.cancel.send_replace(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_configures_bounded_clone_stall_timeout() {
        let tracker = ProjectCloneTracker::new(
            Err("unavailable".into()),
            PathBuf::from("/tmp/goat2-data"),
            None,
            None,
        );
        assert_eq!(tracker.stall_timeout, clone::DEFAULT_CLONE_STALL_TIMEOUT);
        assert!(tracker.stall_timeout > tracker.stall_after);
    }
}
