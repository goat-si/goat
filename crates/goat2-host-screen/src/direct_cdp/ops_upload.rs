//! upload (the "upload" case of the retired Node helper's tabActions.ts with uploadSecurity.ts): attach
//! local files to a file input.
//!
//! The host already verified and staged every path ([crate::screen::upload_guard]) and passes the
//! staging roots as the upload roots; that staging ends with the call. The paths are verified again
//! here against those roots (defense in depth: authorized root, no `..`, no symlink below the root,
//! a regular file opened without following links) and copied into private staging that lives as
//! long as the tab, so the browser never opens a path the page or a workspace process could swap.

use super::outcome::{dispatched_ok, lost_channel, refused};
use super::tab::TabHandle;
use super::transport::CdpError;
use crate::screen::upload_guard::{StagedUpload, StagedUploadDir, stage_upload_file_path};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

const MAX_UPLOAD_FILES: usize = 16;
/// Upload calls whose staging is kept per tab; the oldest call's files go past this
/// (uploadSecurity.ts MAX_STAGED_DIRS_PER_TAB counts calls).
pub(crate) const MAX_STAGED_DIRS_PER_TAB: usize = 64;
/// Checks the target is an enabled file input that takes this many files and answers the element.
const FILE_INPUT_BY_ID_FN: &str = include_str!("js/file_input_by_id.js");

/// The staging folders of a tab's upload calls, removed when the tab closes.
pub(crate) type TabUploads = std::collections::VecDeque<Vec<StagedUploadDir>>;

async fn stage(files: Vec<String>, roots: Vec<PathBuf>) -> Option<Vec<StagedUpload>> {
    tokio::task::spawn_blocking(move || {
        files
            .iter()
            .map(|file| stage_upload_file_path(file, &roots).ok())
            .collect::<Option<Vec<_>>>()
    })
    .await
    .ok()
    .flatten()
}

/// Serves upload.
pub(crate) async fn run(
    handle: &TabHandle,
    request: &Map<String, Value>,
    upload_roots: &[PathBuf],
) -> Value {
    let Some(target) = super::ops_input::parse_target(request.get("target")) else {
        return refused("params_not_allowed");
    };
    // Fail closed BEFORE staging if the target points at an OOPIF child frame session
    // (`ScreenTabTarget::Ref` carries `target.elementRef.frameId`).
    if let Some(frame_id) = request
        .get("target")
        .and_then(|t| {
            t.pointer("/elementRef/frameId")
                .or_else(|| t.get("frameId"))
        })
        .and_then(Value::as_str)
        && handle
            .with_tab(|t| t.frame_sessions.contains_key(frame_id))
            .unwrap_or(false)
    {
        return refused("unsupported_oopif_upload");
    }
    let files: Option<Vec<String>> = request
        .get("files")
        .and_then(Value::as_array)
        .filter(|files| (1..=MAX_UPLOAD_FILES).contains(&files.len()))
        .and_then(|files| {
            files
                .iter()
                .map(|f| f.as_str().map(str::to_owned))
                .collect()
        });
    let Some(files) = files else {
        return refused("params_not_allowed");
    };
    let file_count = files.len();
    // Any path that fails verification refuses the whole call; staged copies made so far go with it.
    let Some(staged) = stage(files, upload_roots.to_vec()).await else {
        return refused("params_not_allowed");
    };
    let node = match super::ops_input::resolve_node(handle, &target).await {
        Ok(node) => node,
        Err(refusal) => return refusal,
    };
    if tokio::time::Instant::now() >= handle.deadline {
        return refused("expired");
    }
    let Ok(context) = handle.world().await else {
        return refused("field_mismatch");
    };
    let checked = handle
        .cdp(
            "Runtime.callFunctionOn",
            json!({
                "functionDeclaration": FILE_INPUT_BY_ID_FN,
                "executionContextId": context,
                "arguments": [{"value": {"backendNodeId": node, "fileCount": file_count}}],
                "returnByValue": false,
            }),
        )
        .await;
    let Ok(checked) = checked else {
        return refused("field_mismatch");
    };
    let result = &checked["result"];
    if checked.get("exceptionDetails").is_some() {
        return refused("field_mismatch");
    }
    let object_id = match (result["subtype"].as_str(), result["objectId"].as_str()) {
        (Some("node"), Some(object_id)) => object_id.to_owned(),
        _ => {
            return refused(match result["value"].as_str() {
                Some("params_not_allowed") => "params_not_allowed",
                _ => "field_mismatch",
            });
        }
    };
    let paths: Vec<String> = staged
        .iter()
        .map(|s| s.path.to_string_lossy().into_owned())
        .collect();
    let set = handle
        .cdp_raw(
            "DOM.setFileInputFiles",
            json!({"files": paths, "objectId": object_id}),
            handle.deadline,
        )
        .await;
    let _ = handle
        .cdp("Runtime.releaseObject", json!({"objectId": object_id}))
        .await;
    if let Err(err) = set {
        if is_file_access_not_enabled(&err) {
            return refused("file_access_not_enabled");
        }
        return lost_channel();
    }
    // The browser reads the copies when the page asks for the files: keep them while the tab lives.
    handle.with_tab(|t| {
        t.uploads
            .push_back(staged.into_iter().map(|upload| upload.dir).collect());
        while t.uploads.len() > MAX_STAGED_DIRS_PER_TAB {
            t.uploads.pop_front();
        }
    });
    dispatched_ok(&handle.request_id, None)
}

/// Returns true when Chrome CDP refused `DOM.setFileInputFiles` because "Allow access to file URLs"
/// is disabled for the extension (`-32000 "Not allowed"`).
pub(crate) fn is_file_access_not_enabled(err: &CdpError) -> bool {
    match err {
        CdpError::Protocol { code, message } => {
            (*code == -32000 && message.to_ascii_lowercase().contains("not allowed"))
                || message.contains("file_access_not_enabled")
        }
        _ => false,
    }
}
