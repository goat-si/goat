//! The Files tab's writes in a thread's own workspace (`workspace_write_file`, `workspace_create_directory`) and Add
//! project's New folder (`create_directory`), served by the core command path (moved out of goat2-host-core's
//! execute arms, PART_HOT_W4 §4). The thread's folder is resolved on this host from its card, never from the
//! client's `cwd`; every file step runs on a blocking thread.

use std::path::PathBuf;

use goat2_contracts::{CommandValue, ThreadCard, ThreadKind, WorktreePreparation};
use goat2_host_assets::files::{FilesService, file_io};

use crate::api::{CommandError, Reason, command_error};

/// Why a Files tab write did not run. `Passing` refusals are not kept for the request key: a resend runs again
/// (the workspace may be ready by then).
#[derive(Debug)]
pub enum FilesRefusal {
    Error(CommandError),
    Passing(Reason, &'static str),
}

impl FilesRefusal {
    /// The refusal as one that is kept for the request key (New folder is a reserved write: its answer is final).
    pub fn into_error(self) -> CommandError {
        match self {
            Self::Error(error) => error,
            Self::Passing(reason, message) => command_error(reason, message),
        }
    }
}

impl From<CommandError> for FilesRefusal {
    fn from(error: CommandError) -> Self {
        Self::Error(error)
    }
}

/// The folder a Files tab write lands in: the thread's own workspace on this host, ready and existing.
pub async fn thread_files_cwd(card: Option<ThreadCard>) -> Result<String, FilesRefusal> {
    let card = card.ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    if card.kind != ThreadKind::User && card.workspace.is_none() {
        return Err(file_io::FileFailure::WorkspacePathOutsideRoot
            .to_command_error()
            .into());
    }
    if card.workspace.as_ref().is_some_and(|workspace| {
        workspace.preparation.is_some() && workspace.preparation != Some(WorktreePreparation::Ready)
    }) {
        return Err(FilesRefusal::Passing(
            Reason::NotAvailable,
            "The thread workspace is not ready.",
        ));
    }
    let unavailable =
        FilesRefusal::Passing(Reason::NotAvailable, "The thread workspace is unavailable.");
    match goat2_host_worktree::thread_cwd::resolve_cwd_for_person(&card).await {
        Ok(cwd) if !cwd.trim().is_empty() => Ok(cwd),
        _ => Err(unavailable),
    }
}

/// Runs `work` on the thread's folder on a blocking thread, once the folder is known to be an existing workspace;
/// the search index walks again after it succeeded.
async fn in_thread_workspace<T: Send + 'static>(
    card: Option<ThreadCard>,
    what: &'static str,
    work: impl FnOnce(&str) -> Result<T, file_io::FileFailure> + Send + 'static,
) -> Result<T, FilesRefusal> {
    let cwd = thread_files_cwd(card).await?;
    let done = tokio::task::spawn_blocking(move || {
        if !file_io::known_workspace(&cwd, &[PathBuf::from(&cwd)]) {
            return Err(file_io::FileFailure::WorkspacePathOutsideRoot);
        }
        let done = work(&cwd);
        if done.is_ok() {
            FilesService::shared().search_written(&cwd);
        }
        done
    })
    .await
    .map_err(|_| command_error(Reason::Internal, what))?;
    done.map_err(|failure| failure.to_command_error().into())
}

/// `workspace_write_file`: saves the file in the thread's workspace.
pub async fn write_in_thread(
    card: Option<ThreadCard>,
    relative_path: String,
    contents: String,
    expected_version: Option<String>,
    text_format: Option<goat2_contracts::workspace_files::WorkspaceTextFormat>,
) -> Result<CommandValue, FilesRefusal> {
    let written = in_thread_workspace(card, "the file save did not finish", move |cwd| {
        file_io::write(
            cwd,
            &relative_path,
            &contents,
            expected_version.as_deref(),
            text_format.as_ref(),
        )
    })
    .await?;
    Ok(CommandValue {
        workspace_file_written: Some(Box::new(written)),
        ..Default::default()
    })
}

/// `workspace_create_directory`: makes the folder in the thread's workspace (`internal`: the host's data folder).
pub async fn create_directory_in_thread(
    card: Option<ThreadCard>,
    relative_path: String,
    internal: PathBuf,
) -> Result<CommandValue, FilesRefusal> {
    let made = in_thread_workspace(card, "making the folder did not finish", move |cwd| {
        file_io::create_directory(cwd, &relative_path, Some(&internal))
    })
    .await?;
    Ok(CommandValue {
        workspace_directory_created: Some(made),
        ..Default::default()
    })
}

/// `create_directory`: Add project's New folder under a browsed folder (`internal`: the host's data folder).
pub async fn create_browsed_directory(
    parent_path: String,
    name: String,
    internal: PathBuf,
) -> Result<CommandValue, CommandError> {
    let made = tokio::task::spawn_blocking(move || {
        file_io::create_browsed_directory(&parent_path, &name, Some(&internal))
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "making the folder did not finish"))?;
    match made {
        Ok(entry) => Ok(CommandValue {
            directory_created: Some(Box::new(entry)),
            ..Default::default()
        }),
        Err(failure) => Err(failure.to_command_error()),
    }
}
