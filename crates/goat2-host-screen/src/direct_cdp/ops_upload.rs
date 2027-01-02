//! upload (the "upload" case of the retired Node helper's tabActions.ts with uploadSecurity.ts): attach
//! local files, or one directory, to a file input.
//!
//! The host already verified and staged every path ([crate::screen::upload_guard]) and passes the
//! staging roots as the upload roots; that staging ends with the call. The paths are verified again
//! here against those roots (defense in depth: authorized root, no `..`, no symlink below the root,
//! a regular file opened without following links) and copied into private staging that lives as
//! long as the tab, so the browser never opens a path the page or a workspace process could swap.
//!
//! Chrome refuses local paths to an extension without file access. The files then go to the input in
//! parts, through the isolated world (upload_parts.js).

use super::browser::Browser;
use super::outcome::{dispatched_ok, lost_channel, refused};
use super::scripts::FILE_INPUT_BY_ID_FN;
use super::tab::{
    Controller, OpError, TabEntry, TabHandle, TabLifecycleState, WORLD_NAME, call_while,
};
use super::transport::{CdpError, CdpTarget};
use crate::screen::upload_guard::{StagedUpload, StagedUploadDir, stage_upload_file_path};
use base64::Engine as _;
use serde_json::{Map, Value, json};
use std::fs::{File, Metadata};
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::Arc;

const MAX_UPLOAD_FILES: usize = 16;
/// How long we wait for `Page.fileChooserOpened` after clicking a non-input upload trigger.
const FILE_CHOOSER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const DISARM_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);
/// Upload calls whose staging is kept per tab; the oldest call's files go past this
/// (uploadSecurity.ts MAX_STAGED_DIRS_PER_TAB counts calls).
pub(crate) const MAX_STAGED_DIRS_PER_TAB: usize = 64;

/// Checks the input and holds one part of the files. The last part attaches them all.
pub(super) const UPLOAD_PARTS_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/upload_parts.js");
/// File bytes in one part. In base64 one stays below the size at which the Chrome bridge splits a message.
pub(super) const PART_BYTES: usize = 255 * 1024;
/// Most file bytes of one upload in parts: the page holds all of them in memory.
const MAX_PARTS_BYTES: u64 = 32 * 1024 * 1024;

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

/// A staged copy. A file is held open from the moment it was staged, so its parts are read from that very file.
pub(super) struct Staged {
    file: Option<(File, Metadata)>,
    upload: StagedUpload,
}

pub(super) async fn stage(files: Vec<String>, roots: Vec<PathBuf>) -> Option<Vec<Staged>> {
    let stage_one = move |file: &String| {
        let upload = stage_upload_file_path(file, &roots).ok()?;
        let file = if upload.is_directory {
            None
        } else {
            let file = File::open(&upload.path).ok()?;
            let metadata = file.metadata().ok()?;
            Some((file, metadata))
        };
        Some(Staged { file, upload })
    };
    tokio::task::spawn_blocking(move || files.iter().map(stage_one).collect())
        .await
        .ok()
        .flatten()
}

fn keep_staged(handle: &TabHandle, staged: Vec<Staged>) {
    handle.with_tab(|t| {
        t.uploads
            .push_back(staged.into_iter().map(|one| one.upload.dir).collect());
        while t.uploads.len() > MAX_STAGED_DIRS_PER_TAB {
            t.uploads.pop_front();
        }
    });
}

/// Puts the staged files on a file input. `input` names it by objectId in the isolated world, or by backendNodeId in
/// `frame` (None: the handle's own). `is_current` tells whether that id still belongs to the document it came from.
async fn deliver(
    handle: &TabHandle,
    input: Value,
    frame: Option<&str>,
    staged: Vec<Staged>,
    is_current: impl Fn() -> bool,
) -> Value {
    let paths = staged.iter().map(|one| one.upload.path.to_string_lossy());
    let mut params = input.clone();
    params["files"] = paths.collect();
    let set = handle
        .cdp_raw("DOM.setFileInputFiles", params, handle.deadline)
        .await;
    match set {
        Ok(_) => {
            // The browser reads the copies when the page asks for the files: keep them while the tab lives.
            keep_staged(handle, staged);
            dispatched_ok(&handle.request_id, None)
        }
        Err(err) if is_file_access_not_enabled(&err) => {
            deliver_in_parts(handle, input, frame, staged, is_current).await
        }
        // The files may be attached.
        Err(_) => lost_channel(),
    }
}

/// Reads the staged files, by name. None when one is not what was staged.
fn read_staged(staged: Vec<Staged>) -> Option<Vec<(String, Vec<u8>)>> {
    let read = |one: Staged| {
        let (file, was) = one.file?;
        let mut bytes = Vec::new();
        (&file).take(was.len() + 1).read_to_end(&mut bytes).ok()?;
        let now = file.metadata().ok()?;
        let is_same = bytes.len() as u64 == was.len()
            && now.len() == was.len()
            && now.modified().ok() == was.modified().ok();
        let name = one.upload.path.file_name()?.to_string_lossy().into_owned();
        is_same.then_some((name, bytes))
    };
    staged.into_iter().map(read).collect()
}

/// The upload after Chrome refused the paths, which attached nothing. A refusal here attached nothing either.
pub(super) async fn deliver_in_parts(
    handle: &TabHandle,
    input: Value,
    frame: Option<&str>,
    staged: Vec<Staged>,
    is_current: impl Fn() -> bool,
) -> Value {
    // A page script cannot give files their place in a folder.
    let sizes = staged.iter().map(|one| Some(one.file.as_ref()?.1.len()));
    let total: Option<u64> = sizes.sum();
    if total.is_none_or(|total| total > MAX_PARTS_BYTES) {
        return refused("file_access_not_enabled");
    }
    let read = tokio::task::spawn_blocking(move || read_staged(staged)).await;
    let Some(files) = read.ok().flatten() else {
        return refused("params_not_allowed");
    };
    let node = input["backendNodeId"].as_u64();
    let object = match (input["objectId"].as_str(), node) {
        (Some(object), _) => object.to_owned(),
        (None, Some(node)) => match resolve_in_world(handle, node, frame).await {
            Ok(Some(object)) => object,
            _ => return refused("field_mismatch"),
        },
        _ => return refused("field_mismatch"),
    };
    let outcome = if is_current() {
        send_parts(handle, &object, &files).await
    } else {
        refused("field_mismatch")
    };
    if node.is_some() {
        let object = json!({"objectId": object});
        let _ = handle.cdp("Runtime.releaseObject", object).await;
    }
    outcome
}

/// The node as an object of the isolated world of its frame.
async fn resolve_in_world(
    handle: &TabHandle,
    node: u64,
    frame: Option<&str>,
) -> Result<Option<String>, OpError> {
    let context = match frame {
        None => json!(handle.world().await?),
        Some(frame) => {
            let world =
                json!({"frameId": frame, "worldName": WORLD_NAME, "grantUniveralAccess": false});
            handle.cdp("Page.createIsolatedWorld", world).await?["executionContextId"].take()
        }
    };
    let node = json!({"backendNodeId": node, "executionContextId": context});
    let resolved = handle.cdp("DOM.resolveNode", node).await?;
    Ok(resolved["object"]["objectId"].as_str().map(str::to_owned))
}

async fn send_parts(handle: &TabHandle, object: &str, files: &[(String, Vec<u8>)]) -> Value {
    let upload_id = uuid::Uuid::new_v4().simple().to_string();
    let total: usize = files
        .iter()
        .map(|(_, bytes)| bytes.len().div_ceil(PART_BYTES).max(1))
        .sum();
    let mut seq = 0;
    for (name, bytes) in files {
        let mut chunks: Vec<&[u8]> = bytes.chunks(PART_BYTES).collect();
        if chunks.is_empty() {
            chunks.push(&[]);
        }
        for (index, chunk) in chunks.into_iter().enumerate() {
            let mut part = json!({
                "uploadId": upload_id,
                "seq": seq,
                "total": total,
                "chunkBase64": base64::engine::general_purpose::STANDARD.encode(chunk),
            });
            if index == 0 {
                part["fileName"] = json!(name);
                part["mimeType"] = json!(mime_for_name(name));
            }
            seq += 1;
            if let Err(outcome) = send_part(handle, object, part, seq == total).await {
                return outcome;
            }
        }
    }
    dispatched_ok(&handle.request_id, None)
}

/// Why the agent may not send the tab another part.
fn blocked_by(tab: Option<&TabEntry>) -> Option<&'static str> {
    let Some(tab) = tab else {
        return Some("tab_closed");
    };
    match tab.lifecycle_state {
        TabLifecycleState::Closed => Some("tab_closed"),
        TabLifecycleState::DevtoolsOpen => Some("devtools_open"),
        TabLifecycleState::UserInControl { .. } => Some("user_in_control"),
        _ if tab.live.active || tab.controller == Controller::Human => Some("user_in_control"),
        _ => tab.dialog.as_ref().map(|_| "unavailable"),
    }
}

/// Answers once something blocks the agent's next part.
async fn blocked(handle: &TabHandle) -> &'static str {
    loop {
        let Some(changed) = handle.with_tab(|t| t.changed.clone()) else {
            return "tab_closed";
        };
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if let Some(reason) = handle
            .with_tab(|t| blocked_by(Some(t)))
            .unwrap_or(Some("tab_closed"))
        {
            return reason;
        }
        notified.await;
    }
}

/// Sends one part, unless a person took the tab or a dialog is open. Err is the outcome of the upload.
async fn send_part(
    handle: &TabHandle,
    object: &str,
    part: Value,
    is_last: bool,
) -> Result<(), Value> {
    let target = handle.target();
    let params = json!({
        "objectId": object,
        "functionDeclaration": UPLOAD_PARTS_FN,
        "arguments": [{"value": part}],
        "returnByValue": true,
    });
    let browser = &handle.browser;
    let call = browser
        .transport
        .call(&target, "Runtime.callFunctionOn", params, handle.deadline);
    let mut reason = None;
    let mut sent = false;
    let call = call_while(browser, call, |state| {
        // Once the last part is out the files may be attached: only its answer tells.
        if !(is_last && sent) {
            reason = blocked_by(state.tabs.get(&handle.tab_id));
        }
        sent = true;
        reason.is_none()
    });
    let answer = tokio::select! {
        answer = call => answer.ok_or("unavailable"),
        reason = blocked(handle), if !is_last => Err(reason),
    };
    let answer = match answer {
        Ok(answer) => answer,
        Err(stopped) => return Err(refused(reason.unwrap_or(stopped))),
    };
    match answer {
        Ok(answer) => match answer["result"]["value"].as_str() {
            Some("held") if !is_last => Ok(()),
            Some("attached") if is_last => Ok(()),
            Some("field_mismatch" | "out_of_order") => Err(refused("field_mismatch")),
            _ if is_last => Err(lost_channel()),
            _ => Err(refused("field_mismatch")),
        },
        // The extension checks the page before it sends anything. File access gets an upload past a password field
        // somewhere on the page, so Chrome's own refusal of the paths stands. Nothing gets one past a payment page.
        Err(CdpError::Protocol { message, .. }) if message.starts_with("sensitive_surface:") => {
            Err(refused(if message.contains("secret fields") {
                "file_access_not_enabled"
            } else {
                "unavailable"
            }))
        }
        Err(_) if is_last => Err(lost_channel()),
        Err(err) => {
            let blocked = handle.with_tab(|t| blocked_by(Some(t))).flatten();
            Err(refused(blocked.unwrap_or(match err {
                CdpError::Timeout => "expired",
                // The extension knows of a takeover before it tells the host.
                CdpError::Protocol { message, .. } if message.starts_with("user_in_control:") => {
                    "user_in_control"
                }
                _ => "unavailable",
            })))
        }
    }
}

/// The type the page sees on a file sent in parts. Chrome names it itself for a file it reads from a path.
fn mime_for_name(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    match extension.unwrap_or("").to_ascii_lowercase().as_str() {
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "htm" | "html" => "text/html",
        "md" => "text/markdown",
        "json" => "application/json",
        "xml" => "text/xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "ppt" => "application/vnd.ms-powerpoint",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/x-m4a",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => goat2_engine_api::tool_media::image_mime_for_name(name).unwrap_or(""),
    }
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
    pinned: super::ops_input::Pinned<'_>,
    staged: Vec<Staged>,
    directory: bool,
) -> Value {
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
        let session = handle
            .frame
            .as_ref()
            .map_or(&handle.session_id, |scope| &scope.session_id);
        handle
            .with_tab(|t| {
                t.pending_file_chooser = Some(super::tab::PendingFileChooser {
                    accepting: false,
                    session_id: session.clone(),
                    frame_id: expected_frame.clone(),
                    selection: None,
                });
            })
            .ok_or_else(|| refused("tab_closed"))?;
        super::ops_input::click_target_for_chooser(handle, &trigger, pinned).await?;
        // Once the click has been dispatched to the page, any subsequent failure is post-effect
        // and must settle as unknown/lost_channel rather than claiming nothingSent: true.
        let wait_until = (tokio::time::Instant::now() + FILE_CHOOSER_TIMEOUT).min(handle.deadline);
        let (node, mode) = loop {
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let snapshot = handle.with_tab(|t| {
                let pending = t.pending_file_chooser.as_mut()?;
                t.dialog.is_none().then(|| pending.selection.take())
            });
            match snapshot.flatten() {
                Some(Some(selection)) => break selection,
                None => return Err(lost_channel()),
                Some(None) => {}
            }
            if tokio::time::timeout_at(wait_until, notified).await.is_err() {
                return Err(lost_channel());
            }
        };
        if node == 0 || document_of(&handle.browser, &expected_frame) != document {
            return Err(lost_channel());
        }
        if staged.len() > 1 && mode != "selectMultiple" {
            return Err(lost_channel());
        }
        // The event does not say whether the input takes a directory.
        let opened = super::pierce::describe_closed_shadow_node(handle, node).await;
        if !opened.is_ok_and(|input| input.webkitdirectory == directory)
            || document_of(&handle.browser, &expected_frame) != document
        {
            return Err(lost_channel());
        }
        let input = json!({"backendNodeId": node});
        let is_current = || document_of(&handle.browser, &expected_frame) == document;
        let delivered = deliver(handle, input, Some(&expected_frame), staged, is_current).await;
        // The click went out, so only Chrome's refusal still says that nothing was attached.
        let is_named = delivered["reason"] == "file_access_not_enabled";
        if delivered["kind"] == "refused" && !is_named {
            return Err(lost_channel());
        }
        Ok(delivered)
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
    let directory = staged.iter().any(|one| one.upload.is_directory);
    if directory && file_count != 1 {
        return refused("params_not_allowed");
    }
    let node = match super::ops_input::resolve_node(handle, &target).await {
        Ok(node) => node,
        Err(refusal) => return refusal,
    };
    let pinned = target.pinned();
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
        // A new document empties the set.
        let is_admitted =
            || handle.with_tab(|t| t.pierced_closed_nodes.contains(&raw_bid)) == Some(true);
        if raw_bid == 0 || !is_admitted() {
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
            let input = json!({"backendNodeId": raw_bid});
            return deliver(handle, input, None, staged, is_admitted).await;
        }
        return upload_via_file_chooser(handle, node, pinned, staged, directory).await;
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
                return upload_via_file_chooser(handle, node, pinned, staged, directory).await;
            }
            Some("params_not_allowed") => return refused("params_not_allowed"),
            _ => return refused("field_mismatch"),
        },
    };
    let input = json!({"objectId": object_id});
    // The object lives and dies with its document.
    let outcome = deliver(handle, input.clone(), None, staged, || true).await;
    let _ = handle.cdp("Runtime.releaseObject", input).await;
    outcome
}

/// Returns true when Chrome CDP refused `DOM.setFileInputFiles` because "Allow access to file URLs"
/// is disabled for the extension (`-32000 "Not allowed"`).
pub(crate) fn is_file_access_not_enabled(err: &CdpError) -> bool {
    match err {
        CdpError::Protocol { code, message } => {
            *code == -32000
                && (message.eq_ignore_ascii_case("not allowed")
                    || message.starts_with("file_access_not_enabled:"))
        }
        _ => false,
    }
}
