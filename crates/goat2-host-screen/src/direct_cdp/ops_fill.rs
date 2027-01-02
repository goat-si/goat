//! fill_secret, fill_login and fill_card: typing a saved credential into the page, and what stays shut
//! after it.
//!
//! The host chose the credential for an origin. The fill runs in the isolated world, where one script
//! proves that the field's own document has that origin and then types (js/fill_fields.js), so no
//! navigation fits in between. As on the desktop (AutomationSecretFence.ts):
//! - a page where the agent ran a script, or another of the thread's pages on the field's origin, gets
//!   no fill until that document is gone;
//! - the same for a tab with a route, which could test an address for the secret, and until the tab
//!   closes for one whose route answered with the agent's own content, which can be a script;
//! - a page that may hold a secret answers no script, picture or record and takes no route until it
//!   shows a new document;
//! - every value typed stays masked in all the thread's tabs.

use super::browser::Browser;
use super::ops_input::{Target, parse_target};
use super::outcome::{dispatched_ok, lost_channel, refused};
use super::scripts::{FILL_FIELDS_FN, FILLED_INPUT_WATCHER_FN};
use super::tab::{OpError, TabHandle};
use crate::screen::auth_diagnostics::{
    LocatorError, SubmissionDiagnostics, SubmissionDiagnosticsBuilder, SubmissionMode,
    SubmissionPhase, SubmissionRejectionReason, classify_request_origin_rejection,
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};
use tokio::time::timeout_at;
use zeroize::{Zeroize, ZeroizeOnDrop};

#[path = "ops_fill_gateways.rs"]
mod gateways;

/// Refuses a frame inside a page of another site, and answers the origins around it.
const FRAME_PROOF_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/fill_frame_proof.js");
/// The proof, the 60s filled-input WeakSet watcher, and the typing in one isolated-world call,
/// so no other document fits in between and filled secret fields stay masked across reveals.
static PROVEN_FILL_FN: LazyLock<String> = LazyLock::new(|| {
    format!(
        "function (args, target) {{ {FILLED_INPUT_WATCHER_FN}; return {FRAME_PROOF_FN}(args) || {FILL_FIELDS_FN}(args, target); }}"
    )
});

/// Distinct values remembered per thread; a fill past it is refused, as its value could not be masked.
const MAX_FILLED_SECRETS: usize = 256;
/// Threads without an open tab whose filled values stay masked, should they open one again.
const MAX_IDLE_THREADS: usize = 64;

/// The document a tab shows: its loader, and its place in the tab's history (a page that comes back
/// from the back/forward cache, or is reloaded, keeps that place).
#[derive(Clone, Default)]
struct DocIdentity {
    loader: Option<String>,
    entry: Option<i64>,
}

/// The documents of one tab a rule holds for.
#[derive(Clone, Default)]
struct Documents {
    /// The document could not be told apart from others: the rule holds until the tab closes.
    any: bool,
    loaders: HashSet<String>,
    entries: HashSet<i64>,
}

impl Documents {
    fn add(&mut self, doc: &DocIdentity) {
        match (&doc.loader, doc.entry) {
            (Some(loader), Some(entry)) => {
                self.loaders.insert(loader.clone());
                self.entries.insert(entry);
            }
            _ => self.any = true,
        }
    }

    /// Whether the rule holds for `doc`. A document known by one of its two marks teaches the other.
    fn hold(&mut self, doc: &DocIdentity) -> bool {
        let (Some(loader), Some(entry)) = (&doc.loader, doc.entry) else {
            return true;
        };
        if self.any {
            return true;
        }
        let known = self.loaders.contains(loader) || self.entries.contains(&entry);
        if known {
            self.add(doc);
        }
        known
    }
}

#[derive(Default)]
struct ThreadFills {
    secrets: Vec<String>,
    /// Tab -> the documents that may hold a filled secret, and the origins the secrets were for.
    filled: HashMap<String, (Documents, HashSet<String>)>,
    /// Tab -> origin -> the documents the agent ran a script in, or could reach from one it did.
    scripted: HashMap<String, HashMap<String, Documents>>,
    /// Tabs where a route may have answered with content of the agent's.
    served: HashSet<String>,
    /// Held shared by scripts and alone by a fill, so none runs while a secret is being typed.
    gate: Arc<RwLock<()>>,
    /// When the thread last filled a secret.
    filled_at: Option<tokio::time::Instant>,
}

impl Drop for ThreadFills {
    fn drop(&mut self) {
        self.secrets.zeroize();
    }
}

impl ZeroizeOnDrop for ThreadFills {}

/// What fills left behind, per thread (no Debug: it would print secrets).
#[derive(Default)]
pub(crate) struct FillMemory(Mutex<HashMap<String, ThreadFills>>);

impl FillMemory {
    fn with<T>(&self, thread: &str, f: impl FnOnce(&mut ThreadFills) -> T) -> T {
        let mut threads = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(threads.entry(thread.to_owned()).or_default())
    }

    /// Forgets threads without an open tab: at once when they filled nothing, else the longest ago
    /// past MAX_IDLE_THREADS.
    fn trim(&self, open: &HashSet<String>) {
        let mut threads = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let idle = |thread: &String, fills: &ThreadFills| {
            !open.contains(thread) && Arc::strong_count(&fills.gate) == 1
        };
        threads.retain(|thread, fills| !fills.secrets.is_empty() || !idle(thread, fills));
        let mut ended: Vec<_> = threads
            .iter()
            .filter(|(thread, fills)| idle(thread, fills))
            .map(|(thread, fills)| (fills.filled_at, thread.clone()))
            .collect();
        ended.sort();
        for (_, thread) in ended.iter().rev().skip(MAX_IDLE_THREADS) {
            threads.remove(thread);
        }
    }

    /// Forgets the routes that served a test page, as if a real server had.
    #[cfg(test)]
    pub(crate) fn forget_served(&self, thread: &str) {
        self.with(thread, |fills| fills.served.clear());
    }

    /// Every value filled in the thread.
    pub(crate) fn secrets(&self, thread: &str) -> Vec<String> {
        let threads = self.0.lock().unwrap_or_else(|e| e.into_inner());
        threads
            .get(thread)
            .map(|fills| fills.secrets.clone())
            .unwrap_or_default()
    }
}

fn thread_of(handle: &TabHandle) -> Option<String> {
    handle.with_tab(|t| t.thread_key.clone())
}

fn origin_of(url: &str) -> Option<String> {
    let origin = url::Url::parse(url).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// The document tab `tab_id` shows now; None when the tab is gone.
async fn document_of(handle: &TabHandle, tab_id: &str) -> Option<DocIdentity> {
    let tab = TabHandle {
        tab_id: tab_id.to_owned(),
        frame: None,
        ..handle.clone()
    };
    let history = tab.cdp("Page.getNavigationHistory", json!({})).await.ok();
    let entry = history.and_then(|h| {
        let index = usize::try_from(h["currentIndex"].as_u64()?).ok()?;
        h["entries"].get(index)?["id"].as_i64()
    });
    let loader = tab.with_tab(|t| t.loader_id.clone())?;
    Some(DocIdentity { loader, entry })
}

/// Forgets threads that ended.
fn trim(browser: &Browser) {
    let open = {
        let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        state.tabs.values().map(|t| t.thread_key.clone()).collect()
    };
    browser.fills.trim(&open);
}

/// Forgets tabs that closed.
fn prune(browser: &Browser, fills: &mut ThreadFills) {
    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    fills.filled.retain(|tab, _| state.tabs.contains_key(tab));
    fills.scripted.retain(|tab, _| state.tabs.contains_key(tab));
    fills.served.retain(|tab| state.tabs.contains_key(tab));
}

/// Whether a filled secret may be readable from this tab: it was filled here, or into a page of the
/// origin this tab shows.
async fn is_fenced(handle: &TabHandle, thread: &str) -> bool {
    let memory = &handle.browser.fills;
    let origin = handle.with_tab(|t| origin_of(&t.url)).flatten();
    let candidates: Vec<String> = memory.with(thread, |fills| {
        prune(&handle.browser, fills);
        let reaches = |tab: &String, origins: &HashSet<String>| {
            *tab == handle.tab_id || origin.as_ref().is_some_and(|o| origins.contains(o))
        };
        let filled = fills.filled.iter();
        filled
            .filter(|(tab, (_, origins))| reaches(tab, origins))
            .map(|(tab, _)| tab.clone())
            .collect()
    });
    for tab in candidates {
        let Some(doc) = document_of(handle, &tab).await else {
            continue;
        };
        let held = memory.with(thread, |fills| {
            let found = fills.filled.get_mut(&tab);
            found.is_some_and(|(documents, _)| documents.hold(&doc))
        });
        if held {
            return true;
        }
    }
    false
}

/// Whether the agent ran a script that could still watch a field of `origin` on this tab: in the
/// page itself, or in another of the thread's pages on that origin.
async fn is_scripted(handle: &TabHandle, thread: &str, origin: &str) -> bool {
    let memory = &handle.browser.fills;
    let candidates: Vec<(String, String)> = memory.with(thread, |fills| {
        prune(&handle.browser, fills);
        let all = fills.scripted.iter();
        all.flat_map(|(tab, origins)| origins.keys().map(move |o| (tab.clone(), o.clone())))
            .filter(|(tab, on)| *tab == handle.tab_id || on == origin)
            .collect()
    });
    for (tab, on) in candidates {
        let Some(doc) = document_of(handle, &tab).await else {
            continue;
        };
        let held = memory.with(thread, |fills| {
            let origins = fills.scripted.get_mut(&tab);
            let documents = origins.and_then(|origins| origins.get_mut(&on));
            documents.is_some_and(|documents| documents.hold(&doc))
        });
        if held {
            return true;
        }
    }
    false
}

/// Whether the agent's routes answer, or answered with its own content, requests of this tab or of
/// another of the thread's pages on `origin`.
fn is_routed(handle: &TabHandle, thread: &str, origin: &str) -> bool {
    let served = handle.browser.fills.with(thread, |fills| {
        prune(&handle.browser, fills);
        fills.served.clone()
    });
    let state = handle
        .browser
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state.tabs.iter().any(|(id, tab)| {
        let reaches = *id == handle.tab_id
            || (tab.thread_key == thread && origin_of(&tab.url).as_deref() == Some(origin));
        reaches && (tab.routes.len() > 0 || served.contains(id))
    })
}

/// Notes that a script runs on this tab: its page and every open page of the thread it could reach.
async fn note_script(handle: &TabHandle, thread: &str) {
    trim(&handle.browser);
    let origin = handle.with_tab(|t| origin_of(&t.url)).flatten();
    let tabs: Vec<String> = {
        let state = handle
            .browser
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let reachable = |id: &String, tab: &super::tab::TabEntry| {
            *id == handle.tab_id
                || (tab.thread_key == thread && origin.is_some() && origin_of(&tab.url) == origin)
        };
        let open = state.tabs.iter();
        open.filter(|(id, tab)| reachable(id, tab))
            .map(|(id, _)| id.clone())
            .collect()
    };
    for tab in tabs {
        // Attached tabs never accept secret fills. Conservatively fence every reachable document
        // without queuing history reads behind a script paused on a modal.
        let doc = if handle.external_tab_id.is_some() {
            DocIdentity::default()
        } else {
            document_of(handle, &tab).await.unwrap_or_default()
        };
        handle.browser.fills.with(thread, |fills| {
            let origins = fills.scripted.entry(tab).or_default();
            let documents = origins.entry(origin.clone().unwrap_or_default());
            documents.or_default().add(&doc);
        });
    }
}

/// Keeps fills away while an op that runs the agent's script or adds a route is under way.
pub(crate) struct ScriptGuard {
    _gate: OwnedRwLockReadGuard<()>,
    thread: String,
    under_way: UnderWay,
}

enum UnderWay {
    Script,
    /// `first_served`: this route put its tab among the served ones.
    Route {
        first_served: bool,
    },
}

fn runs_script(op: &str) -> bool {
    matches!(op, "evaluate" | "wait_for_function")
}

/// Whether `op` can show what a page holds, beyond the observation that masks it.
fn reads_page(op: &str, request: &Map<String, Value>) -> bool {
    match op {
        "evaluate" | "wait_for_function" | "fetch" | "screenshot" | "pdf" | "network"
        | "ws_frames" | "analyze" | "export_har" | "wait_for_download" => true,
        // Whether a route answers tells what an address holds.
        "route" => true,
        // Comparing a field with a guess tells what it holds.
        "wait_for" | "verify_state" => request
            .get("condition")
            .and_then(|condition| condition.get("value"))
            .is_some_and(|value| !value.is_null()),
        _ => false,
    }
}

/// Lets `op` run, or refuses it on a page that may hold a filled secret. The guard is held while the
/// agent's script runs.
pub(crate) async fn admit(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
) -> Result<Option<ScriptGuard>, Value> {
    if !reads_page(op, request) {
        return Ok(None);
    }
    let Some(thread) = thread_of(handle) else {
        return Err(refused("tab_closed"));
    };
    let gate = handle
        .browser
        .fills
        .with(&thread, |fills| fills.gate.clone());
    let Ok(gate) = timeout_at(handle.deadline, gate.read_owned()).await else {
        return Err(refused("expired"));
    };
    if is_fenced(handle, &thread).await {
        let mut refusal = refused("redaction_refused");
        if op == "screenshot" {
            refusal["diagnostic"] = json!({
                "rule": "secret_fill_fence",
                "category": "sensitive_field",
                "phase": "prepare",
                "elementRole": "field",
                "frameKind": "none",
            });
        }
        return Err(refusal);
    }
    if op == "route" {
        let first_served = request["route"]["action"]["kind"] == "fulfill"
            && handle
                .browser
                .fills
                .with(&thread, |fills| fills.served.insert(handle.tab_id.clone()));
        return Ok(Some(ScriptGuard {
            _gate: gate,
            thread,
            under_way: UnderWay::Route { first_served },
        }));
    }
    let expression = request.get("expression").and_then(Value::as_str);
    let never_runs = expression.is_none_or(|expression| {
        super::evaluate_guard::check_blocked_evaluate_expression(expression).blocked
    });
    if !runs_script(op) || never_runs {
        return Ok(None);
    }
    note_script(handle, &thread).await;
    Ok(Some(ScriptGuard {
        _gate: gate,
        thread,
        under_way: UnderWay::Script,
    }))
}

/// Ends an op [admit] gave a guard for.
pub(crate) async fn finish(handle: &TabHandle, guard: Option<ScriptGuard>, outcome: &Value) {
    let Some(guard) = guard else { return };
    match guard.under_way {
        // A script that moved the page ran in the new one too.
        UnderWay::Script => note_script(handle, &guard.thread).await,
        // A refused route was never added.
        UnderWay::Route { first_served: true } if outcome["kind"] == "refused" => {
            handle.browser.fills.with(&guard.thread, |fills| {
                fills.served.remove(&handle.tab_id);
            });
        }
        UnderWay::Route { .. } => {}
    }
}

/// The script's arguments for a request, and the values that count as secrets (no Debug: it would print them).
struct FillValues {
    args: Value,
    secrets: Vec<String>,
}

impl Drop for FillValues {
    fn drop(&mut self) {
        for value in self.args.as_object_mut().into_iter().flatten() {
            if let (_, Value::String(text)) = value {
                text.zeroize();
            }
        }
        self.secrets.zeroize();
    }
}

impl ZeroizeOnDrop for FillValues {}

fn fill_values(op: &str, request: &Map<String, Value>) -> Option<FillValues> {
    let text = |key: &str| {
        let value = request.get(key).and_then(Value::as_str);
        value.filter(|v| !v.is_empty())
    };
    let origin = text("origin")?;
    let (args, secrets) = match op {
        "fill_secret" => {
            let kind = match request.get("kind").and_then(Value::as_str) {
                None => "secret",
                Some(kind @ ("secret" | "one_time_code" | "custom_secret")) => kind,
                Some(_) => return None,
            };
            let value = text("value")?;
            let args = json!({"kind": kind, "origin": origin, "value": value});
            (args, [value].map(str::to_owned).to_vec())
        }
        "fill_login" => {
            let (username, password) = (text("username")?, text("password")?);
            let args = json!({"kind": "login", "origin": origin, "username": username, "password": password});
            (args, [password].map(str::to_owned).to_vec())
        }
        "fill_card" => {
            let (number, cvc, name) = (text("number")?, text("cvc")?, text("name")?);
            let (month, year) = (text("expiryMonth")?, text("expiryYear")?);
            let args = json!({
                "kind": "card", "origin": origin, "number": number, "cvc": cvc, "name": name,
                "expiryMonth": month, "expiryYear": year,
            });
            (args, [number, cvc].map(str::to_owned).to_vec())
        }
        _ => return None,
    };
    Some(FillValues { args, secrets })
}

/// The document the field is in and the field's id there, or no id for the focused field.
async fn locate(
    handle: &TabHandle,
    request: &Map<String, Value>,
) -> Result<(TabHandle, Option<u64>), (Value, Option<LocatorError>)> {
    let target = match request.get("target") {
        None | Some(Value::Null) => return Ok((handle.clone(), None)),
        some => parse_target(some).ok_or_else(|| (refused("params_not_allowed"), None))?,
    };
    if matches!(target, Target::Point(..) | Target::ScreenshotPoint(..)) {
        return Err((refused("params_not_allowed"), None));
    }
    let id = super::ops_input::resolve_node(handle, &target)
        .await
        .map_err(|r| {
            let le = match r.get("reason").and_then(Value::as_str) {
                Some("field_mismatch" | "stale_reference") => Some(LocatorError::ElementNotFound),
                _ => None,
            };
            (r, le)
        })?;
    let (on, id) = super::oopif::localize_field(handle, id)
        .await
        .map_err(|r| {
            let le = match r.get("reason").and_then(Value::as_str) {
                Some("field_mismatch" | "unsupported_oopif_upload") => {
                    Some(LocatorError::UnsupportedFrame)
                }
                _ => None,
            };
            (r, le)
        })?;
    if id >= super::pierce::CLOSED_SHADOW_ID_OFFSET {
        return Err((
            refused("field_mismatch"),
            Some(LocatorError::UnsupportedFrame),
        ));
    }
    Ok((on, Some(id)))
}

fn attach_refusal_diagnostics(
    mut refusal: Value,
    locator_error: Option<&LocatorError>,
    diagnostics: &SubmissionDiagnostics,
) -> Value {
    if let Some(obj) = refusal.as_object_mut() {
        if let Some(le) = locator_error
            && let Ok(val) = serde_json::to_value(le)
        {
            obj.insert("locator_error".into(), val);
        }
        if let Ok(val) = serde_json::to_value(diagnostics) {
            obj.insert("submission_diagnostics".into(), val);
        }
    }
    refusal
}

fn parse_script_failure(answer: &Value) -> Option<(&str, Option<LocatorError>)> {
    if let Some(reason) = answer.as_str() {
        let le = match reason {
            "target_gone" => Some(LocatorError::ElementNotFound),
            "field_mismatch" => Some(LocatorError::FieldInvalid),
            _ => None,
        };
        return Some((reason, le));
    }
    let err = answer.get("error").and_then(Value::as_str)?;
    let le = answer
        .get("locator_error")
        .and_then(|v| serde_json::from_value::<LocatorError>(v.clone()).ok());
    Some((err, le))
}

/// Whether a fill's answer leaves the page readable: nothing was typed, or a login's username alone.
fn typed_no_secret(op: &str, answer: &Value) -> bool {
    let fields = answer["filledFields"].as_array();
    match answer["delivery"].as_str() {
        Some("none") => true,
        Some("partial") if op == "fill_login" => {
            fields.is_some_and(|f| !f.is_empty() && f.iter().all(|name| name == "username"))
        }
        _ => false,
    }
}

/// How the fill script ended.
enum Typing {
    /// What it answered.
    Answered(Value),
    /// It never started.
    NotStarted(Value),
    /// It started, and what it typed is not known.
    Unknown,
}

/// The origins around the frame on is scoped to, when all of them belong to its own site. Nothing secret is
/// sent for this.
async fn proven_ancestors(on: &TabHandle, origin: &str) -> Result<Value, Value> {
    let answer = on
        .call_world(FRAME_PROOF_FN, &[json!({"origin": origin})])
        .await
        .map_err(|error| match error {
            OpError::Expired => refused("expired"),
            OpError::Closed => refused("tab_closed"),
            OpError::Failed => refused("params_not_allowed"),
        })?;
    let around = answer["ancestors"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let same_site = |ancestor: &Value| {
        ancestor.as_str().is_some_and(|ancestor| {
            goat2_host_secrets::public_suffix::is_same_secure_site(origin, ancestor)
        })
    };
    if !around.iter().all(same_site) {
        return Err(refused("top_origin_mismatch"));
    }
    Ok(json!(around))
}

/// Runs the fill script once. It is never retried: a second run could reach another document.
async fn type_values(on: &TabHandle, args: &Value) -> Typing {
    let context = match on.world().await {
        Ok(context) => context,
        Err(OpError::Expired) => return Typing::NotStarted(refused("expired")),
        Err(OpError::Closed) => return Typing::NotStarted(refused("tab_closed")),
        Err(OpError::Failed) => return Typing::NotStarted(refused("field_mismatch")),
    };
    let call = json!({
        "functionDeclaration": *PROVEN_FILL_FN,
        "executionContextId": context,
        "arguments": [{"value": args}],
        "returnByValue": true,
        "userGesture": true,
    });
    // A dialog the page opens on the input holds the script until it is answered.
    let run = async {
        Ok(on
            .cdp_raw("Runtime.callFunctionOn", call, on.deadline)
            .await)
    };
    match super::ops::race_with_dialog(on, run).await {
        Ok(Some(Ok(ran))) if ran.get("exceptionDetails").is_none() => {
            Typing::Answered(ran["result"]["value"].clone())
        }
        // Also when the context is gone: a page can take its own frame away on the input it just received.
        _ => {
            on.with_tab(|t| t.world = None);
            Typing::Unknown
        }
    }
}

/// Serves fill_secret, fill_login and fill_card.
pub(crate) async fn run(handle: &TabHandle, op: &str, request: &Map<String, Value>) -> Value {
    let submission_mode = match request.get("submissionMode").and_then(Value::as_str) {
        Some("private") => SubmissionMode::Private,
        _ => SubmissionMode::Ordinary,
    };
    let mut diag = SubmissionDiagnosticsBuilder::new(&handle.request_id, submission_mode);
    diag.record_ok(SubmissionPhase::Prompt);
    // An attached Chrome tab is the person's own browser: its extension leaves secrets to the person.
    if handle.external_tab_id.is_some() {
        return attach_refusal_diagnostics(refused("unsupported_op"), None, &diag.build());
    }
    let Some(mut values) = fill_values(op, request) else {
        return attach_refusal_diagnostics(refused("params_not_allowed"), None, &diag.build());
    };
    let Some(thread) = thread_of(handle) else {
        return attach_refusal_diagnostics(refused("tab_closed"), None, &diag.build());
    };
    if handle.with_tab(|t| t.dialog.is_some()) == Some(true) {
        return attach_refusal_diagnostics(refused("unavailable"), None, &diag.build());
    }
    diag.record_ok(SubmissionPhase::Settled);
    let (on, id) = match locate(handle, request).await {
        Ok(found) => found,
        Err((refusal, locator_error)) => {
            if let Some(ref le) = locator_error {
                diag.record_locator_failure(SubmissionPhase::Filling, le.clone());
            }
            return attach_refusal_diagnostics(refusal, locator_error.as_ref(), &diag.build());
        }
    };
    if let Some(id) = id {
        values.args["id"] = json!(id);
    }
    let origin = values.args["origin"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let is_child_frame = on.frame.is_some();
    if let Some(tab_url) = handle.with_tab(|t| t.url.clone())
        && !is_child_frame
        && let Some(rej) =
            classify_request_origin_rejection(&tab_url, Some(&origin), false, false, false, None)
        && matches!(
            rej,
            SubmissionRejectionReason::RequestUrlInvalid | SubmissionRejectionReason::RequestScheme
        )
    {
        diag.record_rejection(SubmissionPhase::BeforeSubmit, rej, None);
        return attach_refusal_diagnostics(refused("origin_mismatch"), None, &diag.build());
    }
    trim(&handle.browser);
    let memory = &handle.browser.fills;
    let gate = memory.with(&thread, |fills| fills.gate.clone());
    let Ok(_gate): Result<OwnedRwLockWriteGuard<()>, _> =
        timeout_at(handle.deadline, gate.write_owned()).await
    else {
        return attach_refusal_diagnostics(refused("expired"), None, &diag.build());
    };
    if is_routed(handle, &thread, &origin) || is_scripted(handle, &thread, &origin).await {
        return attach_refusal_diagnostics(refused("redaction_refused"), None, &diag.build());
    }
    if is_child_frame {
        match proven_ancestors(&on, &origin).await {
            Ok(ancestors) => values.args["ancestors"] = ancestors,
            Err(refusal) => {
                let rejection = SubmissionRejectionReason::ChildFrameOrigin;
                diag.record_rejection(SubmissionPhase::BeforeSubmit, rejection, None);
                return attach_refusal_diagnostics(refusal, None, &diag.build());
            }
        }
    }
    let gateway_fills = if op == "fill_card" && !is_child_frame {
        match gateways::take_parts(handle, &on, &mut values).await {
            Ok(fills) => fills,
            Err(refusal) => {
                if refusal["reason"] == "top_origin_mismatch" {
                    let rejection = SubmissionRejectionReason::ChildFrameOrigin;
                    diag.record_rejection(SubmissionPhase::BeforeSubmit, rejection, None);
                }
                return attach_refusal_diagnostics(refusal, None, &diag.build());
            }
        }
    } else {
        Vec::new()
    };
    for fill in &gateway_fills {
        let origin = &fill.gateway.origin;
        if is_routed(handle, &thread, origin) || is_scripted(handle, &thread, origin).await {
            return attach_refusal_diagnostics(refused("redaction_refused"), None, &diag.build());
        }
    }
    let Some(before) = document_of(handle, &handle.tab_id).await else {
        return attach_refusal_diagnostics(refused("tab_closed"), None, &diag.build());
    };
    if tokio::time::Instant::now() >= handle.deadline {
        return attach_refusal_diagnostics(refused("expired"), None, &diag.build());
    }
    diag.record_ok(SubmissionPhase::Filling);
    diag.record_ok(SubmissionPhase::BeforeSubmit);
    // Masked and fenced before anything is typed, so a fill that is cut short leaves both behind.
    let earlier = memory.with(&thread, |fills| {
        let new = values.secrets.iter().filter(|s| !fills.secrets.contains(s));
        let new: Vec<String> = new.cloned().collect();
        if fills.secrets.len() + new.len() > MAX_FILLED_SECRETS {
            return Err(());
        }
        fills.secrets.extend(new);
        fills.filled_at = Some(tokio::time::Instant::now());
        let earlier = fills.filled.get(&handle.tab_id).cloned();
        let (documents, origins) = fills.filled.entry(handle.tab_id.clone()).or_default();
        documents.add(&before);
        origins.insert(origin.clone());
        origins.extend(gateway_fills.iter().map(|f| f.gateway.origin.clone()));
        Ok(earlier)
    });
    let Ok(earlier) = earlier else {
        return attach_refusal_diagnostics(refused("redaction_history_lost"), None, &diag.build());
    };
    handle.with_tab(|t| super::ops::remember_secrets(t, &values.secrets));
    let lift_fence = || {
        memory.with(&thread, |fills| match earlier.clone() {
            Some(earlier) => fills.filled.insert(handle.tab_id.clone(), earlier),
            None => fills.filled.remove(&handle.tab_id),
        });
    };
    let unknown = || {
        memory.with(&thread, |fills| {
            if let Some((documents, _)) = fills.filled.get_mut(&handle.tab_id) {
                documents.any = true;
            }
        });
        lost_channel()
    };
    let typing = if gateway_fills.is_empty() || gateways::has_parts(&values) {
        type_values(&on, &values.args).await
    } else {
        Typing::Answered(json!({"delivery": "none", "filledFields": []}))
    };
    let mut answer = match typing {
        Typing::Answered(answer) => answer,
        Typing::NotStarted(refusal) => {
            lift_fence();
            return attach_refusal_diagnostics(refusal, None, &diag.build());
        }
        Typing::Unknown => return unknown(),
    };
    if let Some((reason, locator_error)) = parse_script_failure(&answer) {
        lift_fence();
        if matches!(reason, "origin_mismatch" | "top_origin_mismatch") {
            let rej = if is_child_frame {
                SubmissionRejectionReason::ChildFrameOrigin
            } else {
                SubmissionRejectionReason::RequestOrigin
            };
            diag.record_rejection(SubmissionPhase::Submitting, rej, locator_error.clone());
        } else if let Some(ref le) = locator_error {
            diag.record_locator_failure(SubmissionPhase::Submitting, le.clone());
        }
        let wire_reason = match reason {
            "target_gone" => "params_not_allowed",
            "origin_mismatch" | "top_origin_mismatch" => reason,
            _ => "field_mismatch",
        };
        return attach_refusal_diagnostics(
            refused(wire_reason),
            locator_error.as_ref(),
            &diag.build(),
        );
    }
    if !gateway_fills.is_empty() {
        let mut answers = vec![answer];
        for fill in &gateway_fills {
            match type_values(&fill.gateway.on, &fill.values.args).await {
                Typing::Answered(answer) => answers.push(answer),
                // The frame is gone, and its parts were not typed.
                Typing::NotStarted(_) => {}
                Typing::Unknown => return unknown(),
            }
        }
        answer = gateways::joined(&answers);
    }
    if typed_no_secret(op, &answer) {
        lift_fence();
    } else {
        // The input may have moved the page on already; what it shows now may hold the secret too.
        let after = document_of(handle, &handle.tab_id)
            .await
            .unwrap_or_default();
        memory.with(&thread, |fills| {
            if let Some((documents, _)) = fills.filled.get_mut(&handle.tab_id) {
                documents.any |= after.loader != before.loader;
                documents.add(&after);
            }
        });
    }
    diag.record_ok(SubmissionPhase::Submitting);
    let mut value = json!({
        "filled": answer["delivery"] != "none",
        "delivery": answer["delivery"],
    });
    if answer["filledFields"].is_array() {
        value["filledFields"] = answer["filledFields"].clone();
    }
    if let Ok(diag_val) = serde_json::to_value(diag.build()) {
        value["submission_diagnostics"] = diag_val;
    }
    dispatched_ok(&handle.request_id, Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ended_threads_are_forgotten_oldest_first_and_open_ones_never() {
        let memory = FillMemory::default();
        let start = tokio::time::Instant::now();
        let name = |i: usize| format!("thread-{i}");
        for i in 0..MAX_IDLE_THREADS + 3 {
            memory.with(&name(i), |fills| {
                fills.secrets.push(format!("value-{i}"));
                fills.filled_at = Some(start + std::time::Duration::from_secs(i as u64));
            });
        }
        memory.with("script-only", |_| ());
        let running = memory.with("script-running", |fills| fills.gate.clone());
        memory.trim(&HashSet::from([name(0)]));
        let left = memory.0.lock().unwrap();
        assert!(!left.contains_key("script-only"));
        assert!(
            left.contains_key("script-running"),
            "its script still holds the gate"
        );
        // The open one stays; of the others the two that filled longest ago went.
        assert!(left.contains_key(&name(0)) && left.contains_key(&name(3)));
        assert!(!left.contains_key(&name(1)) && !left.contains_key(&name(2)));
        assert_eq!(left.len(), MAX_IDLE_THREADS + 2);
        drop(running);
    }
}
