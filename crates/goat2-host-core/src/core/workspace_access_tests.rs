//! Full access does not stop Google Workspace data unless a person turned the check on. Every other
//! runtime mode checks it.

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::sync::Arc;

use goat2_contracts::{
    GoogleWorkspaceMarkBasis as Basis, GoogleWorkspaceMarkReviewRequest, LogEvent, ModelSelection,
    RuntimeMode, ThreadChanged, ThreadKind,
};
use goat2_host_ports::api::{WorkspaceMarkError, WsHost};
use goat2_host_ports::connectors::google_ai_transfer::WORKSPACE_CONNECTORS;
use serde_json::{Value, json};

use super::*;
use crate::core::actor::Msg;
use crate::core::actor::google_transfer_tests::{Rig, consent, rig, send, thread, until};
use crate::core::commands::ask;
use crate::core::google_ai_transfer::TransferRefusal;
use crate::core::workspace_relay::ResultReader;

const PROVIDERS: [&str; 5] = ["codex", "claudeAgent", "grok", "cursor", "antigravity"];

fn set(ids: &[&str]) -> WorkspaceSet {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn to(instance: &str) -> ModelSelection {
    ModelSelection {
        instance_id: instance.into(),
        model: "a-model".into(),
        options: None,
    }
}

fn in_mode(r: &Rig, id: &str, connectors: &[&str], mode: RuntimeMode) -> ThreadId {
    let id = thread(&r.host, id, connectors, None);
    let changed = ThreadChanged {
        runtime_mode: Some(mode),
        ..Default::default()
    };
    r.host
        .append(&id, vec![LogEvent::ThreadChanged(Box::new(changed))])
        .unwrap();
    id
}

fn running(r: &Rig, id: &ThreadId) -> bool {
    (r.host.runtime_of(id)).is_some_and(|rt| rt.active_run.is_some() && !rt.stopping)
}

/// Starts a turn that only a stop ends, and waits until the engine has it, so that no check on the way
/// there can still refuse it.
async fn open_turn(r: &Rig, id: &ThreadId) {
    r.fake.set_script(crate::engine::fake::FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    send(&r.host, id, id.as_str(), "followup").await;
    let delivered = || {
        let lines = r.host.inner.store.read_after(id, 0).unwrap();
        (lines.iter()).any(|line| matches!(line.event, LogEvent::InputDelivered(_)))
    };
    until("the turn runs", || delivered() && running(r, id)).await;
}

async fn opt_in(r: &Rig, on: bool) {
    let frame = json!({
        "type": "update_settings", "reqId": "s", "clientRequestId": format!("opt-in-{on}"),
        "enforceWorkspaceTransferInFullAccess": on
    });
    r.host
        .command(serde_json::from_value(frame).unwrap())
        .await
        .unwrap();
}

fn ran(r: &Rig, id: &ThreadId) -> usize {
    r.fake.turn_texts(id).len()
}

async fn message(r: &Rig, to: &ThreadId, from: &ThreadId, text: &str) -> Result<(), String> {
    let input = crate::core::actor::NewInput {
        sender_thread_id: Some(from.clone()),
        ..crate::core::actor::NewInput::system(text.to_owned(), text.to_owned())
    };
    ask(&r.host, to, |tx| Msg::Input(input, tx))
        .await
        .map(|_| ())
        .map_err(|refusal| refusal.message)
}

async fn switch(r: &Rig, id: &ThreadId, defer: bool) -> Result<(), crate::core::actor::Refusal> {
    let mut selection = r.host.inner.store.card(id).unwrap().engine.model_selection;
    selection.model = format!("another-model-{defer}");
    ask(&r.host, id, |reply| Msg::SwitchProvider {
        selection,
        defer_if_busy: defer,
        runtime_mode: None,
        follow_up_mode: None,
        reply,
    })
    .await
    .map(|_| ())
}

#[tokio::test(flavor = "multi_thread")]
async fn full_access_sends_steers_compacts_and_switches_whatever_the_chat_holds() {
    let r = rig(None).await;
    let id = in_mode(
        &r,
        "thr_full",
        &["gmail", "google-drive"],
        RuntimeMode::FullAccess,
    );
    for provider in PROVIDERS {
        assert_eq!(
            r.host.thread_transfer_refusal(&id, &to(provider)),
            None,
            "{provider}"
        );
        assert!(r.host.may_send_thread_to(&id, &to(provider)), "{provider}");
        assert!(
            r.host.may_review_call(&id, "gmail", &to(provider)),
            "{provider}"
        );
    }
    for defer in [false, true] {
        switch(&r, &id, defer).await.unwrap();
    }
    send(&r.host, &id, "one", "followup").await;
    until("the turn runs", || ran(&r, &id) == 1).await;
    send(&r.host, &id, "two", "steer").await;
    until("the steer arrives", || {
        r.fake.calls().iter().any(|call| {
            matches!(call, crate::engine::fake::FakeCall::Steer { thread_id, .. } if thread_id == &id)
        })
    })
    .await;

    let compacts = in_mode(&r, "thr_compact", &["gmail"], RuntimeMode::FullAccess);
    let frame = json!({
        "type": "send_input", "reqId": "c", "clientRequestId": "c", "threadId": compacts,
        "text": "/compact", "mode": "followup"
    });
    r.host
        .command(serde_json::from_value(frame).unwrap())
        .await
        .unwrap();
    until("the compaction reaches the engine", || {
        r.fake.turn_attempts().iter().any(|(id, _)| id == &compacts)
    })
    .await;
    r.host.shutdown().await;
}

/// The mark is still written, so turning the check on later works on what really came in.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_reads_and_receives_everything_and_is_marked() {
    let r = rig(None).await;
    let mail = in_mode(&r, "thr_mail", &["gmail"], RuntimeMode::FullAccess);
    let id = in_mode(&r, "thr_reader", &[], RuntimeMode::FullAccess);
    send(&r.host, &id, "one", "followup").await;
    until("the turn runs", || ran(&r, &id) == 1).await;
    let list = json!({"bots": [{"threadId": mail, "title": "Mail from Ann", "latestAnswerExcerpt": "Dear Ann"}]});
    let me = ResultReader::Thread(&id);
    let read = r
        .host
        .screen_tool_result(me, "bot.list", &json!({}), list.clone())
        .await;
    assert_eq!(read, list);
    assert_eq!(r.host.workspace_data_of(&id), Ok(set(&["gmail"])));

    // A connector call of the running model.
    let drive = set(&["google-drive"]);
    assert_eq!(r.host.running_model_refusal(&id, &drive, true), None);
    assert_eq!(
        r.host.workspace_data_of(&id),
        Ok(set(&["gmail", "google-drive"]))
    );

    let other = in_mode(&r, "thr_other", &[], RuntimeMode::FullAccess);
    message(&r, &other, &mail, "words of a mail").await.unwrap();
    until("the message runs", || ran(&r, &other) == 1).await;
    assert_eq!(r.host.workspace_data_of(&other), Ok(set(&["gmail"])));
    r.host.shutdown().await;
}

/// What the peer client asks before it writes a request, and what a peer's agent gets to read.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_text_goes_to_another_machine() {
    let r = rig(None).await;
    let full = in_mode(&r, "thr_full", &["gmail"], RuntimeMode::FullAccess);
    let auto = in_mode(&r, "thr_auto", &["gmail"], RuntimeMode::Auto);
    let stays = |id: &ThreadId| r.host.inner.mesh.remote_dispatch().keeps_text_here(id);
    assert!(!stays(&full));
    assert!(stays(&auto));
    let page = |id: &ThreadId| json!({"thread": {"id": id, "title": "Mail from Ann"}});
    let ask = async |id: &ThreadId| {
        let args = json!({"threadId": id});
        r.host
            .screen_tool_result(ResultReader::OtherMachine, "thread.read", &args, page(id))
            .await
    };
    assert_eq!(ask(&full).await, page(&full));
    assert!(ask(&auto).await["withheld"].is_object());
    opt_in(&r, true).await;
    assert!(stays(&full));
    assert!(ask(&full).await["withheld"].is_object());
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_the_check_on_applies_it_to_full_access_and_ends_refused_runs() {
    let r = rig(None).await;
    let id = in_mode(&r, "thr_full", &["gmail"], RuntimeMode::FullAccess);
    let plain = in_mode(&r, "thr_plain", &[], RuntimeMode::FullAccess);
    for id in [&id, &plain] {
        open_turn(&r, id).await;
    }
    opt_in(&r, true).await;
    until("the refused run is stopped", || !running(&r, &id)).await;
    assert!(running(&r, &plain), "an ordinary run goes on");
    for provider in PROVIDERS {
        assert!(
            r.host.thread_transfer_refusal(&id, &to(provider)).is_some(),
            "{provider}"
        );
    }
    let refused = switch(&r, &id, false).await.unwrap_err();
    let details = refused.details.expect("the client can tell why");
    assert_eq!(
        details["googleAiTransfer"],
        goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_REQUIRED
    );
    assert_eq!(details["connectors"], json!(["gmail"]));
    assert_eq!(details["providerInstanceId"], "codex");
    assert!(refused.message.contains("Gmail"), "{}", refused.message);
    consent(&r.host, "gmail", true);
    switch(&r, &id, false).await.unwrap();

    consent(&r.host, "gmail", false);
    opt_in(&r, false).await;
    assert_eq!(r.host.thread_transfer_refusal(&id, &to("grok")), None);
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_full_access_ends_a_run_that_is_now_refused() {
    let r = rig(None).await;
    let id = in_mode(&r, "thr_full", &["gmail"], RuntimeMode::FullAccess);
    let plain = in_mode(&r, "thr_plain", &[], RuntimeMode::FullAccess);
    for id in [&id, &plain] {
        open_turn(&r, id).await;
    }
    for id in [&id, &plain] {
        let changed = ThreadChanged {
            runtime_mode: Some(RuntimeMode::ApprovalRequired),
            ..Default::default()
        };
        let line = LogEvent::ThreadChanged(Box::new(changed));
        r.host.append(id, vec![line]).unwrap();
    }
    until("the refused run is stopped", || !running(&r, &id)).await;
    assert!(running(&r, &plain), "an ordinary run goes on");
    r.host.shutdown().await;
}

/// The engine took the turn and has not said yet that it started: there is no active run to see.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_has_not_started_yet_is_ended_as_well() {
    for leaves in [false, true] {
        let r = rig(None).await;
        r.fake.set_script(crate::engine::fake::FakeScript {
            auto_finish: false,
            skip_turn_started: true,
            ..Default::default()
        });
        let id = in_mode(&r, "thr_full", &["gmail"], RuntimeMode::FullAccess);
        let plain = in_mode(&r, "thr_plain", &[], RuntimeMode::FullAccess);
        let waits = |id: &ThreadId| {
            (r.host.runtime_of(id)).is_some_and(|rt| {
                rt.active_run.is_none() && rt.start_gate.is_some() && rt.pending_start.is_none()
            })
        };
        for id in [&id, &plain] {
            send(&r.host, id, id.as_str(), "followup").await;
            until("the engine has the turn", || ran(&r, id) == 1 && waits(id)).await;
        }
        if leaves {
            for id in [&id, &plain] {
                let changed = ThreadChanged {
                    runtime_mode: Some(RuntimeMode::ApprovalRequired),
                    ..Default::default()
                };
                let line = LogEvent::ThreadChanged(Box::new(changed));
                r.host.append(id, vec![line]).unwrap();
            }
        } else {
            opt_in(&r, true).await;
        }
        let ended = |id: &ThreadId| {
            let lines = r.host.inner.store.read_after(id, 0).unwrap();
            (lines.iter()).any(|line| matches!(line.event, LogEvent::RunFinished(_)))
        };
        until("the refused turn is ended", || ended(&id)).await;
        assert!(waits(&plain) && !ended(&plain), "an ordinary turn goes on");
        r.host.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_other_mode_keeps_the_check() {
    let r = rig(None).await;
    let modes = [
        RuntimeMode::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
    ];
    let free = in_mode(&r, "thr_free", &[], RuntimeMode::FullAccess);
    for (at, mode) in modes.into_iter().enumerate() {
        let id = in_mode(&r, &format!("thr_{at}"), &["gmail"], mode.clone());
        for provider in PROVIDERS {
            assert!(
                r.host.thread_transfer_refusal(&id, &to(provider)).is_some(),
                "{mode:?} {provider}"
            );
        }
        assert!(switch(&r, &id, false).await.is_err(), "{mode:?}");
        assert!(r.host.routine_text_refusal(&id).is_some(), "{mode:?}");
        // Its text does not get out through a chat in full access either.
        assert!(
            message(&r, &free, &id, "words of a mail").await.is_err(),
            "{mode:?}"
        );
    }
    assert_eq!(r.host.workspace_data_of(&free), Ok(set(&[])));

    // Data from full access is stopped by the receiver's own mode.
    let mail = in_mode(&r, "thr_mail", &["gmail"], RuntimeMode::FullAccess);
    let auto = in_mode(&r, "thr_auto", &[], RuntimeMode::Auto);
    assert!(message(&r, &auto, &mail, "words of a mail").await.is_err());
    assert!(matches!(
        r.host.admit_into_thread(&auto, [&mail]),
        Err(TransferRefusal::ConsentRequired { .. })
    ));
    assert!(r.host.routine_text_refusal(&mail).is_none());
    r.host.shutdown().await;
}

fn lines(host: &Host, id: &ThreadId) -> usize {
    host.inner.store.read_after(id, 0).unwrap().len()
}

fn at(second: u32) -> String {
    format!("2026-12-23T00:00:{second:02}Z")
}

/// An older host's threads, with lines at chosen times.
struct Old {
    dir: tempfile::TempDir,
    host: Host,
    log: Arc<crate::store::LaneAStore>,
}

fn old() -> Old {
    let dir = tempfile::tempdir().unwrap();
    let log = Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
    let store: Arc<dyn crate::store::ThreadStore> = log.clone();
    let opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = crate::engine::fake::FakeEngine::new(Default::default());
    let stalls = crate::stall::StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, Arc::new(fake), stalls).unwrap();
    Old { dir, host, log }
}

impl Old {
    fn set_mode(&self, id: &ThreadId, mode: RuntimeMode) {
        let changed = ThreadChanged {
            runtime_mode: Some(mode),
            ..Default::default()
        };
        self.host
            .append(id, vec![LogEvent::ThreadChanged(Box::new(changed))])
            .unwrap();
    }

    fn thread(
        &self,
        name: &str,
        edit: impl FnOnce(&mut goat2_contracts::ThreadCreated),
    ) -> ThreadId {
        let id = ThreadId::from(name);
        let mut record = crate::test_store::created();
        record.kind = ThreadKind::User;
        edit(&mut record);
        self.log
            .raw_store()
            .create_thread_at(Some(id.clone()), record, &at(0))
            .unwrap();
        id
    }

    fn write(&self, id: &ThreadId, second: u32, events: Vec<Value>) {
        let events = events
            .into_iter()
            .map(|event| serde_json::from_value(event).unwrap())
            .collect();
        self.log
            .raw_store()
            .append_at(id, events, &at(second))
            .unwrap();
    }

    fn deliver(&self, from: &ThreadId, to: &ThreadId, second: u32) {
        let key = format!("in_{from}_{second}");
        self.write(
            to,
            second,
            vec![json!({
                "type": "input.accepted", "inputId": key, "clientRequestId": key,
                "from": {"kind": "system"}, "mode": "followup", "text": "ready",
                "senderThreadId": from, "createdBy": "agent", "creationSource": "mcp"
            })],
        );
    }

    /// A tool call of a run that began at `run`, called at `started` and logged at `second`.
    fn call(&self, id: &ThreadId, tool: &str, input: Value, [run, started, second]: [u32; 3]) {
        let run_id = format!("run_{id}_{run}_{second}");
        self.write(
            id,
            run,
            vec![json!({
                "type": "run.started", "runId": run_id, "inputIds": [], "generation": 1
            })],
        );
        self.write(
            id,
            second,
            vec![json!({
                "type": "item.completed", "runId": run_id,
                "item": {
                    "id": format!("item_{second}"), "threadId": id, "runId": run_id,
                    "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                    "parentItemId": null, "ordinal": 1, "status": "completed", "title": null,
                    "startedAt": at(started), "completedAt": at(second), "updatedAt": at(second),
                    "type": "dynamic_tool", "toolName": tool, "input": input
                }
            })],
        );
    }

    fn drive(&self, id: &ThreadId, times: [u32; 3]) {
        self.call(
            id,
            "mcp__google-drive_goat__get_file_metadata",
            json!({}),
            times,
        );
    }

    fn held(&self, id: &ThreadId) -> WorkspaceSet {
        self.host.workspace_data_of(id).unwrap()
    }
}

#[test]
fn a_later_call_of_a_sender_does_not_mark_an_earlier_message() {
    let o = old();
    let [a, b, c, d] = ["thr_a", "thr_b", "thr_c", "thr_d"].map(|name| o.thread(name, |_| {}));
    o.deliver(&a, &b, 1);
    o.deliver(&b, &c, 2);
    o.drive(&a, [3, 3, 4]);
    // The sender is looked through first, so its saved answer is there too.
    assert_eq!(o.held(&a), set(&["google-drive"]));
    assert_eq!(o.held(&c), set(&[]));
    // A message after the call brings it, through another chat too.
    o.deliver(&a, &b, 5);
    o.deliver(&b, &d, 6);
    assert_eq!(o.held(&d), set(&["google-drive"]));
}

#[test]
fn a_call_before_the_message_marks_every_chat_it_reaches() {
    let o = old();
    let [a, b, c] = ["thr_a", "thr_b", "thr_c"].map(|name| o.thread(name, |_| {}));
    o.drive(&a, [1, 1, 2]);
    o.deliver(&a, &b, 3);
    o.deliver(&b, &c, 4);
    assert_eq!(o.held(&c), set(&["google-drive"]));
}

#[test]
fn a_call_counts_from_when_it_began() {
    let o = old();
    let [a, b, c, tied] = ["thr_a", "thr_b", "thr_c", "thr_tied"].map(|n| o.thread(n, |_| {}));
    // One long run: a message, then a call. The call began after the message left.
    o.deliver(&a, &b, 2);
    o.deliver(&a, &tied, 3);
    o.drive(&a, [1, 3, 4]);
    assert_eq!(o.held(&b), set(&[]));
    assert_eq!(
        o.held(&tied),
        set(&["google-drive"]),
        "the same moment says nothing"
    );
    // A call that was running when the message left may have been answered already.
    let d = o.thread("thr_d", |_| {});
    o.drive(&d, [1, 1, 5]);
    o.deliver(&d, &c, 3);
    assert_eq!(o.held(&c), set(&["google-drive"]));
}

#[test]
fn a_parents_later_call_does_not_mark_a_child_made_before() {
    let o = old();
    let parent = o.thread("thr_parent", |_| {});
    let child = |name: &str| {
        let parent = goat2_contracts::ParentRef::new(parent.clone(), "item".into());
        o.thread(name, |record| record.parent = Some(parent))
    };
    let early = child("thr_early");
    o.drive(&parent, [2, 2, 3]);
    assert_eq!(o.held(&early), set(&[]));
    // It read the parent's words afterwards.
    let reader = child("thr_reader");
    let input = json!({"path": "thread.read", "args": {"threadId": parent}});
    o.call(&reader, "mcp__goat__goat_call", input, [4, 4, 5]);
    assert_eq!(o.held(&reader), set(&["google-drive"]));
    // A message to the parent brings nothing back.
    let sender = child("thr_sender");
    let input = json!({"path": "thread.send", "args": {"threadId": parent, "text": "done"}});
    o.call(&sender, "mcp__goat__goat_call", input, [4, 4, 5]);
    assert_eq!(o.held(&sender), set(&[]));
}

#[test]
fn a_log_that_does_not_explain_its_mark_is_not_narrowed() {
    let o = old();
    // Nothing left in the sender's log explains its mark.
    let [c, d] = ["thr_c", "thr_d"].map(|name| o.thread(name, |_| {}));
    o.deliver(&c, &d, 1);
    o.mark(&c, &["gmail"], 3);
    assert_eq!(o.held(&d), set(&["gmail"]));
}

#[test]
fn an_arrival_in_an_older_chat_outlives_a_look_that_began_before_it() {
    let o = old();
    let a = o.thread("thr_a", |_| {});
    o.host.note_workspace_data(&a, &set(&["gmail"])).unwrap();
    // The answer of a look that read the log before the arrival was written.
    let empty = LogEvent::GoogleWorkspaceData(goat2_contracts::GoogleWorkspaceData {
        history_checked: true,
        ..Default::default()
    });
    o.host.append(&a, vec![empty]).unwrap();
    assert_eq!(o.held(&a), set(&["gmail"]));
}

#[test]
fn full_access_goes_on_from_a_chat_that_cannot_be_looked_through() {
    let o = old();
    let [a, b] = ["thr_a", "thr_b"].map(|name| o.thread(name, |_| {}));
    o.set_mode(&a, RuntimeMode::FullAccess);
    o.set_mode(&b, RuntimeMode::ApprovalRequired);
    for id in [&a, &b] {
        let log = o.dir.path().join("threads").join(id.as_str());
        std::fs::write(log.join("goat.jsonl"), "not a log\n").unwrap();
    }
    let every = WORKSPACE_CONNECTORS.map(str::to_owned).into();
    let made = |from| o.host.inherited_workspace_data([from]);
    assert_eq!(
        made(&a).map(|held| held.into_iter().collect::<WorkspaceSet>()),
        Ok(every)
    );
    assert_eq!(made(&b), Err(TaintUnavailable));
}

impl Old {
    /// The answer an older build saved.
    fn mark(&self, id: &ThreadId, connectors: &[&str], second: u32) {
        self.write(
            id,
            second,
            vec![json!({
                "type": "google_workspace.data", "connectors": connectors, "historyChecked": true
            })],
        );
    }

    fn review(
        &self,
        id: &ThreadId,
        clear: &[&str],
        accept_unproven: bool,
    ) -> Result<Vec<(String, Basis)>, WorkspaceMarkError> {
        let request = GoogleWorkspaceMarkReviewRequest {
            thread_id: id.clone(),
            clear: clear.iter().map(|c| (*c).to_owned()).collect(),
            accept_unproven,
        };
        let review = self.host.review_workspace_mark(&request)?;
        Ok((review.findings.into_iter())
            .map(|finding| (finding.connector_id, finding.basis))
            .collect())
    }
}

fn found(findings: &[(&str, Basis)]) -> Vec<(String, Basis)> {
    (findings.iter())
        .map(|(connector, basis)| ((*connector).to_owned(), *basis))
        .collect()
}

/// #7644: a chat an older build marked because another chat used Drive after writing to it.
#[test]
fn a_person_clears_a_false_mark_and_the_log_keeps_both_lines() {
    let o = old();
    let [a, b, c] = ["thr_a", "thr_b", "thr_c"].map(|name| o.thread(name, |_| {}));
    o.deliver(&a, &b, 1);
    o.deliver(&b, &c, 2);
    o.drive(&a, [3, 3, 4]);
    // The older build marked all three, each from the other's saved answer.
    for id in [&a, &b, &c] {
        o.mark(id, &["google-drive"], 5);
    }
    assert_eq!(o.held(&c), set(&["google-drive"]));
    assert_eq!(o.host.workspace_marks().len(), 3);
    let not_found = found(&[("google-drive", Basis::NotFound)]);
    assert_eq!(o.review(&c, &[], false), Ok(not_found.clone()));
    assert_eq!(o.held(&c), set(&["google-drive"]), "looking clears nothing");
    assert_eq!(o.review(&c, &["google-drive"], false), Ok(vec![]));
    assert_eq!(o.held(&c), set(&[]));
    let log = o.host.inner.store.read_after(&c, 0).unwrap();
    let lines: Vec<_> = (log.iter())
        .filter_map(|line| match &line.event {
            LogEvent::GoogleWorkspaceData(data) => Some((&data.connectors, &data.cleared)),
            _ => None,
        })
        .collect();
    let drive = vec!["google-drive".to_owned()];
    assert_eq!(lines, [(&drive, &vec![]), (&vec![], &drive)]);
    assert_eq!(o.review(&b, &["google-drive"], false), Ok(vec![]));

    // The chat that used Drive keeps its mark, and what it sends now marks again.
    assert!(matches!(
        o.review(&a, &["google-drive"], true),
        Err(WorkspaceMarkError::Kept(_))
    ));
    o.host
        .note_workspace_data(&c, &set(&["google-drive"]))
        .unwrap();
    assert_eq!(o.held(&c), set(&["google-drive"]));
    assert_eq!(
        o.review(&c, &[], false),
        Ok(found(&[("google-drive", Basis::UsedHere)]))
    );
}

#[test]
fn a_true_mark_is_not_cleared() {
    let o = old();
    let [a, b] = ["thr_a", "thr_b"].map(|name| o.thread(name, |_| {}));
    o.drive(&a, [1, 1, 2]);
    o.deliver(&a, &b, 3);
    o.mark(&b, &["google-drive"], 4);
    let review = o
        .host
        .review_workspace_mark(&GoogleWorkspaceMarkReviewRequest {
            thread_id: b.clone(),
            clear: vec!["google-drive".into()],
            accept_unproven: true,
        });
    let Err(WorkspaceMarkError::Kept(review)) = review else {
        panic!("the mark was cleared: {review:?}");
    };
    assert_eq!(review.findings[0].basis, Basis::Received);
    assert_eq!(review.findings[0].source_thread_id, Some(a.clone()));
    assert_eq!(o.held(&b), set(&["google-drive"]));

    // One connector that is true keeps the other one too: the person decides again.
    o.mark(&b, &["gmail"], 5);
    assert!(o.review(&b, &["gmail", "google-drive"], true).is_err());
    assert_eq!(o.held(&b), set(&["gmail", "google-drive"]));
    let gone = ThreadId::from("thr_gone");
    assert_eq!(
        o.review(&gone, &[], false),
        Err(WorkspaceMarkError::UnknownThread)
    );
}

/// Data can come in while the false mark already names its connector.
#[test]
fn data_that_arrives_under_a_false_mark_makes_it_true() {
    let o = old();
    let [a, b] = ["thr_a", "thr_b"].map(|name| o.thread(name, |_| {}));
    o.deliver(&a, &b, 1);
    o.drive(&a, [2, 2, 3]);
    o.mark(&b, &["google-drive"], 4);
    o.host
        .note_workspace_data(&b, &set(&["google-drive"]))
        .unwrap();
    let written = lines(&o.host, &b);
    o.host
        .note_workspace_data(&b, &set(&["google-drive"]))
        .unwrap();
    assert_eq!(
        lines(&o.host, &b),
        written,
        "the second arrival says nothing new"
    );
    assert!(o.review(&b, &["google-drive"], true).is_err());

    // The words of a marked chat it read count too, also under a build that wrote no line for them.
    let c = o.thread("thr_c", |_| {});
    let input = json!({"threadId": a});
    o.call(&c, "goat_thread_read", input, [5, 5, 6]);
    o.mark(&c, &["google-drive"], 7);
    assert!(o.review(&c, &["google-drive"], true).is_err());
}

#[test]
fn a_mark_nothing_explains_needs_the_persons_word() {
    let o = old();
    let id = o.thread("thr_a", |_| {});
    o.mark(&id, &["gmail"], 1);
    assert_eq!(
        o.review(&id, &[], false),
        Ok(found(&[("gmail", Basis::Unproven)]))
    );
    assert!(matches!(
        o.review(&id, &["gmail"], false),
        Err(WorkspaceMarkError::Kept(_))
    ));
    assert_eq!(o.held(&id), set(&["gmail"]));
    assert_eq!(o.review(&id, &["gmail"], true), Ok(vec![]));
    assert_eq!(o.held(&id), set(&[]));
}

/// A chat made from a wrongly marked one starts with its mark.
#[test]
fn a_mark_a_chat_was_created_with_is_looked_at_as_well() {
    let o = old();
    let [a, b] = ["thr_a", "thr_b"].map(|name| o.thread(name, |_| {}));
    o.deliver(&a, &b, 1);
    o.drive(&a, [2, 2, 3]);
    o.mark(&b, &["google-drive"], 4);
    let child = o.thread("thr_child", |record| {
        record.parent = Some(goat2_contracts::ParentRef::new(b.clone(), "item".into()));
        record.google_workspace_connectors = Some(vec!["google-drive".into()]);
    });
    assert_eq!(o.review(&child, &["google-drive"], false), Ok(vec![]));
    assert_eq!(o.held(&child), set(&[]));
}

/// What a wrongly marked chat passed on is as false as its mark, and stays looked at that way.
#[test]
fn a_mark_passed_on_is_judged_by_the_chat_it_came_from() {
    let o = old();
    let [a, b] = ["thr_a", "thr_b"].map(|name| o.thread(name, |_| {}));
    let new = |name: &str| {
        o.thread(name, |record| {
            record.google_workspace_connectors = Some(vec![])
        })
    };
    let [c, d] = [new("thr_c"), new("thr_d")];
    o.deliver(&a, &b, 1);
    o.drive(&a, [2, 2, 3]);
    o.mark(&b, &["google-drive"], 4);
    for id in [&c, &d] {
        o.set_mode(id, RuntimeMode::FullAccess);
        o.host.admit_into_thread(id, [&b]).unwrap();
        assert_eq!(o.held(id), set(&["google-drive"]));
    }
    let written = lines(&o.host, &c);
    o.host.admit_into_thread(&c, [&b]).unwrap();
    assert_eq!(
        lines(&o.host, &c),
        written,
        "the same source says nothing new"
    );
    assert_eq!(o.review(&c, &["google-drive"], false), Ok(vec![]));

    // The source really gets such data, and only then writes again.
    o.host
        .note_workspace_data(&b, &set(&["google-drive"]))
        .unwrap();
    o.host.admit_into_thread(&d, [&b]).unwrap();
    let kept = o.review(&d, &["google-drive"], true);
    let Err(WorkspaceMarkError::Kept(review)) = kept else {
        panic!("the mark was cleared: {kept:?}");
    };
    assert_eq!(review.findings[0].source_thread_id, Some(b));
}
