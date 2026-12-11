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
use crate::screen::upload_guard::{StagedUpload, StagedUploadDir, stage_upload_file_path};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

const MAX_UPLOAD_FILES: usize = 16;
/// How long we wait for `Page.fileChooserOpened` after clicking a non-input upload trigger.
const FILE_CHOOSER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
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

fn keep_staged(handle: &TabHandle, staged: Vec<StagedUpload>) {
    handle.with_tab(|t| {
        t.uploads
            .push_back(staged.into_iter().map(|upload| upload.dir).collect());
        while t.uploads.len() > MAX_STAGED_DIRS_PER_TAB {
            t.uploads.pop_front();
        }
    });
}

/// Deterministically intercepts `Page.fileChooserOpened` for non-`<input type="file">` triggers
/// (buttons, labels, dropzones, or closed-shadow triggers). Always disarms interception on exit.
async fn upload_via_file_chooser(
    handle: &TabHandle,
    target: &super::ops_input::Target,
    staged: Vec<StagedUpload>,
    file_count: usize,
) -> Value {
    let paths: Vec<String> = staged
        .iter()
        .map(|s| s.path.to_string_lossy().into_owned())
        .collect();
    let Some(changed) = handle.with_tab(|t| {
        t.pending_file_chooser = None;
        t.changed.clone()
    }) else {
        return refused("tab_closed");
    };
    if handle
        .cdp(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled": true}),
        )
        .await
        .is_err()
    {
        return refused("unavailable");
    }

    let outcome = async {
        super::ops_input::click_target_for_chooser(handle, target).await?;
        let wait_until = (tokio::time::Instant::now() + FILE_CHOOSER_TIMEOUT).min(handle.deadline);
        let ev = loop {
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let snapshot = handle.with_tab(|t| (t.pending_file_chooser.take(), t.dialog.is_some()));
            match snapshot {
                Some((Some(ev), _)) => break ev,
                Some((None, true)) => return Err(refused("field_mismatch")),
                None => return Err(refused("tab_closed")),
                Some((None, false)) => {}
            }
            if tokio::time::timeout_at(wait_until, notified).await.is_err() {
                return Err(refused("field_mismatch"));
            }
        };
        if ev.backend_node_id == 0 {
            return Err(refused("field_mismatch"));
        }
        if file_count > 1 && ev.mode != "selectMultiple" {
            return Err(refused("params_not_allowed"));
        }
        let target_session = ev.session_id.as_deref().unwrap_or(&handle.session_id);
        let delivered = handle
            .browser
            .conn
            .call(
                Some(target_session),
                "DOM.setFileInputFiles",
                json!({"backendNodeId": ev.backend_node_id, "files": paths}),
                handle.deadline,
            )
            .await;
        if delivered.is_err() {
            return Err(lost_channel());
        }
        keep_staged(handle, staged);
        Ok(dispatched_ok(&handle.request_id, None))
    }
    .await;

    // Always disarm file chooser interception with a short independent budget.
    let disarm_until = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    let _ = handle
        .browser
        .conn
        .call(
            Some(&handle.session_id),
            "Page.setInterceptFileChooserDialog",
            json!({"enabled": false}),
            disarm_until,
        )
        .await;
    handle.with_tab(|t| t.pending_file_chooser = None);

    match outcome {
        Ok(v) | Err(v) => v,
    }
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
    if node >= super::pierce::CLOSED_SHADOW_ID_OFFSET {
        return upload_via_file_chooser(handle, &target, staged, file_count).await;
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
        _ => match result["value"].as_str() {
            Some("not_file_input") => {
                return upload_via_file_chooser(handle, &target, staged, file_count).await;
            }
            Some("params_not_allowed") => return refused("params_not_allowed"),
            _ => return refused("field_mismatch"),
        },
    };
    let paths: Vec<String> = staged
        .iter()
        .map(|s| s.path.to_string_lossy().into_owned())
        .collect();
    let set = handle
        .cdp(
            "DOM.setFileInputFiles",
            json!({"files": paths, "objectId": object_id}),
        )
        .await;
    let _ = handle
        .cdp("Runtime.releaseObject", json!({"objectId": object_id}))
        .await;
    if set.is_err() {
        return lost_channel();
    }
    // The browser reads the copies when the page asks for the files: keep them while the tab lives.
    keep_staged(handle, staged);
    dispatched_ok(&handle.request_id, None)
}
