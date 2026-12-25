//! #7315: moving a thread to a project, to another one, or out of its project. Pure rules; the host
//! takes the locks and writes (`goat2-host-core/src/thread_actions/set_project.rs`).
use super::{LogEvent, ProjectId, Reason, Refusal, ThreadCard, ThreadChanged};
use crate::core::cross_thread::runtime_mode_exceeds;
use goat2_contracts::{
    BranchExecutionMode, BranchSwitched, EngineDriver, Project, RunId, RuntimeMode, ThreadEnvMode,
    ThreadKind, ThreadWorkspace,
};

pub const BUSY: &str = "Stop the thread before moving it to another project.";

/// Where a thread goes: the project (none takes it out of its project) and the folder it works in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveTarget {
    pub project_id: Option<ProjectId>,
    pub root: String,
}

impl MoveTarget {
    pub fn holds(&self, card: &ThreadCard) -> bool {
        card.project_id == self.project_id
    }
}

fn refuse(message: &str) -> Refusal {
    Refusal::passing(Reason::NotAllowed, message)
}

pub fn missing() -> Refusal {
    Refusal::passing(Reason::ThreadNotFound, "thread not found")
}

pub fn busy() -> Refusal {
    Refusal::passing(Reason::ThreadRunning, BUSY)
}

pub fn internal(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(Reason::Internal, error.to_string())
}

/// `refusal` came after some of the thread's chats were written. The same move again finishes it.
pub fn partly(refusal: Refusal) -> Refusal {
    let why = refusal.message;
    Refusal::passing(
        Reason::PartlyMoved,
        format!("Some of this thread's chats did not move yet: {why} Move it again to finish."),
    )
}

/// The folder threads of `project` work in.
pub fn project_root(project: Option<Project>) -> Result<String, Refusal> {
    let missing = || Refusal::passing(Reason::ProjectNotFound, "project not found");
    let project = project.ok_or_else(missing)?;
    if project.archived_at.is_some() {
        return Err(refuse(
            "Project is archived. Restore it before moving threads to it.",
        ));
    }
    Ok(project.workspace_root.as_str().to_owned())
}

pub fn folder_unavailable(error: std::io::Error) -> Refusal {
    if error.kind() == std::io::ErrorKind::TimedOut {
        Refusal::passing(Reason::WorkspaceNotResponding, error.to_string())
    } else {
        Refusal::passing(Reason::NotAvailable, "The project's folder is unavailable.")
    }
}

pub fn log_failed() -> Refusal {
    let why = "The thread log failed to write; restart the host.";
    Refusal::passing(Reason::RestartRequired, why)
}

/// A project delete met a thread that is moving or changing its workspace.
pub fn changing_folder() -> Refusal {
    let why = "A thread of this project is changing its folder. Try again.";
    Refusal::passing(Reason::ThreadRunning, why)
}

/// Whether `card` may move. `with_main` is a side chat that goes along with its main thread; an
/// archived one does too, because closing a side chat's tab archives it.
pub fn check(
    card: &ThreadCard,
    with_main: bool,
    ceiling: Option<&RuntimeMode>,
) -> Result<(), Refusal> {
    if ceiling.is_some_and(|mode| runtime_mode_exceeds(mode, &card.engine.runtime_mode)) {
        return Err(Refusal::passing(
            Reason::RuntimeModeEscalationDenied,
            "Thread exceeds the caller's runtime mode.",
        ));
    }
    if card.kind == ThreadKind::Bot {
        return Err(refuse("A bot's thread cannot move to a project."));
    }
    if card.side_chat_of.is_some() && !with_main {
        return Err(refuse(
            "A side chat moves with its main thread. Move the main thread.",
        ));
    }
    if card.kind == ThreadKind::Worker {
        return Err(refuse(
            "A subagent stays with the thread that started it. Detach it first.",
        ));
    }
    if card.archived_at.is_some() && !with_main {
        return Err(refuse("Thread is archived. Restore it before moving it."));
    }
    if card
        .workspace
        .as_ref()
        .is_some_and(|w| w.mode != ThreadEnvMode::Local || w.worktree_path.is_some() || w.managed)
    {
        return Err(refuse(
            "This thread works in a worktree of its project. Switch it to the project folder before moving it.",
        ));
    }
    Ok(())
}

/// Whether a new folder ends the thread's engine session. Codex takes the folder when it resumes;
/// other engines may look their sessions up by folder.
pub fn loses_session(card: &ThreadCard) -> bool {
    card.engine_ref
        .as_ref()
        .is_some_and(|engine| engine.driver != EngineDriver::Codex)
}

/// Whether a thread whose session ends with its folder can take its history along. Only its own runs
/// go into the new session. `head` is its last run.
pub fn keeps_history(card: &ThreadCard, head: Option<&RunId>) -> Result<(), Refusal> {
    if card.forked_from.is_some() {
        // The history a fork began with is in its session or its source thread, not in its own log.
        return Err(refuse(
            "This fork would lose the history it started with. Leave it in its folder, or start a new thread in the project.",
        ));
    }
    if head.is_none() {
        return Err(refuse(
            "Send this thread its first message before moving it, or its history would be lost.",
        ));
    }
    Ok(())
}

/// The lines that move `card`, written as one append. `new_folder` says the working folder really
/// changes; without it the session stays. `head` is the thread's last run, read when
/// [loses_session] holds.
pub fn events(
    card: &ThreadCard,
    target: &MoveTarget,
    new_folder: bool,
    head: Option<RunId>,
) -> Result<Vec<LogEvent>, Refusal> {
    if target.holds(card) {
        return Ok(Vec::new());
    }
    let workspace = new_folder.then(|| {
        Some(ThreadWorkspace {
            mode: ThreadEnvMode::Local,
            root: target.root.clone(),
            worktree_path: None,
            branch: None,
            base_ref: None,
            managed: false,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        })
    });
    let mut events = vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
        project_id: Some(target.project_id.clone()),
        workspace,
        ..ThreadChanged::default()
    }))];
    if new_folder && loses_session(card) {
        keeps_history(card, head.as_ref())?;
        events.push(LogEvent::BranchSwitched(Box::new(BranchSwitched {
            active_head_run_id: head.clone(),
            previous_head_run_id: head,
            rewound_before_run_id: None,
            execution_mode: BranchExecutionMode::ContextCarryover,
            engine_ref: None,
            restored_checkpoint_turn: None,
        })));
    }
    Ok(events)
}
