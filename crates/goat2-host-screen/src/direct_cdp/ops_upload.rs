//! upload (the "upload" case of the retired Node helper's tabActions.ts with uploadSecurity.ts): attach
//! local files, or one directory, to a file input.
//!
//! The host already verified and staged every path ([crate::screen::upload_guard]) and passes the
//! staging roots as the upload roots; that staging ends with the call. The paths are verified again
//! here against those roots (defense in depth: authorized root, no `..`, no symlink below the root,
//! a regular file opened without following links) and copied into private staging that lives as
//! long as the tab, so the browser never opens a path the page or a workspace process could swap.

use super::browser::Browser;
use super::outcome::{dispatched_ok, lost_channel, refused};
use super::tab::TabHandle;
use super::transport::{CdpError, CdpTarget};
use crate::screen::upload_guard::{StagedUpload, StagedUploadDir, stage_upload_file_path};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const MAX_UPLOAD_FILES: usize = 16;
/// How long we wait for `Page.fileChooserOpened` after clicking a non-input upload trigger.
const FILE_CHOOSER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const DISARM_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);
/// Upload calls whose staging is kept per tab; the oldest call's files go past this
/// (uploadSecurity.ts MAX_STAGED_DIRS_PER_TAB counts calls).
pub(crate) const MAX_STAGED_DIRS_PER_TAB: usize = 64;
/// Checks the target is an enabled file input that takes this many files and answers the element.
const FILE_INPUT_BY_ID_FN: &str = include_str!("js/file_input_by_id.js");

/// The staging folders of a tab's upload calls, removed when the tab closes.
pub(crate) type TabUploads = std::collections::VecDeque<Vec<StagedUploadDir>>;

/// Ensures `Page.setInterceptFileChooserDialog({ enabled: false })` runs even if the async op is
/// cancelled/dropped mid-flight.
struct FileChooserDisarmGuard {
    browser: Arc<Browser>,
    /// The tab's session, and the child frame's when the trigger is in one.
    targets: Vec<CdpTarget>,
    tab_id: String,
    armed: bool,
}

impl FileChooserDisarmGuard {
    /// Takes the targets before they are armed, so a call cancelled in between still disarms them.
    fn new(handle: &TabHandle, targets: Vec<CdpTarget>) -> Self {
        Self {
            browser: handle.browser.clone(),
            targets,
            tab_id: handle.tab_id.clone(),
            armed: true,
        }
    }

    async fn set_intercept(
        browser: &Browser,
        targets: &[CdpTarget],
        enabled: bool,
        until: tokio::time::Instant,
    ) -> Result<(), CdpError> {
        let calls = targets.iter().map(|target| {
            browser.transport.call(
                target,
                "Page.setInterceptFileChooserDialog",
                json!({"enabled": enabled}),
                until,
            )
        });
        let answers = futures_util::future::join_all(calls).await;
        answers
            .into_iter()
            .try_for_each(|answer| answer.map(|_| ()))
    }

    async fn disarm(&mut self) {
        if !self.armed {
            return;
        }
        let until = tokio::time::Instant::now() + DISARM_BUDGET;
        let _ = Self::set_intercept(&self.browser, &self.targets, false, until).await;
        self.armed = false;
        self.browser
            .with_tab(&self.tab_id, |t| t.pending_file_chooser = None);
    }
}

impl Drop for FileChooserDisarmGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let browser = self.browser.clone();
        let targets = std::mem::take(&mut self.targets);
        browser.with_tab(&self.tab_id, |t| t.pending_file_chooser = None);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let until = tokio::time::Instant::now() + DISARM_BUDGET;
                let _ = Self::set_intercept(&browser, &targets, false, until).await;
            });
        }
    }
}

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

/// The <iframe> element around a trigger, null for one of the document itself, "gone" for a removed one.
const FRAME_OF_TRIGGER_FN: &str = "(function(id) { var reg = globalThis.__goat2_isolated_reg__; var ref = reg && reg.idToEl instanceof Map ? reg.idToEl.get(id) : null; var el = ref && typeof WeakRef === 'function' && ref instanceof WeakRef ? ref.deref() : ref; var win = el && el.isConnected && el.ownerDocument ? el.ownerDocument.defaultView : null; if (!win) return 'gone'; return win === window ? null : win.frameElement; })";

/// The document a frame shows, as the browser last reported it.
fn document_of(browser: &Browser, frame: &str) -> Option<String> {
    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let loader = state.frames.loader.get(frame);
    loader.map(|(_, document)| document.clone())
}

/// The browser's id of the frame a trigger is in: the frame the handle answers for, or a same-origin one inside it.
async fn trigger_frame(handle: &TabHandle, node: u64, own: String) -> Option<String> {
    // Closed shadow roots are only handed out of the page's own document.
    if node >= super::pierce::CLOSED_SHADOW_ID_OFFSET {
        return Some(own);
    }
    let context = handle.world().await.ok()?;
    let found = handle
        .cdp(
            "Runtime.callFunctionOn",
            json!({
                "functionDeclaration": FRAME_OF_TRIGGER_FN,
                "executionContextId": context,
                "arguments": [{"value": node}],
                "returnByValue": false,
            }),
        )
        .await
        .ok()?;
    match found["result"]["subtype"].as_str() {
        Some("null") => Some(own),
        Some("node") => {
            let object = json!({"objectId": found["result"]["objectId"]});
            let owner = handle.cdp("DOM.describeNode", object.clone()).await;
            let _ = handle.cdp("Runtime.releaseObject", object).await;
            Some(owner.ok()?["node"]["frameId"].as_str()?.to_owned())
        }
        _ => None,
    }
}

/// Deterministically intercepts `Page.fileChooserOpened` for non-`<input type="file">` triggers
/// (buttons, labels, dropzones, or closed-shadow triggers), in the page or in the child frame the
/// handle is scoped to. Confines the files to the trigger's own frame and a non-sensitive origin,
/// always disarms interception (including on future cancellation), and returns
/// `unknown/lost_channel` for any failure once the trigger click has started.
async fn upload_via_file_chooser(
    handle: &TabHandle,
    trigger: u64,
    staged: Vec<StagedUpload>,
    file_count: usize,
    directory: bool,
) -> Value {
    let paths: Vec<String> = staged
        .iter()
        .map(|s| s.path.to_string_lossy().into_owned())
        .collect();
    let Some((changed, main_frame_id, tab_url)) = handle.with_tab(|t| {
        t.pending_file_chooser = None;
        (t.changed.clone(), t.main_frame_id.clone(), t.url.clone())
    }) else {
        return refused("tab_closed");
    };
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    if super::pierce::is_sensitive_origin(&tab_url, &blocked_hosts) {
        return refused("redaction_refused");
    }
    // The frame's own session reports its choosers; a frame in the page's process shares the tab's.
    let tab = TabHandle {
        frame: None,
        ..handle.clone()
    };
    let own_frame = handle
        .frame
        .as_ref()
        .map_or(main_frame_id, |scope| scope.frame_id.clone());
    let Some(expected_frame) = trigger_frame(handle, trigger, own_frame).await else {
        return refused("field_mismatch");
    };
    let document = document_of(&handle.browser, &expected_frame);
    let mut targets = vec![tab.target()];
    if handle.target() != targets[0] {
        targets.push(handle.target());
    }
    let mut guard = FileChooserDisarmGuard::new(handle, targets.clone());
    let armed =
        FileChooserDisarmGuard::set_intercept(&handle.browser, &targets, true, handle.deadline);
    if armed.await.is_err() {
        guard.disarm().await;
        return refused("unavailable");
    }

    // The element as this handle knows it: a child frame's ref was localized by the caller.
    let trigger = super::ops_input::Target::Ref(trigger);
    let outcome = async {
        super::ops_input::click_target_for_chooser(handle, &trigger).await?;
        // Once the click has been dispatched to the page, any subsequent failure is post-effect
        // and must settle as unknown/lost_channel rather than claiming nothingSent: true.
        let wait_until = (tokio::time::Instant::now() + FILE_CHOOSER_TIMEOUT).min(handle.deadline);
        let (ev, on) = loop {
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let snapshot = handle.with_tab(|t| (t.pending_file_chooser.take(), t.dialog.is_some()));
            match snapshot {
                Some((Some(ev), _)) => {
                    // Reject a chooser of any session or frame but the trigger's own. Its node id
                    // counts on the session that reported it.
                    let session = ev.session_id.as_deref();
                    let own = handle.frame.as_ref().map(|scope| scope.session_id.as_str());
                    let on = if own.is_some() && session == own {
                        handle
                    } else if session == Some(handle.session_id.as_str()) {
                        &tab
                    } else {
                        return Err(lost_channel());
                    };
                    // Another document that loaded into the frame meanwhile has the same frame id.
                    if ev.frame_id != expected_frame
                        || document_of(&handle.browser, &expected_frame) != document
                    {
                        return Err(lost_channel());
                    }
                    break (ev, on);
                }
                Some((None, true)) => return Err(lost_channel()),
                None => return Err(lost_channel()),
                Some((None, false)) => {}
            }
            if tokio::time::timeout_at(wait_until, notified).await.is_err() {
                return Err(lost_channel());
            }
        };
        if ev.backend_node_id == 0 {
            return Err(lost_channel());
        }
        if file_count > 1 && ev.mode != "selectMultiple" {
            return Err(lost_channel());
        }
        // The event does not say whether the input takes a directory.
        let opened = super::pierce::describe_closed_shadow_node(on, ev.backend_node_id).await;
        if !opened.is_ok_and(|input| input.webkitdirectory == directory) {
            return Err(lost_channel());
        }
        let delivered = on
            .cdp_raw(
                "DOM.setFileInputFiles",
                json!({"backendNodeId": ev.backend_node_id, "files": paths}),
                handle.deadline,
            )
            .await;
        if let Err(err) = delivered {
            return Err(delivery_failure(&err));
        }
        keep_staged(handle, staged);
        Ok(dispatched_ok(&handle.request_id, None))
    }
    .await;

    guard.disarm().await;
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
    // Fail closed BEFORE staging if the target points into an OOPIF child frame (`ScreenTabTarget::Ref`
    // carries `target.elementRef.frameId`) whose elements were not handed out by an observation. The
    // Chrome extension forwards no upload to a child frame at all.
    let names_child_frame = request
        .get("target")
        .and_then(|t| {
            t.pointer("/elementRef/frameId")
                .or_else(|| t.get("frameId"))
        })
        .and_then(Value::as_str)
        .is_some_and(|frame_id| super::oopif::is_child_frame(handle, frame_id));
    let is_child_element =
        matches!(target, super::ops_input::Target::Ref(id) if id >= super::oopif::OOPIF_ID_OFFSET);
    if (names_child_frame && !is_child_element)
        || (is_child_element && handle.external_tab_id.is_some())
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
    // One directory goes to a webkitdirectory input alone.
    let directory = staged.iter().any(|upload| upload.is_directory);
    if directory && file_count != 1 {
        return refused("params_not_allowed");
    }
    let node = match super::ops_input::resolve_node(handle, &target).await {
        Ok(node) => node,
        Err(refusal) => return refusal,
    };
    let (on, node) = match super::oopif::localize(handle, node).await {
        Ok(found) => found,
        Err(refusal) => return refusal,
    };
    let handle = &on;
    if handle.frame.is_some() && handle.external_tab_id.is_some() {
        return refused("unsupported_oopif_upload");
    }
    if tokio::time::Instant::now() >= handle.deadline {
        return refused("expired");
    }
    if let Some(raw_bid) = node.checked_sub(super::pierce::CLOSED_SHADOW_ID_OFFSET) {
        let admitted = raw_bid > 0
            && handle.with_tab(|t| t.pierced_closed_nodes.contains(&raw_bid)) == Some(true);
        if !admitted {
            return refused("field_mismatch");
        }
        let Ok(meta) = super::pierce::describe_closed_shadow_node(handle, raw_bid).await else {
            return refused("field_mismatch");
        };
        if meta.disabled || meta.tag_name == "TEXTAREA" || meta.tag_name == "SELECT" {
            return refused("field_mismatch");
        }
        if meta.tag_name == "INPUT"
            && meta.input_type != "file"
            && meta.input_type != "button"
            && meta.input_type != "image"
        {
            return refused("field_mismatch");
        }
        if meta.tag_name == "INPUT" && meta.input_type == "file" {
            if meta.webkitdirectory != directory || (file_count > 1 && !meta.multiple) {
                return refused("params_not_allowed");
            }
            let paths: Vec<String> = staged
                .iter()
                .map(|s| s.path.to_string_lossy().into_owned())
                .collect();
            let delivered = handle
                .cdp_raw(
                    "DOM.setFileInputFiles",
                    json!({"backendNodeId": raw_bid, "files": paths}),
                    handle.deadline,
                )
                .await;
            if let Err(err) = delivered {
                return delivery_failure(&err);
            }
            keep_staged(handle, staged);
            return dispatched_ok(&handle.request_id, None);
        }
        return upload_via_file_chooser(handle, node, staged, file_count, directory).await;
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
                "arguments": [{"value": {"backendNodeId": node, "fileCount": file_count, "directory": directory}}],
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
                return upload_via_file_chooser(handle, node, staged, file_count, directory).await;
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
        return delivery_failure(&err);
    }
    // The browser reads the copies when the page asks for the files: keep them while the tab lives.
    keep_staged(handle, staged);
    dispatched_ok(&handle.request_id, None)
}

/// The outcome of a DOM.setFileInputFiles that failed: Chrome's file access refusal attached nothing and
/// names what the person must turn on; after any other failure the files may be attached.
fn delivery_failure(err: &CdpError) -> Value {
    if is_file_access_not_enabled(err) {
        refused("file_access_not_enabled")
    } else {
        lost_channel()
    }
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
