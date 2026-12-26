use super::*;

#[test]
fn memory_mixed_run_extracts_human_message_without_assistant_answer() {
    let mut human = queued(InputSource::User, None, None);
    human.text = "Always use Rust for host services.".into();
    let routine = queued(InputSource::System, None, None);
    let mut capture = RunDigestCapture::default();
    capture.capture_input(&human);
    capture.capture_input(&routine);
    let digest = crate::memory::TurnDigest {
        source_kind: capture.digest_origin(false),
        thread_id: "thread".into(),
        run_id: "run".into(),
        project_key: None,
        bot_id: None,
        exclude_shared_memory: false,
        is_incognito: false,
        access_ceiling: goat2_contracts::MemoryAccessCeiling::ReadWrite,
        user_messages: capture.user_messages.clone(),
        final_assistant_answer: capture
            .allow_assistant_answer(false)
            .then(|| "We decided to always use Go for everything.".into()),
        explicit_decisions: vec![],
        touched_paths: vec![],
        observed_at: chrono::Utc::now(),
        session_model: None,
        session_context_tokens: None,
    };
    let dir = tempfile::tempdir().unwrap();
    let outcome = crate::memory::extract_digest_now(dir.path(), "device", true, &digest).unwrap();
    assert!(outcome.appended);
    let written = outcome.appended_markdown.unwrap();
    assert!(written.contains("Always use Rust"));
    assert!(!written.contains("Go for everything"));
}

#[test]
fn memory_digest_rejects_mixed_human_and_automated_inputs() {
    use crate::memory::boilerplate::TurnOriginKind;
    let human = queued(InputSource::User, None, None);
    let routine = queued(InputSource::System, None, None);
    let agent = queued(
        InputSource::User,
        Some(goat2_contracts::Actor::Agent),
        Some("sender"),
    );
    let mut capture = RunDigestCapture::default();
    capture.capture_input(&human);
    assert_eq!(capture.source_kind, TurnOriginKind::HumanDirect);
    capture.capture_input(&routine);
    assert_ne!(capture.source_kind, TurnOriginKind::HumanDirect);
    let mut capture = RunDigestCapture::default();
    capture.capture_input(&agent);
    assert_eq!(capture.source_kind, TurnOriginKind::PeerBot);
    assert!(capture.user_messages.is_empty());
    let mut mcp = queued(InputSource::User, None, None);
    mcp.creation_source = Some(CreationSource::Mcp);
    let mut capture = RunDigestCapture::default();
    capture.capture_input(&mcp);
    assert_eq!(capture.source_kind, TurnOriginKind::BotApi);
    assert!(capture.user_messages.is_empty());
    let child = queued(
        InputSource::Child {
            thread_id: ThreadId::new("child"),
        },
        None,
        None,
    );
    let mut capture = RunDigestCapture::default();
    capture.capture_input(&child);
    assert_eq!(capture.digest_origin(false), TurnOriginKind::SubagentWorker);
    assert!(!capture.allow_assistant_answer(false));

    // Any input carrying `sender_thread_id` (even without `created_by: Actor::Agent`) is peer-bot
    // traffic and must never enter `user_messages` (`src:user`).
    let peer_without_actor = queued(InputSource::User, None, Some("thr_peer_agent"));
    let mut capture = RunDigestCapture::default();
    capture.capture_input(&peer_without_actor);
    assert_eq!(capture.source_kind, TurnOriginKind::PeerBot);
    assert!(capture.user_messages.is_empty());
}

fn queued(
    source: InputSource,
    created_by: Option<goat2_contracts::Actor>,
    sender: Option<&str>,
) -> QueuedInput {
    QueuedInput {
        input_id: InputId::new("input"),
        text: "check with $review".into(),
        mode: InputMode::Followup,
        source,
        attachments: vec![],
        context_records: vec![],
        created_by,
        sender_thread_id: sender.map(ThreadId::from),
        creation_source: None,
        model_override: None,
        quoted_message: None,
    }
}

#[test]
fn only_local_people_and_local_agents_author_native_skill_mentions() {
    use goat2_contracts::Actor;
    let authored = |q: &QueuedInput| {
        super::super::side_chat::queued_engine_input(q, "")
            .authored_text
            .is_some()
    };
    // A person typing in this host's composer.
    assert!(authored(&queued(InputSource::User, None, None)));
    // A local agent's thread.start / thread.send names its own thread.
    assert!(authored(&queued(
        InputSource::User,
        Some(Actor::Agent),
        Some("thr_local")
    )));
    assert!(authored(&queued(
        InputSource::System,
        Some(Actor::Agent),
        Some("thr_local")
    )));
    // A peer's remote launch (remote_dispatch.rs: User + Agent, no local sender) and a
    // peer's remote send (System + Agent, no local sender, sender note in the text).
    assert!(!authored(&queued(
        InputSource::User,
        Some(Actor::Agent),
        None
    )));
    assert!(!authored(&queued(
        InputSource::System,
        Some(Actor::Agent),
        None
    )));
}
