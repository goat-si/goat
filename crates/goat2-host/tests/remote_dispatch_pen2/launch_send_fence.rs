//! Spot-check P1 #15: a remote launch that vouches for a person's own thread (`personalOrigin`)
//! holds the capability send fence while it checks the vouch and writes the launch frame, never
//! while it waits for the peer's answer. A capability, memory or ceiling change takes that fence
//! exclusively (`send_fence_pause`); behind a slow or silent peer it used to wait out its bound
//! and be refused, and every provider send queued behind it. Waits follow pause points; nothing
//! here sleeps.

use super::*;

fn personal_launch(key: &str) -> ThreadLaunchArgs {
    ThreadLaunchArgs {
        capabilities: None,
        interaction_mode: None,
        title: key.into(),
        host: Some("peer-b".into()),
        project_id: None,
        cwd: Some("/tmp".into()),
        scratch: Some(true),
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        workspace_strategy: None,
        message: None,
        notify_on_completion: Some(false),
        linked: None,
        report_delivery: None,
        client_request_id: Some(key.into()),
        bot_work_kind: None,
        attachments: None,
        parent_thread_id: None,
        job_id: None,
        job_key: None,
        session_key: None,
        job_title: None,
        agent: None,
    }
}

fn mention(id: &ThreadId, key: &str) -> ClientFrame {
    ClientFrame::SendInput {
        machine: None,
        context_records: Some(vec![goat2_contracts::ComposerContextRecord::thread(
            "thread_1",
            "thr_mentioned",
            Some("JOAT2GOAT"),
            None,
        )]),
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: "relay this".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    }
}

#[tokio::test]
async fn a_capability_change_does_not_wait_for_a_vouching_launchs_answer() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], instant_script()).await;
    let dialer_a = LoopbackMeshDialer::new("peer-a", "Mac Studio A");
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer_a.clone());
    let dialer_b = LoopbackMeshDialer::new("peer-b", "Mac Mini B");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b.clone());
    let (_, caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-slow-peer-vouch",
        "Origin",
        RuntimeMode::FullAccess,
    )
    .await;

    // Peer B holds the vouching launch: it received the frame and has not answered.
    let key = "slow-peer-vouch";
    let (received, answer) = peer_b
        .host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("peer-launch-received:{key}"));
    let launch = tokio::spawn({
        let host = peer_a.host.clone();
        let caller = caller.clone();
        async move {
            host.mcp()
                .thread_launch(&caller, personal_launch(key))
                .await
        }
    });
    received.await.expect("peer B received the vouching launch");

    // The vouch already left this machine: a change takes the fence at once instead of waiting
    // for (and, past its bound, being refused behind) a peer that has not answered.
    let pause = peer_a
        .host
        .secrets_state()
        .memory()
        .send_fence_pause()
        .await;
    assert!(
        pause.is_some(),
        "a capability change waited on a remote peer's answer to a launch whose frame was already sent"
    );
    assert!(!launch.is_finished(), "peer B has not answered yet");

    // The answer is handled without the fence, while the change still holds it.
    drop(answer);
    let launched = unwrap_ok(
        tokio::time::timeout(Duration::from_secs(30), launch)
            .await
            .expect("the launch finishes while the change holds the fence")
            .expect("launch task"),
    );
    drop(pause);
    let launched = ThreadId::new(launched["threadId"].as_str().unwrap().to_owned());
    // The frame was checked and written before the change, so it still carries the vouch.
    peer_b
        .host
        .command(mention(&launched, "mention-slow-peer-vouch"))
        .await
        .expect("the launch that left before the change still vouches");

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

/// The fence still covers the vouch from its check to the written frame: a launch held after it
/// decided the vouch and before it wrote the frame keeps a change out (the change is refused once
/// its bound runs out), and the frame then goes out with the vouch it was checked with.
#[tokio::test]
async fn the_send_fence_still_covers_the_vouch_until_its_frame_is_written() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], instant_script()).await;
    let dialer_a = LoopbackMeshDialer::new("peer-a", "Mac Studio A");
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer_a.clone());
    let dialer_b = LoopbackMeshDialer::new("peer-b", "Mac Mini B");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b.clone());
    let (_, caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-vouch-fence",
        "Origin",
        RuntimeMode::FullAccess,
    )
    .await;

    let key = "vouch-before-write";
    let (vouched, write) = peer_a
        .host
        .mesh_state()
        .remote_dispatch()
        .pause_at(&format!("remote-launch-vouched:{key}"));
    let launch = tokio::spawn({
        let host = peer_a.host.clone();
        let caller = caller.clone();
        async move {
            host.mcp()
                .thread_launch(&caller, personal_launch(key))
                .await
        }
    });
    vouched.await.expect("the launch decided its vouch");

    // Between the check and the written frame the fence is held: a change cannot store a
    // restriction there, and is refused once its bound runs out.
    assert!(
        peer_a
            .host
            .secrets_state()
            .memory()
            .send_fence_pause()
            .await
            .is_none(),
        "a change took the send fence between the vouch check and the frame that carries it"
    );

    drop(write);
    let launched = unwrap_ok(
        tokio::time::timeout(Duration::from_secs(30), launch)
            .await
            .expect("the launch finishes once released")
            .expect("launch task"),
    );
    let launched = ThreadId::new(launched["threadId"].as_str().unwrap().to_owned());
    peer_b
        .host
        .command(mention(&launched, "mention-vouch-before-write"))
        .await
        .expect("the frame carries the vouch it was checked with");
    assert!(
        peer_a
            .host
            .secrets_state()
            .memory()
            .send_fence_pause()
            .await
            .is_some(),
        "the launch released the fence"
    );

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}
