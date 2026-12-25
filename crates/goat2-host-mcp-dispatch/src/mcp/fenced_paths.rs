//! The paths that an agent behind the Vault fence passes to GOAT's tools: their check and the answer for a refusal.

use std::path::Path;

use goat2_host_kit::data_folders::FolderRefusal;
use goat2_host_kit::fenced_files::{FenceRule, FencedCaller, FencedFolder, VAULT_FENCE_REASON};

use crate::api::{Caller, ErrorCode, SurfaceResult};

/// None when the caller runs without the fence. Ask once per call, on the thread that got it.
pub(crate) fn fenced(caller: &Caller) -> Option<FencedCaller> {
    FencedCaller::of(caller.thread_id.as_str())
}

pub(crate) fn rule_refusal(rule: FenceRule) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        VAULT_FENCE_REASON,
        rule.text(),
        false,
    )
}

/// The answer for a refusal of the fence's guard. What an unfenced agent is told as well keeps its words.
pub(crate) fn refusal(refusal: &FolderRefusal) -> SurfaceResult {
    if let Some(rule) = FenceRule::of(refusal) {
        return rule_refusal(rule);
    }
    match refusal {
        FolderRefusal::Missing => {
            SurfaceResult::err(ErrorCode::NotFound, "not_found", "Path not found", false)
        }
        FolderRefusal::NotAFile => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "path_not_file",
            "The path is not a file.",
            false,
        ),
        _ => SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "invalid_workspace_path",
            "The workspace path could not be read safely",
            false,
        ),
    }
}

/// The work folder of a tool that opens files in it. Reads the disk.
pub(crate) fn work_folder(
    caller: &FencedCaller,
    root: &Path,
) -> Result<FencedFolder, Box<SurfaceResult>> {
    let files = caller
        .files()
        .map_err(|rule| Box::new(rule_refusal(rule)))?;
    (files.work_folder(root)).map_err(|refused| Box::new(refusal(&refused)))
}

/// The folder that an agent names for new work, checked against the hidden folders. For a fenced agent the answer is its
/// path without links, so that a link that is exchanged later leads nowhere else. Everybody else keeps what they wrote, and
/// so does a path to nothing, which the caller refuses or not as it does without the fence.
pub(crate) async fn new_work_folder(
    fenced: Option<&FencedCaller>,
    folder: String,
) -> Result<String, Box<SurfaceResult>> {
    let Some(caller) = fenced.cloned() else {
        return Ok(folder);
    };
    let checked = tokio::task::spawn_blocking(move || {
        let boxed = |rule| Box::new(rule_refusal(rule));
        let files = caller.files().map_err(boxed)?;
        let path = goat2_host_worktree::home_path::expand_home_path(&folder);
        match files.folder(&path) {
            Ok(root) => Ok(root.path().to_str().map_or(folder, str::to_owned)),
            Err(refused) if FenceRule::of(&refused).is_some() => Err(Box::new(refusal(&refused))),
            Err(FolderRefusal::Missing | FolderRefusal::NotAFolder | FolderRefusal::BadPath) => {
                Ok(folder)
            }
            Err(_) => Err(boxed(FenceRule::NotChecked)),
        }
    });
    (checked.await).unwrap_or_else(|_| Err(Box::new(rule_refusal(FenceRule::NotChecked))))
}
