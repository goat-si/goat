use super::*;

#[tokio::test]
async fn external_channel_turn_steer_and_session_rule_carry_shared_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let script = crate::engine::fake::FakeScript {
        auto_finish: false,
        ..Default::default()
    };
    let engine = Arc::new(crate::engine::fake::FakeEngine::new(script));
    let host = open_host_with(dir.path(), engine.clone()).await;
    let sink = HostUnifiedChannelSink(Arc::downgrade(&host.inner));
    let first = UnifiedInboundMessage {
        platform: ChannelPlatform::Discord,
        connection_id: "disc-prod".into(),
        conversation_key: "G1:C1:TH1".into(),
        existing_thread_id: None,
        suggested_thread_id: "thr_discord_prov_e2e".into(),
        input_source: InputSource::Discord {
            connection_id: "disc-prod".into(),
            guild_id: Some("G1".into()),
            guild_name: Some("GOAT HQ".into()),
            channel_id: "C1".into(),
            channel_name: Some("ops".into()),
            thread_id: Some("TH1".into()),
            user_id: "U1".into(),
            user_name: Some("Alice".into()),
            is_direct_message: Some(false),
            message_id: "M1".into(),
        },
        sender_id: "U1".into(),
        linked: true,
        text: "check status".into(),
        effective_runtime_mode: RuntimeMode::ApprovalRequired,
        target_bot_id: None,
        client_request_id: "discord:disc-prod:M1".into(),
        attachments: Vec::new(),
        auth_header_value: None,
    };
    let tid = sink.deliver_inbound(first, &|_| {}).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while engine.active_turn(&tid).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("turn never started");
    let instructions = engine
        .start_instructions()
        .into_iter()
        .flatten()
        .filter_map(|i| i.append_system_prompt)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        instructions.contains("platform: Discord")
            && instructions.contains("GOAT HQ")
            && instructions.contains("ops")
            && instructions.contains("TH1"),
        "session rule missing Discord provenance: {instructions}"
    );
    let turn_text = engine
        .turn_inputs(&tid)
        .into_iter()
        .flatten()
        .map(|i| i.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        turn_text.contains("platform: Discord")
            && turn_text.contains("GOAT HQ")
            && turn_text.contains("ops")
            && turn_text.contains("Alice")
            && turn_text.contains("M1"),
        "turn input missing Discord provenance: {turn_text}"
    );

    // Mid-run steered external message also carries full provenance.
    let steer_input = crate::core::actor::NewInput {
        caller_run: None,
        from: InputSource::Discord {
            connection_id: "disc-prod".into(),
            guild_id: Some("G1".into()),
            guild_name: Some("GOAT HQ".into()),
            channel_id: "C1".into(),
            channel_name: Some("ops".into()),
            thread_id: Some("TH1".into()),
            user_id: "U2".into(),
            user_name: Some("Bob".into()),
            is_direct_message: Some(false),
            message_id: "M2".into(),
        },
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: "also check logs".into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: Some(goat2_contracts::InputMode::Steer),
        client_request_id: "discord:disc-prod:M2".into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    assert!(host.send(&tid, crate::core::actor::Msg::Input(steer_input, tx)));
    rx.await.unwrap().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while engine.steer_inputs(&tid).is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("steer never reached engine");
    let steer_text = engine
        .steer_inputs(&tid)
        .into_iter()
        .flatten()
        .map(|i| i.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        steer_text.contains("platform: Discord")
            && steer_text.contains("GOAT HQ")
            && steer_text.contains("ops")
            && steer_text.contains("Bob")
            && steer_text.contains("M2")
            && steer_text.contains("also check logs"),
        "steered input missing Discord provenance: {steer_text}"
    );
    engine.finish_turn(&tid, "done");
    wait_idle_with_answer(&host, &tid).await;
    host.shutdown().await;
}
