//! Lane W2-B12: a typed "yes"/"no" answers the one approval card through the real command path.
//! The owner's local app and an owner phone answer it once; any other caller (MCP, another
//! machine, tests through `Host::command`) is refused; a swapped card or a non-word changes nothing.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use goat2_contracts::{
    ChatApprovalTargetBinding, ClientFrame, LogEvent, ModelSelection, RequestId, RequestKind,
    RequestOpened, RequestOutcome, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host_ports::api::WsHost;

use crate::core::commands::{NewThread, create_thread};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use goat2_host_ports::core::chat_approval::{CARD_CHANGED, binding_for};

fn host() -> (tempfile::TempDir, Host, ThreadId) {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Chat approval".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
                interaction_mode: None,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    (dir, host, card.id)
}

fn open_approval(host: &Host, thread: &ThreadId, id: &str, summary: &str) -> RequestOpened {
    host.append(
        thread,
        vec![LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: RequestId::new(id.to_owned()),
            run_id: None,
            item_id: None,
            kind: RequestKind::Approval,
            summary: summary.to_owned(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })],
    )
    .unwrap();
    open_requests(host, thread)
        .into_iter()
        .find(|r| r.request_id.as_str() == id)
        .expect("the fold lists the opened request")
}

fn open_requests(host: &Host, thread: &ThreadId) -> Vec<RequestOpened> {
    host.inner
        .store
        .fold(thread)
        .map(|f| f.open_requests)
        .unwrap_or_default()
}

fn log(host: &Host, thread: &ThreadId) -> Vec<LogEvent> {
    host.inner
        .store
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .map(|l| l.event)
        .collect()
}

fn resolutions(host: &Host, thread: &ThreadId) -> Vec<(String, RequestOutcome)> {
    log(host, thread)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RequestResolved(r) => Some((r.request_id.as_str().to_owned(), r.outcome)),
            _ => None,
        })
        .collect()
}

fn inputs(host: &Host, thread: &ThreadId) -> usize {
    log(host, thread)
        .iter()
        .filter(|e| matches!(e, LogEvent::InputAccepted(_)))
        .count()
}

fn frame(
    thread: &ThreadId,
    key: &str,
    text: &str,
    binding: ChatApprovalTargetBinding,
) -> ClientFrame {
    ClientFrame::SendChatApproval {
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        text: text.into(),
        chat_approval_binding: binding,
    }
}

fn alive() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(true))
}

#[tokio::test]
async fn owner_app_yes_answers_the_card_once_without_a_turn() {
    let (_dir, host, thread) = host();
    let shown = open_approval(&host, &thread, "req_yes", "Run cargo test in the workspace");
    let binding = binding_for(&shown).expect("binding");

    // Not from a UI connection (MCP, another machine, Host::command): refused, nothing answered.
    let err = host
        .command(frame(&thread, "k0", "yes", binding.clone()))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_allowed", "{err:?}");
    assert_eq!(open_requests(&host, &thread).len(), 1);

    // A non-word from the owner app: a normal message is the client's job; nothing answered.
    let err = host
        .command_from_connection(
            7,
            alive(),
            frame(&thread, "k1", "yes please", binding.clone()),
        )
        .await
        .unwrap_err();
    assert_eq!(err.reason, "invalid_params", "{err:?}");
    assert_eq!(open_requests(&host, &thread).len(), 1);

    // The owner's local app: accepted once.
    let value = host
        .command_from_connection(7, alive(), frame(&thread, "k2", " Yes! ", binding.clone()))
        .await
        .expect("accepted");
    assert_eq!(value.request_id.as_ref(), Some(&shown.request_id));
    assert!(open_requests(&host, &thread).is_empty());
    assert_eq!(
        resolutions(&host, &thread),
        vec![("req_yes".to_owned(), RequestOutcome::Accept)]
    );
    // No input admitted, so no turn.
    assert_eq!(inputs(&host, &thread), 0);

    // A second "yes" with the same binding (new key) answers nothing more.
    let err = host
        .command_from_connection(7, alive(), frame(&thread, "k3", "yes", binding))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");
    assert_eq!(err.message, CARD_CHANGED);
    assert_eq!(resolutions(&host, &thread).len(), 1);
}

#[tokio::test]
async fn swapped_card_is_never_answered() {
    let (_dir, host, thread) = host();
    let shown = open_approval(&host, &thread, "req_a", "Run the formatter");
    let binding = binding_for(&shown).expect("binding");
    // The shown card closes and a new one with the same text opens before the send arrives.
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: "cancel-a".into(),
        thread_id: thread.clone(),
        request_id: shown.request_id.clone(),
        outcome: RequestOutcome::Cancel,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
    open_approval(&host, &thread, "req_b", "Run the formatter");
    let err = host
        .command_from_connection(3, alive(), frame(&thread, "swap", "승인", binding))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");
    assert_eq!(err.message, CARD_CHANGED);
    let open = open_requests(&host, &thread);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].request_id.as_str(), "req_b");
    assert_eq!(
        resolutions(&host, &thread),
        vec![("req_a".to_owned(), RequestOutcome::Cancel)]
    );
}

#[tokio::test]
async fn two_open_cards_and_ineligible_cards_need_a_tap() {
    let (_dir, host, thread) = host();
    let first = open_approval(&host, &thread, "req_1", "Run the linter");
    let binding = binding_for(&first).expect("binding");
    open_approval(&host, &thread, "req_2", "Run the tests");
    let err = host
        .command_from_connection(3, alive(), frame(&thread, "two", "yes", binding))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");
    assert_eq!(open_requests(&host, &thread).len(), 2);

    let (_dir2, host2, thread2) = self::host();
    let person_only = open_approval(
        &host2,
        &thread2,
        "req_po",
        "Change setting enableComputerScreenCapture to true",
    );
    let err = host2
        .command_from_connection(
            3,
            alive(),
            frame(&thread2, "po", "yes", binding_for(&person_only).unwrap()),
        )
        .await
        .unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");
    assert_eq!(open_requests(&host2, &thread2).len(), 1);
}

#[tokio::test]
async fn owner_phone_no_declines_once() {
    let (_dir, host, thread) = host();
    let shown = open_approval(&host, &thread, "req_no", "Push the branch");
    let binding = binding_for(&shown).expect("binding");
    host.command_from_phone_connection(9, alive(), frame(&thread, "p1", "거절", binding))
        .await
        .expect("declined");
    assert_eq!(
        resolutions(&host, &thread),
        vec![("req_no".to_owned(), RequestOutcome::Decline)]
    );
    assert_eq!(inputs(&host, &thread), 0);
}

#[tokio::test]
async fn an_agent_or_remote_write_on_a_ui_task_is_not_person_typed() {
    // Gate 1a is independent of the session gate: inside another machine's write the command
    // rides the local UI connection (gate 1b would pass) but is not the person's input.
    let (_dir, host, thread) = host();
    let shown = open_approval(&host, &thread, "req_remote", "Run the formatter");
    let binding = binding_for(&shown).expect("binding");
    let err = goat2_host_ports::remote_symmetry::with_call_ceiling(
        goat2_contracts::RuntimeMode::FullAccess,
        host.command_from_connection(5, alive(), frame(&thread, "remote", "yes", binding.clone())),
    )
    .await
    .unwrap_err();
    assert_eq!(err.reason, "not_allowed", "{err:?}");
    assert_eq!(open_requests(&host, &thread).len(), 1);
    assert!(resolutions(&host, &thread).is_empty());
    // The same frame on the plain UI task answers it.
    host.command_from_connection(5, alive(), frame(&thread, "local", "yes", binding))
        .await
        .expect("accepted");
    assert_eq!(resolutions(&host, &thread).len(), 1);
}

#[test]
fn input_provenance_reads_the_command_path() {
    use goat2_host_ports::core::chat_approval::input_provenance;
    let ui = input_provenance(true, false);
    assert_eq!(ui.source, goat2_contracts::InputSource::User);
    assert_eq!(ui.created_by, None);
    assert_eq!(
        ui.creation_source,
        Some(goat2_contracts::CreationSource::Web)
    );
    let phone = input_provenance(true, true);
    assert_eq!(
        phone.creation_source,
        Some(goat2_contracts::CreationSource::Mobile)
    );
    let other = input_provenance(false, false);
    assert_eq!(other.source, goat2_contracts::InputSource::System);
}

/// Opens an engine (or agent) approval inside a run on the test's general user thread.
fn open_in_run(
    host: &Host,
    thread: &ThreadId,
    id: &str,
    run: &str,
    summary: &str,
    origin: goat2_contracts::RequestOrigin,
) -> RequestOpened {
    let mut opened = open_approval_shape(id, summary);
    opened.run_id = Some(goat2_contracts::RunId::new(run.to_owned()));
    opened.origin = Some(origin);
    host.append(thread, vec![LogEvent::RequestOpened(opened)])
        .unwrap();
    open_requests(host, thread)
        .into_iter()
        .find(|r| r.request_id.as_str() == id)
        .expect("the fold lists the opened request")
}

fn open_approval_shape(id: &str, summary: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: None,
        computer_use_app: None,
        request_id: RequestId::new(id.to_owned()),
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.to_owned(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

fn decline_on_card(thread: &ThreadId, id: &RequestId) -> ClientFrame {
    ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: format!("card-{id}"),
        thread_id: thread.clone(),
        request_id: id.clone(),
        outcome: RequestOutcome::Decline,
        text: None,
        answers: None,
        option_id: None,
    }
}

#[tokio::test]
async fn a_general_thread_answers_an_engine_approval_in_its_run_from_chat() {
    // The test host's thread is a plain user thread (ThreadKind::User, no bot).
    let (_dir, host, thread) = host();
    let shown = open_in_run(
        &host,
        &thread,
        "req_gen",
        "run_g",
        "Run cargo test in the workspace",
        goat2_contracts::RequestOrigin::Engine,
    );
    host.command_from_connection(
        4,
        alive(),
        frame(&thread, "gen", "승인", binding_for(&shown).unwrap()),
    )
    .await
    .expect("answered from chat");
    assert_eq!(
        resolutions(&host, &thread),
        vec![("req_gen".to_owned(), RequestOutcome::Accept)]
    );
    assert_eq!(inputs(&host, &thread), 0);
}

#[tokio::test]
async fn after_a_decline_in_the_run_the_next_card_needs_a_tap() {
    let (_dir, host, thread) = host();
    let first = open_in_run(
        &host,
        &thread,
        "req_d1",
        "run_d",
        "Push the branch",
        goat2_contracts::RequestOrigin::Engine,
    );
    // The person declines the first card on the card itself.
    host.command(decline_on_card(&thread, &first.request_id))
        .await
        .unwrap();
    // The agent asks again in the same run under other words: chat cannot answer it.
    let again = open_in_run(
        &host,
        &thread,
        "req_d2",
        "run_d",
        "Push the branch to a new remote",
        goat2_contracts::RequestOrigin::Engine,
    );
    for (key, word) in [("d-yes", "yes"), ("d-ok", "승인"), ("d-no", "no")] {
        let err = host
            .command_from_connection(
                4,
                alive(),
                frame(&thread, key, word, binding_for(&again).unwrap()),
            )
            .await
            .unwrap_err();
        assert_eq!(err.message, CARD_CHANGED, "{word}");
    }
    assert_eq!(open_requests(&host, &thread).len(), 1);
    assert_eq!(
        resolutions(&host, &thread),
        vec![("req_d1".to_owned(), RequestOutcome::Decline)]
    );
    // A card in another run is unaffected.
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: "cancel-d2".into(),
        thread_id: thread.clone(),
        request_id: again.request_id.clone(),
        outcome: RequestOutcome::Cancel,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
    let other = open_in_run(
        &host,
        &thread,
        "req_e1",
        "run_e",
        "Push the branch",
        goat2_contracts::RequestOrigin::Engine,
    );
    host.command_from_connection(
        4,
        alive(),
        frame(&thread, "e-yes", "yes", binding_for(&other).unwrap()),
    )
    .await
    .expect("another run's card is answered");
}

#[tokio::test]
async fn an_agents_request_ask_approval_needs_a_tap() {
    let (_dir, host, thread) = host();
    let ask = open_in_run(
        &host,
        &thread,
        "req_ask",
        "run_a",
        "Ship the release now?",
        goat2_contracts::RequestOrigin::Agent,
    );
    let err = host
        .command_from_connection(
            4,
            alive(),
            frame(&thread, "ask", "yes", binding_for(&ask).unwrap()),
        )
        .await
        .unwrap_err();
    assert_eq!(err.message, CARD_CHANGED);
    assert_eq!(open_requests(&host, &thread).len(), 1);
    assert!(resolutions(&host, &thread).is_empty());
}
