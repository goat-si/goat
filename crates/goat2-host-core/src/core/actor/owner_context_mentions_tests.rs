//! A person's own composer @mention (contextRecords) on a thread another of their machines launched
//! from one of the person's own unrestricted threads (origin binding `personalOrigin`). That
//! launch is the only reason such a thread lacks context awareness, so the person's own records
//! are admitted and delivered (follow-up prompt, steer, screen hints), while agent, MCP and peer
//! input, launches the peer did not vouch for (restricted launcher, older peer, legacy binding),
//! untrusted or restricted bots, unlinked Slack threads and threads with their own restricting
//! ceiling still refuse them with "This thread cannot receive personal context."

use std::time::{Duration, Instant};

use goat2_contracts::bot::BotSessionCapabilities as Caps;
use goat2_contracts::{
    ClientFrame, ComposerContextRecord, EngineConfig, InputMode, InputSource, LaunchLineage,
    LaunchLineageKind, LaunchLineageVia, ParentRef, ProjectText, RuntimeMode, ThreadId, ThreadKind,
};

use crate::api::WsHost;
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};
use crate::core::commands::{NewThread, ask, create_thread};
use crate::core::test_hosts::{make_host_with, selection};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};

const REFUSED: &str = "This thread cannot receive personal context.";

fn mention() -> Vec<ComposerContextRecord> {
    vec![
        ComposerContextRecord::thread(
            "thread_1",
            "thr_2c33188d9bc5409fb3b3773178b7e838",
            Some("JOAT2GOAT"),
            None,
        ),
        ComposerContextRecord::Tab {
            mention_id: "tab_1".into(),
            tab_id: "tab-owner".into(),
            title: None,
            url: None,
            environment_id: None,
            browser_instance_id: None,
        },
    ]
}

/// The run's screen binding hints carry the person's tab mention.
fn tab_hint_bound(host: &Host, id: &ThreadId) -> bool {
    host.runtime_of(id)
        .is_some_and(|rt| rt.screen_binding_hints.tab_by_mention_id("tab_1").is_some())
}

const DELIVERED: &str = r#"<context kind="thread" mentionId="thread_1" threadId="thr_2c33188d9bc5409fb3b3773178b7e838" title="JOAT2GOAT" />"#;

fn remote_launch() -> LaunchLineage {
    LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse("thr_origin_on_home_mac").unwrap(),
        environment_id: Some(ProjectText::parse("home-mac").unwrap()),
        environment_label: Some("Home Mac".into()),
        thread_title: Some("Origin".into()),
        via: Some(LaunchLineageVia::ThreadLaunch),
        work_kind: None,
        run_id: None,
    }
}

fn engine() -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: "codex".into(),
        model_selection: selection(),
        runtime_mode: RuntimeMode::FullAccess,
        cwd: "/tmp".into(),
    }
}

/// A thread made the way a peer's thread.launch makes it here (create_thread runs spawn_ceiling).
fn launched(
    host: &Host,
    id: &str,
    launched_by: Option<LaunchLineage>,
    parent: Option<ParentRef>,
    bot_id: Option<goat2_contracts::BotId>,
) -> ThreadId {
    create_thread(
        host,
        Some(ThreadId::new(id)),
        NewThread {
            kind: if parent.is_some() {
                ThreadKind::Worker
            } else {
                ThreadKind::User
            },
            title: id.into(),
            bot_id,
            parent,
            launched_by,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine(),
            project_id: None,
        },
    )
    .unwrap()
    .id
}

/// The origin binding peer_launch.rs records for a remote launch; `None` = no binding.
fn bind_origin(host: &Host, id: &ThreadId, personal_origin: Option<bool>) {
    let Some(personal_origin) = personal_origin else {
        return;
    };
    use crate::mcp::remote_dispatch::{RemoteOriginBinding, RemoteWorkKind};
    host.inner
        .mesh
        .remote_dispatch()
        .state
        .lock()
        .unwrap()
        .persisted
        .origin_bindings
        .insert(
            id.as_str().to_owned(),
            RemoteOriginBinding {
                thread_id: id.clone(),
                origin_peer_node_id: "home-mac".into(),
                origin_peer_name: "Home Mac".into(),
                origin_thread_id: ThreadId::new("thr_origin_on_home_mac"),
                origin_thread_title: None,
                correlation_id: format!("corr-{id}"),
                notify_on_completion: false,
                report_delivery: Default::default(),
                work_kind: RemoteWorkKind::Launch,
                runtime_mode_ceiling: RuntimeMode::FullAccess,
                next_report_seq: 0,
                report_receipts: Default::default(),
                created_at: "2026-12-11T00:00:00Z".into(),
                completion_seq: None,
                personal_origin,
                inside_origin: false,
            },
        );
}

/// A remote launch from the person's own unrestricted thread, as the receiver records it.
fn personal_launch(host: &Host, id: &str, bot_id: Option<goat2_contracts::BotId>) -> ThreadId {
    let id = launched(host, id, Some(remote_launch()), None, bot_id);
    bind_origin(host, &id, Some(true));
    id
}

async fn setup() -> (Host, tempfile::TempDir, FakeEngine) {
    make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
    )
    .await
}

async fn person_send(
    host: &Host,
    id: &ThreadId,
    key: &str,
    text: &str,
    mode: InputMode,
    records: Option<Vec<ComposerContextRecord>>,
) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: records,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: text.into(),
        mode,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll of host state (10 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn input(from: InputSource, created_by: Option<goat2_contracts::Actor>) -> NewInput {
    NewInput {
        context_records: mention(),
        caller_run: None,
        from,
        created_by,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text: "relay this".into(),
        attachments: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: "non-person".into(),
        model_override: None,
        quoted_message: None,
        trigger: None,
    }
}

async fn admit(host: &Host, id: &ThreadId, input: NewInput) -> Result<(), String> {
    ask(host, id, |tx| Msg::Input(input, tx))
        .await
        .map(|_| ())
        .map_err(|refusal| refusal.message)
}

#[tokio::test]
async fn a_person_mention_reaches_a_remote_launched_thread_as_a_followup() {
    let (host, _dir, fake) = setup().await;
    let id = personal_launch(&host, "thr_remote_followup", None);
    assert!(
        !crate::bot::capabilities::effective_thread_capabilities(&host, &id).context_awareness,
        "the remote launch keeps the agent-facing capability off"
    );
    person_send(
        &host,
        &id,
        "owner-followup",
        "아 무시해 이 친구한테 전달",
        InputMode::Followup,
        Some(mention()),
    )
    .await
    .expect("the person's own mention is admitted");
    eventually("turn started", || !fake.turn_texts(&id).is_empty()).await;
    let prompt = fake.turn_texts(&id).remove(0);
    assert!(prompt.contains(DELIVERED), "{prompt:?}");
    assert!(tab_hint_bound(&host, &id), "run screen hints");
    host.shutdown().await;
}

#[tokio::test]
async fn a_person_mention_steers_into_a_remote_launched_threads_running_turn() {
    let (host, _dir, fake) = setup().await;
    let id = personal_launch(&host, "thr_remote_steer", None);
    person_send(&host, &id, "first", "start", InputMode::Followup, None)
        .await
        .unwrap();
    eventually("turn started", || !fake.turn_texts(&id).is_empty()).await;
    assert!(
        !tab_hint_bound(&host, &id),
        "the first message named no tab"
    );
    person_send(
        &host,
        &id,
        "owner-steer",
        "아 무시해 이 친구한테 전달",
        InputMode::Steer,
        Some(mention()),
    )
    .await
    .expect("the person's own mention is admitted as a steer");
    let steered: Vec<String> = fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Steer {
                thread_id, texts, ..
            } if thread_id == id => Some(texts.join("\n")),
            _ => None,
        })
        .collect();
    assert_eq!(steered.len(), 1, "{steered:?}");
    assert!(steered[0].contains(DELIVERED), "{steered:?}");
    assert!(tab_hint_bound(&host, &id), "steer screen hints");
    host.shutdown().await;
}

#[tokio::test]
async fn non_person_input_still_cannot_bring_context_to_a_remote_launched_thread() {
    let (host, _dir, _fake) = setup().await;
    let id = personal_launch(&host, "thr_remote_agent", None);
    let agent = |from| {
        let mut i = input(from, Some(goat2_contracts::Actor::Agent));
        i.creation_source = Some(goat2_contracts::CreationSource::Mcp);
        i
    };
    let mut peer = input(InputSource::System, Some(goat2_contracts::Actor::Agent));
    peer.client_request_id = format!(
        "{}:peer:thr_x:send:k",
        crate::core::actor::FOREIGN_PEER_SEND
    );
    let mut mcp_user = input(InputSource::User, Some(goat2_contracts::Actor::User));
    mcp_user.creation_source = Some(goat2_contracts::CreationSource::Mcp);
    let mut from_thread = input(InputSource::User, None);
    from_thread.sender_thread_id = Some(ThreadId::new("thr_other"));
    for (case, refused) in [
        ("agent as system", agent(InputSource::System)),
        ("agent posing as user", agent(InputSource::User)),
        ("foreign peer", peer),
        ("user over mcp", mcp_user),
        ("user with a sender thread", from_thread),
        ("system", input(InputSource::System, None)),
    ] {
        assert_eq!(
            admit(&host, &id, refused).await.err().as_deref(),
            Some(REFUSED),
            "{case}"
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn restricted_lineages_still_refuse_the_persons_mention() {
    let (host, _dir, _fake) = setup().await;
    let face = goat2_contracts::BotFace {
        shape: "circle".into(),
        color: "blue".into(),
        goat: false,
        image_url: None,
        image_crop: None,
    };
    let make_bot = |name: &str| {
        crate::bot::registry::create_bot(
            &host,
            name.into(),
            "test".into(),
            face.clone(),
            selection(),
            goat2_contracts::BotRole::Member,
        )
        .unwrap()
        .bot_id
    };
    let org = make_bot("org");
    crate::bot::registry::update_bot(&host, &org, |b| {
        b.trust_origin = goat2_contracts::bot::BotTrustOrigin::Organization;
    })
    .unwrap();
    let template = make_bot("template");
    crate::bot::registry::update_bot(&host, &template, |b| {
        b.trust_origin = goat2_contracts::bot::BotTrustOrigin::InstalledTemplate;
    })
    .unwrap();
    let no_context = make_bot("no-context");
    crate::bot::registry::update_bot(&host, &no_context, |b| {
        b.capabilities = Some(Caps {
            context_awareness: false,
            ..Caps::PERSONAL_CAPABILITIES
        });
    })
    .unwrap();
    let remote_root = personal_launch(&host, "thr_remote_root", None);
    let unvouched = |id: &str, personal_origin: Option<bool>| {
        let id = launched(&host, id, Some(remote_launch()), None, None);
        bind_origin(&host, &id, personal_origin);
        id
    };
    let cases = [
        (
            "remote launch the peer did not vouch for (restricted launcher)",
            unvouched("thr_remote_restricted_launcher", Some(false)),
        ),
        (
            "remote launch without a binding flag (older peer or legacy binding)",
            unvouched("thr_remote_no_binding", None),
        ),
        (
            "remote launch bound to an organization bot",
            personal_launch(&host, "thr_remote_org", Some(org)),
        ),
        (
            "remote launch bound to an installed template bot",
            personal_launch(&host, "thr_remote_template", Some(template)),
        ),
        (
            "remote launch bound to a bot without context awareness",
            personal_launch(&host, "thr_remote_no_context", Some(no_context)),
        ),
        (
            "unlinked slack thread launched remotely",
            personal_launch(&host, "thr_slack_unlinked_remote", None),
        ),
        (
            "local worker under a remote-launched thread (inherited ceiling)",
            launched(
                &host,
                "thr_remote_child",
                None,
                Some(ParentRef {
                    thread_id: remote_root.clone(),
                    by_item_id: goat2_contracts::ItemId::new("child-item"),
                    wake_policy: Default::default(),
                }),
                None,
            ),
        ),
    ];
    for (case, id) in cases {
        let refused = person_send(
            &host,
            &id,
            &format!("mention-{id}"),
            "relay this",
            InputMode::Followup,
            Some(mention()),
        )
        .await
        .err()
        .map(|e| e.message);
        assert_eq!(refused.as_deref(), Some(REFUSED), "{case}");
    }
    host.shutdown().await;
}
