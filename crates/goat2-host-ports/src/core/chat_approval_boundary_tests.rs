//! Lane W2-B12 v2: typed chat approval on general threads and bot threads alike, and the
//! explicit-card boundaries aligned with the full-access operational approvals: each class below
//! must be refused from chat (the card stays for a tap) while a plain engine approval is answered.

use goat2_contracts::{
    CodeCellApprovalMeta, ComputerUseApp, InputSource, LogEvent, RequestId, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome, RequestResolved, RunId, ThreadId,
};

use super::*;

const OPENED: &str = "2026-12-18T10:00:00.250Z";
const NOW: i64 = 1_797_588_060_000; // one minute after opening

fn engine_approval(id: &str, run: Option<&str>, summary: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: Some(OPENED.to_owned()),
        computer_use_app: None,
        request_id: RequestId::new(id.to_owned()),
        run_id: run.map(|r| RunId::new(r.to_owned())),
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.to_owned(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Engine),
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

fn with_context(mut r: RequestOpened, context: &str) -> RequestOpened {
    r.context = Some(context.to_owned());
    r
}

fn in_code_cell(mut r: RequestOpened, path: &str) -> RequestOpened {
    r.code_cell_approval = Some(Box::new(CodeCellApprovalMeta {
        cell_id: "cell_1".into(),
        lineage_id: "lin_1".into(),
        blocked_step: 2,
        blocked_path: path.into(),
        blocked_line: None,
        blocked_args_summary: None,
        completed_steps: Vec::new(),
        script_blob_id: None,
    }));
    r
}

fn owner(text: &str, request: &RequestOpened) -> ChatApprovalCommand {
    ChatApprovalCommand {
        text: text.to_owned(),
        binding: binding_for(request).expect("binding"),
        caller: ChatApprovalCaller::LocalOwnerApp,
        source: InputSource::User,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
    }
}

/// The typed word through the whole check, as the actor runs it.
fn typed(text: &str, request: &RequestOpened, declined: bool) -> Result<RequestOutcome, Refusal> {
    authorize(
        std::slice::from_ref(request),
        &owner(text, request),
        NOW,
        |_| declined,
    )
    .map(|(_, outcome)| outcome)
}

fn needs_tap(request: &RequestOpened) -> bool {
    matches!(
        typed("yes", request, false),
        Err(refused) if refused.message == CARD_CHANGED
    )
}

#[test]
fn a_general_thread_engine_approval_is_answered_from_chat() {
    // Nothing about the thread kind enters the check: the same plain engine approval a general
    // user thread shows is answered by "yes"/"승인" and declined by "no"/"거절".
    let plain = engine_approval("req_g", Some("run_1"), "Run cargo test in the workspace");
    for word in ["yes", "승인"] {
        assert_eq!(
            typed(word, &plain, false),
            Ok(RequestOutcome::Accept),
            "{word}"
        );
    }
    for word in ["no", "거절"] {
        assert_eq!(
            typed(word, &plain, false),
            Ok(RequestOutcome::Decline),
            "{word}"
        );
    }
    // A card with no origin (an older log line) is the engine's too.
    let mut legacy = plain.clone();
    legacy.origin = None;
    assert_eq!(typed("yes", &legacy, false), Ok(RequestOutcome::Accept));
}

#[test]
fn irreversible_deletes_and_teardown_always_need_a_tap() {
    let cases = [
        with_context(
            engine_approval("req_pd", Some("run_1"), "Delete project 'Atlas'?"),
            "The agent wants to soft-delete project 'Atlas' (prj_1, workspace '/w') via project.delete (clientRequestId 'c1'). Approve: this exact single delete call only.",
        ),
        with_context(
            engine_approval("req_td", Some("run_1"), "Delete thread 'Worker' (thr_1)?"),
            "Approve this exact deletion of thread 'Worker' (thr_1) via thread.delete (clientRequestId 'c2').",
        ),
        with_context(
            engine_approval(
                "req_sc",
                Some("run_1"),
                "Delete GOAT storage on this machine?",
            ),
            "The agent wants to run storage.clean to delete 3 cache folders. Deleting cannot be undone.",
        ),
        with_context(
            engine_approval("req_md", Some("run_1"), "Decommission machine 'n1'?"),
            "The agent wants to run machine.decommission on 'n1': drain it, then tear it down with uninstall.",
        ),
        with_context(
            engine_approval(
                "req_mda",
                Some("run_1"),
                "Allow this agent to abort a machine decommission?",
            ),
            "The agent wants to run machine.decommission to stop a machine decommission where it is.",
        ),
        // The same tools blocked inside a code cell, and by their direct tool names.
        in_code_cell(
            engine_approval("req_cpd", Some("run_1"), "Approve step 2"),
            "project.delete",
        ),
        in_code_cell(
            engine_approval("req_ctd", Some("run_1"), "Approve step 2"),
            "thread.delete",
        ),
        in_code_cell(
            engine_approval("req_csc", Some("run_1"), "Approve step 2"),
            "storage.clean",
        ),
        in_code_cell(
            engine_approval("req_cmd", Some("run_1"), "Approve step 2"),
            "machine.decommission",
        ),
        engine_approval("req_tpd", Some("run_1"), "Allow goat_project_delete?"),
        engine_approval("req_ttd", Some("run_1"), "Allow goat_thread_delete?"),
        engine_approval(
            "req_tsc",
            Some("run_1"),
            "Allow mcp__goat__goat_storage_clean?",
        ),
    ];
    for request in cases {
        assert!(needs_tap(&request), "{}", request.request_id);
        // A typed "no" is refused too: the person answers these on the card.
        assert!(
            typed("no", &request, false).is_err(),
            "{}",
            request.request_id
        );
    }
}

#[test]
fn secrets_and_an_agents_own_ask_always_need_a_tap() {
    // handoff.create raw secret input and its sign-in/handoff relatives are never approvals.
    for kind in [
        RequestKind::Secret,
        RequestKind::Signin,
        RequestKind::Handoff,
    ] {
        let mut r = engine_approval("req_k", Some("run_1"), "Enter the API key");
        r.kind = kind.clone();
        assert!(needs_tap(&r), "{kind:?}");
    }
    // An approval card that names handoff.create (by path or tool name) needs a tap too.
    assert!(needs_tap(&with_context(
        engine_approval(
            "req_hc",
            Some("run_1"),
            "Allow this agent to collect a secret?"
        ),
        "The agent wants to run handoff.create for the deploy token.",
    )));
    assert!(needs_tap(&in_code_cell(
        engine_approval("req_hcc", Some("run_1"), "Approve step 2"),
        "handoff.create",
    )));
    // request.ask with kind approval: the agent asks the person on purpose.
    let mut ask = engine_approval("req_ask", None, "Ship the release now?");
    ask.origin = Some(RequestOrigin::Agent);
    assert!(needs_tap(&ask));
    assert!(needs_tap(&in_code_cell(
        engine_approval("req_askc", Some("run_1"), "Approve step 2"),
        "request.ask",
    )));
}

#[test]
fn excluded_apps_and_changed_keys_always_need_a_tap() {
    // A computer use (or phone) app grant card, an excluded app included.
    let mut cua = engine_approval("req_cua", Some("run_1"), "Allow computer use of 1Password?");
    cua.computer_use_app = Some(ComputerUseApp {
        app: "com.1password.1password".into(),
    });
    assert!(needs_tap(&cua));
    // Any card naming an app computer use and phone use exclude, without the app field.
    assert!(needs_tap(&with_context(
        engine_approval("req_ex", Some("run_1"), "Open the app?"),
        "The agent wants to open com.1password.1password to read a login.",
    )));
    for bundle in [
        "com.apple.scripteditor2",
        "com.apple.ScriptEditor2",
        "com.apple.automator",
        "com.apple.Automator",
        "com.apple.shortcuts",
        "com.apple.Shortcuts",
        "com.apple.shortcuts.",
    ] {
        assert!(
            needs_tap(&with_context(
                engine_approval("req_runner", Some("run_1"), "Open automation app?"),
                &format!("Control {bundle}")
            )),
            "{bundle}"
        );
    }
    assert_eq!(
        typed(
            "yes",
            &engine_approval(
                "req_plain_shortcuts",
                Some("run_1"),
                "Update keyboard shortcuts in workspace config"
            ),
            false
        ),
        Ok(RequestOutcome::Accept)
    );
    // SSH host keys (first-time or changed) and changed machine identities.
    for (id, summary, context) in [
        (
            "req_ssh",
            "Trust this SSH host?",
            "The agent wants to run ssh.host_add for build-1.",
        ),
        (
            "req_hk",
            "Host key changed",
            "SSH connect failed: host_key_changed for build-1.",
        ),
        (
            "req_mt",
            "Trust changed machine identity?",
            "The agent wants to run machine.trust for 'n2'.",
        ),
    ] {
        assert!(
            needs_tap(&with_context(
                engine_approval(id, Some("run_1"), summary),
                context
            )),
            "{id}"
        );
    }
    assert!(needs_tap(&engine_approval(
        "req_tssh",
        Some("run_1"),
        "Allow goat_ssh_host_add?"
    )));
}

fn opened(id: &str, run: &str) -> LogEvent {
    LogEvent::RequestOpened(engine_approval(id, Some(run), "Run the formatter"))
}

fn resolved(id: &str, outcome: RequestOutcome) -> LogEvent {
    LogEvent::RequestResolved(RequestResolved {
        request_id: RequestId::new(id.to_owned()),
        outcome,
        option_id: None,
        text: None,
        answers: None,
    })
}

#[test]
fn a_decline_earlier_in_the_run_leaves_every_later_card_for_a_tap() {
    let later = engine_approval("req_b", Some("run_1"), "Run the formatter with --fix");
    let declined = [
        opened("req_a", "run_1"),
        resolved("req_a", RequestOutcome::Decline),
    ];
    assert!(declined_earlier_in_run(declined.iter(), &later));
    // Through the actor's check: refused from chat, whatever the word.
    for word in ["yes", "승인", "no"] {
        let refused = typed(
            word,
            &later,
            declined_earlier_in_run(declined.iter(), &later),
        );
        assert!(
            matches!(refused, Err(r) if r.message == CARD_CHANGED),
            "{word}"
        );
    }
    // Another run's Decline, an Accept or a Cancel in this run, or no run at all: no carry-over.
    let other_run = [
        opened("req_a", "run_0"),
        resolved("req_a", RequestOutcome::Decline),
    ];
    assert!(!declined_earlier_in_run(other_run.iter(), &later));
    let accepted = [
        opened("req_a", "run_1"),
        resolved("req_a", RequestOutcome::Accept),
    ];
    assert!(!declined_earlier_in_run(accepted.iter(), &later));
    let cancelled = [
        opened("req_a", "run_1"),
        resolved("req_a", RequestOutcome::Cancel),
    ];
    assert!(!declined_earlier_in_run(cancelled.iter(), &later));
    let no_run = engine_approval("req_c", None, "Run the formatter");
    assert!(!declined_earlier_in_run(declined.iter(), &no_run));
    // The engine's in-turn approvals are opened with no origin (the actor's engine events):
    // their Decline carries over too.
    let mut implicit = engine_approval("req_a", Some("run_1"), "Run the formatter");
    implicit.origin = None;
    let implicit_declined = [
        LogEvent::RequestOpened(implicit),
        resolved("req_a", RequestOutcome::Decline),
    ];
    assert!(declined_earlier_in_run(implicit_declined.iter(), &later));
    assert_eq!(
        typed(
            "yes",
            &later,
            declined_earlier_in_run(accepted.iter(), &later)
        ),
        Ok(RequestOutcome::Accept)
    );
}

/// Turns the owner's command into a shape that is not the person typing in an owner session.
type Reshape = fn(&mut ChatApprovalCommand);

#[test]
fn only_the_persons_own_typing_answers_never_agents_bots_reports_or_other_threads() {
    let plain = engine_approval("req_p", Some("run_1"), "Run the formatter");
    let shapes: [(&str, Reshape); 6] = [
        ("agent", |c| {
            c.created_by = Some(goat2_contracts::Actor::Agent)
        }),
        ("system or bot", |c| c.source = InputSource::System),
        ("a child's report", |c| {
            c.source = InputSource::Child {
                thread_id: ThreadId::new("thr_child".to_owned()),
            }
        }),
        ("another thread", |c| {
            c.sender_thread_id = Some(ThreadId::new("thr_other".to_owned()))
        }),
        ("an agent's code cell", |c| {
            c.creation_source = Some(goat2_contracts::CreationSource::Mcp)
        }),
        ("not an owner session", |c| {
            c.caller = ChatApprovalCaller::Other
        }),
    ];
    for (name, shape) in shapes {
        let mut cmd = owner("yes", &plain);
        shape(&mut cmd);
        assert_eq!(precheck(&cmd), Err(ChatApprovalRefusal::NotOwner), "{name}");
    }
    // Exactly one real pending approval must be open.
    let cmd = owner("yes", &plain);
    assert!(authorize(&[], &cmd, NOW, |_| false).is_err());
}
