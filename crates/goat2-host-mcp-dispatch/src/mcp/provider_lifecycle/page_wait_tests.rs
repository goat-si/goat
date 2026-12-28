//! provider.login with handoff "aside" when the sign-in page comes after the start was answered, on this machine and on
//! another one. A script stands in for Aside and notes every start.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_contracts::{
    HostFrame, LogEvent, MeshHello, ProviderAuthState, RuntimeMode, ServerProviderEntry,
    ThreadChanged,
};
use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
use goat2_host_peer::peer::{
    MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_REMOTE_PROVIDER_FLOWS, MESH_CAP_UI_REMOTE_SETTINGS,
    peer_io,
};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use super::approval_scope_tests::make_test_host;
use super::auth_local::until_page_here;
use super::auth_shared::{AsideForTest, PageWait, aside_for_this_thread};
use super::*;
use crate::api::{SurfaceError, WsHost};
use crate::engine::fake::FakeEngine;
use crate::mcp::extra_dispatch::test_support::start_thread_with_mode;
use crate::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};

const PAGE: &str = "https://auth.openai.com/oauth/authorize?state=SECRET-STATE-1";
pub(super) const PATIENCE: Duration = Duration::from_secs(20);

pub(super) fn state(flow: &str, phase: &str, page: Option<&str>) -> ProviderAuthState {
    serde_json::from_value(json!({
        "instanceId": "codex", "phase": phase, "flowId": flow, "authorizationUrl": page,
        "expiresAt": null, "message": null,
    }))
    .unwrap()
}

/// A program in place of Aside. Each start adds one line to starts, and what it was given is added to pages.
pub(super) struct Aside {
    dir: tempfile::TempDir,
    _used: AsideForTest,
}

const PROGRAM: &str = if cfg!(windows) { "aside.cmd" } else { "aside" };

impl Aside {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let _used = aside_for_this_thread(Some(dir.path().join(PROGRAM)));
        let aside = Self { dir, _used };
        aside.then("", "");
        aside
    }

    /// It ends with these lines from now on, in the shell of the system the test runs on.
    pub(super) fn then(&self, unix: &str, windows: &str) {
        let at = |name: &str| self.dir.path().join(name).display().to_string();
        let (starts, pages) = (at("starts"), at("pages"));
        let script = if cfg!(windows) {
            format!(
                "@echo off\r\necho start>>\"{starts}\"\r\nfindstr \"^\" >>\"{pages}\"\r\n{windows}\r\n"
            )
        } else {
            format!("#!/bin/sh\necho start >> '{starts}'\ncat >> '{pages}'\n{unix}\n")
        };
        let program = self.dir.path().join(PROGRAM);
        std::fs::write(&program, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn read(&self, name: &str) -> String {
        let file: PathBuf = Path::new(self.dir.path()).join(name);
        std::fs::read_to_string(file).unwrap_or_default()
    }

    pub(super) fn starts(&self) -> usize {
        self.read("starts").lines().count()
    }

    fn assert_opened_once(&self) {
        assert_eq!(self.starts(), 1, "Aside is started once");
        assert!(self.read("pages").contains(PAGE));
    }
}

pub(super) struct Here {
    pub(super) host: Host,
    pub(super) codex: FakeEngine,
    pub(super) caller: Caller,
    pub(super) aside: Aside,
    _dir: tempfile::TempDir,
}

impl Here {
    /// A full access run on a host whose Codex answers a sign-in with start.
    pub(super) async fn new(start: ProviderAuthState) -> Self {
        let (host, codex, dir) = make_test_host().await;
        let method =
            json!({"id": "chatgpt", "name": "ChatGPT", "description": null, "type": "agent"});
        let methods = vec![serde_json::from_value(method).unwrap()];
        codex.set_provider_setup(Some((methods, start)), None);
        let cwd = dir.path().display().to_string();
        let (_, caller) =
            start_thread_with_mode(&host, &codex, "sign-in", &cwd, RuntimeMode::FullAccess).await;
        Self {
            host,
            codex,
            caller,
            aside: Aside::new(),
            _dir: dir,
        }
    }

    pub(super) fn login(&self, on: Option<&str>) -> JoinHandle<SurfaceResult> {
        let mut args = json!({
            "instanceId": "codex", "handoff": "aside",
            "clientRequestId": uuid::Uuid::new_v4().to_string(),
        });
        if let Some(on) = on {
            args["host"] = json!(on);
        }
        self.call("provider.login", args)
    }

    pub(super) fn call(&self, path: &'static str, args: Value) -> JoinHandle<SurfaceResult> {
        let (host, caller) = (self.host.clone(), self.caller.clone());
        tokio::spawn(async move { handle_host(&host, &caller, path, args).await.unwrap() })
    }

    /// Returns once the provider began the sign-in and the call gave up the run's fence.
    async fn waits_for_page(&self) {
        let begun = async {
            while self.codex.auth_updates().is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await; // discipline-allow: test-fixed-sleep polling step of a bounded wait
            }
            // Another write of the run takes the fence while the page is awaited.
            drop(
                self.host
                    .fence_lock(&self.caller.thread_id)
                    .lock_owned()
                    .await,
            );
        };
        tokio::time::timeout(PATIENCE, begun)
            .await
            .expect("the wait for the page held the run's fence");
    }

    /// The provider reports a later state of the sign-in, and the list of providers shows it.
    async fn provider_says(&self, now: ProviderAuthState) {
        let phase = now.phase.clone();
        self.codex.auth_updates().unwrap().send(now).unwrap();
        let mut list = WsHost::watch_providers(&self.host);
        let shown = list.wait_for(|list| {
            list.iter().flatten().any(|entry| {
                entry
                    .auth_flow
                    .as_ref()
                    .is_some_and(|flow| flow.phase == phase)
            })
        });
        tokio::time::timeout(PATIENCE, shown)
            .await
            .expect("the list shows the new state")
            .unwrap();
    }

    pub(super) fn end_run(&self) {
        let mut table = self.host.runtime_table().lock().unwrap();
        table.get_mut(&self.caller.thread_id).unwrap().active_run = None;
    }
}

async fn answer(call: JoinHandle<SurfaceResult>) -> SurfaceResult {
    tokio::time::timeout(PATIENCE * 2, call)
        .await
        .expect("the call did not answer")
        .unwrap()
}

pub(super) async fn ok(call: JoinHandle<SurfaceResult>) -> Value {
    match answer(call).await {
        SurfaceResult::Ok { value, .. } => {
            assert!(!value.to_string().contains("SECRET-STATE"), "{value}");
            value
        }
        other => panic!("expected an answer, got {other:?}"),
    }
}

pub(super) async fn refused(call: JoinHandle<SurfaceResult>) -> SurfaceError {
    match answer(call).await {
        SurfaceResult::Error { error } => {
            assert!(!format!("{error:?}").contains("SECRET-STATE"), "{error:?}");
            error
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_page_in_the_first_answer_is_opened_once() {
    let here = Here::new(state("f", "waiting", Some(PAGE))).await;
    let shown = ok(here.login(None)).await;
    assert_eq!(shown["browserOpened"], true, "{shown}");
    assert_eq!(shown["authorizationOrigin"], "https://auth.openai.com");
    here.aside.assert_opened_once();
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_page_that_comes_later_is_opened_once_and_the_run_goes_on_meanwhile() {
    let here = Here::new(state("f", "starting", None)).await;
    let call = here.login(None);
    here.waits_for_page().await;
    assert_eq!(here.aside.starts(), 0);
    here.provider_says(state("f", "waiting", Some(PAGE))).await;
    let shown = ok(call).await;
    assert_eq!(shown["browserOpened"], true, "{shown}");
    assert_eq!(shown["phase"], "waiting");
    assert_eq!(shown["authorizationOrigin"], "https://auth.openai.com");
    here.aside.assert_opened_once();
    here.host.shutdown().await;
}

#[tokio::test]
async fn the_page_of_another_sign_in_of_the_account_is_not_taken() {
    let here = Here::new(state("f", "waiting", Some(PAGE))).await;
    ok(here.login(None)).await;
    let wait = Duration::from_millis(200);
    let older = until_page_here(&here.host, state("older", "starting", None), wait).await;
    assert!(
        matches!(&older, PageWait::TimedOut(shown) if shown.flow_id.as_deref() == Some("older")),
        "{older:?}"
    );
    let own = until_page_here(&here.host, state("f", "starting", None), wait).await;
    assert!(matches!(own, PageWait::Ready(_)), "{own:?}");
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_sign_in_that_ends_before_its_page_opens_nothing() {
    for end in ["failed", "cancelled"] {
        let here = Here::new(state("f", "starting", None)).await;
        let call = here.login(None);
        here.waits_for_page().await;
        here.provider_says(state("f", end, None)).await;
        let shown = ok(call).await;
        assert_eq!(shown["phase"], end, "{shown}");
        assert_eq!(shown["browserOpened"], false);
        assert!(shown.get("pageTimedOut").is_none(), "{shown}");
        assert_eq!(here.aside.starts(), 0);
        here.host.shutdown().await;
    }
}

#[tokio::test]
async fn a_page_that_never_comes_is_answered_as_still_starting() {
    let here = Here::new(state("f", "starting", None)).await;
    let call = here.login(None);
    here.waits_for_page().await;
    tokio::time::pause();
    let shown = ok(call).await;
    tokio::time::resume();
    assert_eq!(shown["phase"], "starting", "{shown}");
    assert_eq!(shown["browserOpened"], false);
    assert_eq!(shown["pageTimedOut"], true);
    assert_eq!(shown["flowId"], "f");
    assert!(
        shown["message"]
            .as_str()
            .unwrap()
            .contains("new clientRequestId"),
        "{shown}"
    );
    assert_eq!(here.aside.starts(), 0);

    // The next start follows the same sign-in and opens the page, which is there by now.
    here.provider_says(state("f", "waiting", Some(PAGE))).await;
    let shown = ok(here.login(None)).await;
    assert_eq!(shown["browserOpened"], true, "{shown}");
    assert_eq!(here.codex.auth_starts(), 1);
    here.aside.assert_opened_once();
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_run_that_ended_or_is_stopping_opens_nothing() {
    for stopping in [false, true] {
        let here = Here::new(state("f", "starting", None)).await;
        let call = here.login(None);
        here.waits_for_page().await;
        if stopping {
            let mut table = here.host.runtime_table().lock().unwrap();
            table.get_mut(&here.caller.thread_id).unwrap().stopping = true;
        } else {
            here.end_run();
        }
        here.provider_says(state("f", "waiting", Some(PAGE))).await;
        let error = refused(call).await;
        assert_eq!(error.reason, "no_active_run", "{error:?}");
        assert!(!error.message.contains("nothing was written"), "{error:?}");
        assert_eq!(error.details.unwrap()["flowId"], "f");
        assert_eq!(here.aside.starts(), 0);
        here.host.shutdown().await;
    }
}

#[tokio::test]
async fn a_run_that_left_full_access_opens_nothing_and_says_how_to_go_on() {
    let here = Here::new(state("f", "starting", None)).await;
    let call = here.login(None);
    here.waits_for_page().await;
    let lowered = ThreadChanged {
        runtime_mode: Some(RuntimeMode::Auto),
        ..Default::default()
    };
    let lowered = LogEvent::ThreadChanged(Box::new(lowered));
    here.host
        .append(&here.caller.thread_id, vec![lowered])
        .unwrap();
    here.provider_says(state("f", "waiting", Some(PAGE))).await;
    let error = refused(call).await;
    assert_eq!(error.reason, "runtime_mode_changed", "{error:?}");
    assert_eq!(error.code, ErrorCode::FailedPrecondition);
    assert!(error.message.contains("new clientRequestId"), "{error:?}");
    assert_eq!(here.aside.starts(), 0);
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_vault_fence_that_came_on_meanwhile_opens_nothing() {
    let here = Here::new(state("f", "starting", None)).await;
    let call = here.login(None);
    here.waits_for_page().await;
    let on = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    here.provider_says(state("f", "waiting", Some(PAGE))).await;
    let error = refused(call).await;
    assert_eq!(error.reason, "vault_fence", "{error:?}");
    assert_eq!(here.aside.starts(), 0);
    drop(on);
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_late_page_on_another_site_is_refused() {
    let here = Here::new(state("f", "starting", None)).await;
    let call = here.login(None);
    here.waits_for_page().await;
    let page = "https://auth.openai.com.evil.example/?state=SECRET-STATE-1";
    here.provider_says(state("f", "waiting", Some(page))).await;
    let error = refused(call).await;
    assert_eq!(error.reason, "untrusted_auth_url", "{error:?}");
    assert_eq!(here.aside.starts(), 0);
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_sign_in_cancelled_while_the_fence_was_awaited_opens_nothing() {
    let here = Here::new(state("f", "starting", None)).await;
    let call = here.login(None);
    here.waits_for_page().await;
    let other = here
        .host
        .fence_lock(&here.caller.thread_id)
        .lock_owned()
        .await;
    here.provider_says(state("f", "waiting", Some(PAGE))).await;
    // One thread runs everything here, so the call takes the page and stops at the fence.
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    here.provider_says(state("f", "cancelled", None)).await;
    drop(other);
    let shown = ok(call).await;
    assert_eq!(shown["phase"], "cancelled", "{shown}");
    assert_eq!(shown["browserOpened"], false);
    assert_eq!(here.aside.starts(), 0);
    here.host.shutdown().await;
}

#[tokio::test]
async fn without_aside_no_sign_in_is_begun() {
    let here = Here::new(state("f", "starting", None)).await;
    let _none = aside_for_this_thread(None);
    let error = refused(here.login(None)).await;
    assert_eq!(error.reason, "aside_not_available", "{error:?}");
    assert_eq!(here.codex.auth_starts(), 0);
    here.host.shutdown().await;
}

pub(super) const THERE: &str = "device-b";

/// Another machine: it answers a start with a sign-in that is starting, and its list shows flow.
#[derive(Clone)]
pub(super) struct There {
    flow: Arc<Mutex<ProviderAuthState>>,
    /// How often its list was read.
    reads: Arc<Mutex<usize>>,
    /// Its list cannot be read while this is set.
    broken: Arc<Mutex<bool>>,
    /// The callbacks it was given.
    pub(super) callbacks: Arc<Mutex<Vec<Value>>>,
    /// Its answer to a callback waits while this is locked.
    pub(super) answers: Arc<tokio::sync::Mutex<()>>,
    /// It goes away instead of answering a callback.
    pub(super) lost: Arc<Mutex<bool>>,
    /// It cannot be reached.
    pub(super) away: Arc<Mutex<bool>>,
}

impl There {
    pub(super) fn new(flow: ProviderAuthState) -> Self {
        Self {
            flow: Arc::new(Mutex::new(flow)),
            reads: Arc::default(),
            broken: Arc::default(),
            callbacks: Arc::default(),
            answers: Arc::default(),
            lost: Arc::default(),
            away: Arc::default(),
        }
    }

    pub(super) fn shows(&self, now: ProviderAuthState) {
        *self.flow.lock().unwrap() = now;
    }

    /// Returns after the list was read more times from now on.
    async fn read_again(&self, more: usize) {
        let enough = *self.reads.lock().unwrap() + more;
        let read = async {
            while *self.reads.lock().unwrap() < enough {
                tokio::time::sleep(Duration::from_millis(5)).await; // discipline-allow: test-fixed-sleep polling step of a bounded wait
            }
        };
        tokio::time::timeout(PATIENCE, read)
            .await
            .expect("the machine is asked again");
    }

    fn reply(&self, request: &Value) -> Value {
        let id = &request["reqId"];
        let frame = &request["body"]["frame"];
        let flow = self.flow.lock().unwrap().clone();
        if frame["type"] == "provider_auth_start" {
            let begun = state(flow.flow_id.as_deref().unwrap(), "starting", None);
            return json!({"reqId": id, "ok": true, "value": {"Ok": {"authState": begun}}});
        }
        if frame["type"] != "subscribe_providers" {
            return json!({"reqId": id, "ok": true, "value": {"Ok": {"authState": flow}}});
        }
        *self.reads.lock().unwrap() += 1;
        if *self.broken.lock().unwrap() {
            let error = json!({"code": "unavailable", "reason": "busy", "message": "busy", "retryable": true});
            return json!({"reqId": id, "ok": false, "error": error});
        }
        let mut entry: ServerProviderEntry = serde_json::from_str(include_str!(
            "../../../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
        ))
        .unwrap();
        entry.auth_flow = Some(flow);
        json!({"reqId": id, "ok": true, "value": {"Ok": {"providers": [entry]}}})
    }
}

#[async_trait]
impl PeerDialer for There {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        (device_id == THERE).then(|| THERE.to_owned())
    }

    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == THERE
    }

    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if *self.away.lock().unwrap() {
            return Err(RemoteDialError::Unreachable("away".into()));
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        let there = self.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: [
                        MESH_CAP_REMOTE_DISPATCH,
                        MESH_CAP_UI_REMOTE_SETTINGS,
                        MESH_CAP_UI_REMOTE_PROVIDER_FLOWS,
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                    host_version: "test".into(),
                },
                machine: MachineRef {
                    node_id: THERE.into(),
                    name: "Mac B".into(),
                },
            };
            let hello = serde_json::to_string(&hello).unwrap();
            let _ = ws.send(Message::Text(hello.into())).await;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                let frame = &request["body"]["frame"];
                if frame["type"] == "provider_auth_complete"
                    || frame["type"] == "provider_auth_respond"
                {
                    there.callbacks.lock().unwrap().push(frame.clone());
                    drop(there.answers.lock().await);
                    if *there.lost.lock().unwrap() {
                        return;
                    }
                }
                let reply = there.reply(&request);
                let _ = ws.send(Message::Text(reply.to_string().into())).await;
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: THERE.into(),
            peer_name: "Mac B".into(),
            expect_device: Some(THERE.into()),
        })
    }
}

/// A sign-in begun on the other machine, whose page is awaited.
async fn begun_there() -> (Here, There, JoinHandle<SurfaceResult>) {
    let here = Here::new(state("unused", "starting", None)).await;
    let there = There::new(state("f", "starting", None));
    here.host.set_peer_dialer(Arc::new(there.clone()));
    let mut call = here.login(Some(THERE));
    // The first read finds the account, the second is the wait's own.
    tokio::select! {
        () = there.read_again(2) => {}
        early = &mut call => panic!("answered before the page: {early:?}"),
    }
    let fence = here.host.fence_lock(&here.caller.thread_id).lock_owned();
    drop(
        tokio::time::timeout(PATIENCE, fence)
            .await
            .expect("the wait for the page held the run's fence"),
    );
    (here, there, call)
}

#[tokio::test]
async fn another_machines_late_page_is_opened_here_once() {
    let (here, there, call) = begun_there().await;
    // Neither another sign-in's page nor a read that fails ends the wait.
    there.shows(state(
        "other",
        "waiting",
        Some("https://auth.openai.com/other"),
    ));
    there.read_again(1).await;
    *there.broken.lock().unwrap() = true;
    there.read_again(1).await;
    *there.broken.lock().unwrap() = false;
    assert_eq!(here.aside.starts(), 0);
    there.shows(state("f", "waiting", Some(PAGE)));
    let shown = ok(call).await;
    assert_eq!(shown["mode"], "remote");
    assert_eq!(shown["browserOpened"], true, "{shown}");
    assert_eq!(shown["phase"], "waiting");
    assert_eq!(here.codex.auth_starts(), 0);
    here.aside.assert_opened_once();
    here.host.shutdown().await;
}

#[tokio::test]
async fn another_machines_sign_in_that_ended_opens_nothing() {
    let (here, there, call) = begun_there().await;
    there.shows(state("f", "failed", None));
    let shown = ok(call).await;
    assert_eq!(shown["phase"], "failed", "{shown}");
    assert_eq!(shown["browserOpened"], false);
    assert_eq!(here.aside.starts(), 0);
    here.host.shutdown().await;
}

#[tokio::test]
async fn another_machines_page_is_not_opened_when_it_cannot_be_checked_again() {
    let (here, there, call) = begun_there().await;
    let other = here
        .host
        .fence_lock(&here.caller.thread_id)
        .lock_owned()
        .await;
    there.shows(state("f", "waiting", Some(PAGE)));
    there.read_again(1).await;
    // One thread runs everything here, so the call takes the answer and stops at the fence.
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    *there.broken.lock().unwrap() = true;
    drop(other);
    let shown = ok(call).await;
    assert_eq!(shown["browserOpened"], false, "{shown}");
    assert_eq!(shown["pageTimedOut"], true);
    assert_eq!(here.aside.starts(), 0);
    here.host.shutdown().await;
}

#[tokio::test]
async fn another_machines_page_is_not_opened_for_a_run_that_ended() {
    let (here, there, call) = begun_there().await;
    here.end_run();
    there.shows(state("f", "waiting", Some(PAGE)));
    let error = refused(call).await;
    assert_eq!(error.reason, "no_active_run", "{error:?}");
    assert_eq!(here.aside.starts(), 0);
    here.host.shutdown().await;
}
