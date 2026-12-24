//! State machine tests for `LiveVoiceSession` (barge-in, background teardown, transcript, resync).

use serde_json::json;

use super::LIVE_VOICE_SCHEMA_VERSION;
use super::byok::ByokProvider;
use super::protocol::{
    LiveV2AcceptedFeatures, LiveV2ControlKind, LiveV2Media, LiveV2Role, LiveV2SessionBinding,
    LiveV2Started, build_live_v2_control_frame, parse_live_v2_server_frame,
};
use super::state::{
    LiveVoiceAction, LiveVoiceEvent, LiveVoiceSession, LiveVoiceState, MAX_TRANSCRIPT_TURNS,
};

fn sample_started(session_id: &str, epoch: &str) -> LiveV2Started {
    LiveV2Started {
        session_id: session_id.to_owned(),
        epoch: epoch.to_owned(),
        scope_revision: 1,
        accepted_features: LiveV2AcceptedFeatures {
            can_type: true,
            can_save_summary: true,
            work_scopes: Vec::new(),
            playback_feedback: true,
            observations: Vec::new(),
        },
        media: LiveV2Media::CodexWebrtc {
            answer: "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\n".to_owned(),
        },
        expires_at: 1_900_000_000_000,
    }
}

fn connect_live_session() -> LiveVoiceSession {
    let mut session = LiveVoiceSession::new("env-1");
    session
        .apply(LiveVoiceEvent::BeginConnect {
            target_ref: "thread:thr_1".to_owned(),
            provider: Some(ByokProvider::Openai),
            voice: Some("marin".to_owned()),
            model: Some("gpt-realtime".to_owned()),
        })
        .expect("begin connect");
    session
        .apply(LiveVoiceEvent::SessionStarted {
            started: sample_started("sess-1", "ep-1"),
        })
        .expect("session started");
    let connected = session
        .apply(LiveVoiceEvent::MediaConnected)
        .expect("media connected");
    assert_eq!(connected.state, LiveVoiceState::Listening);
    assert!(connected.mic_active);
    session
}

#[test]
fn state_machine_barge_in_isolates_cut_generation_and_resumes_on_new_generation() {
    let mut session = connect_live_session();
    let speaking_frame = json!({
        "v": 2,
        "sessionId": "sess-1",
        "epoch": "ep-1",
        "seq": 1,
        "scopeRevision": 1,
        "payload": {
            "kind": "phase",
            "turnId": "t-1",
            "outputGeneration": "gen-1",
            "input": "listening",
            "output": "playing"
        }
    })
    .to_string();
    let res = session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: speaking_frame,
            now_ms: 100,
        })
        .expect("speaking");
    assert_eq!(res.state, LiveVoiceState::Speaking);
    assert!(res.audio_playback_active);

    // Stale barge-in for wrong generation must be ignored
    let stale = session
        .apply(LiveVoiceEvent::TriggerBargeIn {
            reason: Some("stale".to_owned()),
            expected_output_generation: Some("gen-0".to_owned()),
            expected_turn_id: None,
        })
        .expect("stale barge in");
    assert!(!stale.accepted);
    assert_eq!(stale.state, LiveVoiceState::Speaking);

    // Valid barge-in cuts audio and emits interrupt control
    let barge = session
        .apply(LiveVoiceEvent::TriggerBargeIn {
            reason: Some("user_spoke".to_owned()),
            expected_output_generation: Some("gen-1".to_owned()),
            expected_turn_id: None,
        })
        .expect("barge in");
    assert!(barge.accepted);
    assert_eq!(barge.state, LiveVoiceState::Interrupted);
    assert!(!barge.audio_playback_active);
    assert!(barge
        .actions
        .iter()
        .any(|a| matches!(a, LiveVoiceAction::CutLocalAudio { output_generation: Some(g) } if g == "gen-1")));
    assert!(barge.actions.iter().any(
        |a| matches!(a, LiveVoiceAction::SendControlFrame { raw_json } if raw_json.contains("\"interrupt\"") && raw_json.contains("\"gen-1\""))
    ));

    // Delayed frame for stopped gen-1 must NOT resume Speaking
    let delayed_gen1 = json!({
        "v": 2,
        "sessionId": "sess-1",
        "epoch": "ep-1",
        "seq": 2,
        "scopeRevision": 1,
        "payload": {
            "kind": "phase",
            "turnId": "t-1",
            "outputGeneration": "gen-1",
            "input": "listening",
            "output": "playing"
        }
    })
    .to_string();
    let ignored = session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: delayed_gen1,
            now_ms: 120,
        })
        .expect("delayed gen1");
    assert_eq!(ignored.state, LiveVoiceState::Interrupted);
    assert!(!ignored.audio_playback_active);

    // Settle back to Listening, then new gen-2 lifts cut and speaks
    let settled = session
        .apply(LiveVoiceEvent::SettleInterrupted)
        .expect("settle");
    assert_eq!(settled.state, LiveVoiceState::Listening);

    let gen2_frame = json!({
        "v": 2,
        "sessionId": "sess-1",
        "epoch": "ep-1",
        "seq": 3,
        "scopeRevision": 1,
        "payload": {
            "kind": "phase",
            "turnId": "t-2",
            "outputGeneration": "gen-2",
            "input": "listening",
            "output": "playing"
        }
    })
    .to_string();
    let resumed = session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: gen2_frame,
            now_ms: 200,
        })
        .expect("gen2");
    assert_eq!(resumed.state, LiveVoiceState::Speaking);
    assert!(resumed.audio_playback_active);
    assert!(resumed.actions.iter().any(
        |a| matches!(a, LiveVoiceAction::LiftAudioCut { output_generation } if output_generation == "gen-2")
    ));
}

#[test]
fn background_and_inactive_immediately_teardown_mic_and_decline_open_approvals() {
    let mut session = connect_live_session();
    let work_frame = json!({
        "v": 2,
        "sessionId": "sess-1",
        "epoch": "ep-1",
        "seq": 1,
        "scopeRevision": 1,
        "payload": {
            "kind": "work",
            "jobId": "job-1",
            "revision": 1,
            "state": "needs_confirmation",
            "targetRef": "thread:thr_1",
            "title": "Run tests",
            "links": [],
            "actions": ["approve", "decline"],
            "requestId": "req-42"
        }
    })
    .to_string();
    session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: work_frame,
            now_ms: 100,
        })
        .expect("work frame");
    assert_eq!(session.snapshot().open_approval_ids, vec!["req-42"]);

    let bg = session
        .apply(LiveVoiceEvent::AppBackgrounded)
        .expect("app backgrounded");
    assert_eq!(bg.state, LiveVoiceState::Ended);
    assert!(!bg.mic_active);
    assert!(bg.muted);
    assert!(!bg.audio_playback_active);
    assert!(bg.actions.iter().any(
        |a| matches!(a, LiveVoiceAction::TeardownMicrophone { reason } if reason == "app_backgrounded")
    ));
    assert!(bg.actions.iter().any(
        |a| matches!(a, LiveVoiceAction::SendControlFrame { raw_json } if raw_json.contains("\"decide\"") && raw_json.contains("\"req-42\"") && raw_json.contains("\"approve\":false"))
    ));
    assert!(bg.actions.iter().any(
        |a| matches!(a, LiveVoiceAction::SendControlFrame { raw_json } if raw_json.contains("\"stop\""))
    ));
    assert!(
        bg.actions
            .iter()
            .any(|a| matches!(a, LiveVoiceAction::CloseTransport))
    );

    // Also test AppInactive from an active Connecting state
    let mut inactive_session = LiveVoiceSession::new("env-1");
    inactive_session
        .apply(LiveVoiceEvent::BeginConnect {
            target_ref: "thread:thr_2".to_owned(),
            provider: None,
            voice: None,
            model: None,
        })
        .expect("begin connect");
    let inactive = inactive_session
        .apply(LiveVoiceEvent::AppInactive)
        .expect("app inactive");
    assert_eq!(inactive.state, LiveVoiceState::Ended);
    assert!(!inactive.mic_active);
    assert!(inactive.actions.iter().any(
        |a| matches!(a, LiveVoiceAction::TeardownMicrophone { reason } if reason == "app_inactive")
    ));
}

#[test]
fn transcript_accumulation_utf8_interrupt_gap_resync_and_reconnect_work_deterministically() {
    let mut session = connect_live_session();

    // Seq 1: Korean assistant append
    let f1 = json!({
        "v": 2,
        "sessionId": "sess-1",
        "epoch": "ep-1",
        "seq": 1,
        "scopeRevision": 1,
        "payload": {
            "kind": "caption",
            "turnId": "t-1",
            "outputGeneration": "gen-1",
            "role": "assistant",
            "segmentId": "seg-1",
            "utteranceId": "utt-1",
            "rev": 1,
            "op": "append",
            "text": "안녕하세요 반갑습니다"
        }
    })
    .to_string();
    session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: f1,
            now_ms: 100,
        })
        .expect("f1");

    // Seq 2: Interrupt with heardChars = 5 -> "안녕하세요" (UTF-8 char safe!)
    let f2 = json!({
        "v": 2,
        "sessionId": "sess-1",
        "epoch": "ep-1",
        "seq": 2,
        "scopeRevision": 1,
        "payload": {
            "kind": "caption",
            "turnId": "t-1",
            "outputGeneration": "gen-1",
            "role": "assistant",
            "segmentId": "seg-1",
            "utteranceId": "utt-1",
            "rev": 2,
            "op": "interrupt",
            "heardChars": 5
        }
    })
    .to_string();
    session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: f2,
            now_ms: 150,
        })
        .expect("f2");
    let snap = session.snapshot();
    assert_eq!(snap.schema_version, LIVE_VOICE_SCHEMA_VERSION);
    assert_eq!(snap.transcript_turns.len(), 1);
    assert_eq!(snap.transcript_turns[0].text, "안녕하세요");
    assert!(snap.transcript_turns[0].interrupted);
    assert!(snap.transcript_turns[0].finalized);

    // Seq 5 (gap! expected 3) -> requests resync afterSeq: 2
    let gap = json!({
        "v": 2,
        "sessionId": "sess-1",
        "epoch": "ep-1",
        "seq": 5,
        "scopeRevision": 1,
        "payload": {
            "kind": "phase",
            "turnId": "t-2",
            "input": "listening",
            "output": "thinking"
        }
    })
    .to_string();
    let gap_res = session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: gap,
            now_ms: 200,
        })
        .expect("gap");
    assert!(!gap_res.accepted);
    assert!(session.snapshot().needs_resync);
    assert!(gap_res.actions.iter().any(
        |a| matches!(a, LiveVoiceAction::SendControlFrame { raw_json } if raw_json.contains("\"resync\"") && raw_json.contains("\"afterSeq\":2"))
    ));

    // Recoverable drop -> Reconnecting -> ReconnectSucceeded -> Listening
    let drop = session
        .apply(LiveVoiceEvent::TransportDropped {
            recoverable: true,
            retry_after_ms: Some(1500),
            reason: Some("network_blip".to_owned()),
        })
        .expect("drop");
    assert_eq!(drop.state, LiveVoiceState::Reconnecting);
    assert!(!drop.mic_active);
    assert!(drop.actions.iter().any(|a| matches!(
        a,
        LiveVoiceAction::ScheduleReconnect {
            attempt: 1,
            delay_ms: 1500
        }
    )));

    let reconnected = session
        .apply(LiveVoiceEvent::ReconnectSucceeded {
            started: sample_started("sess-2", "ep-2"),
        })
        .expect("reconnected");
    assert_eq!(reconnected.state, LiveVoiceState::Listening);
    assert!(reconnected.mic_active);

    // Bounded transcript retention cap
    for idx in 0..(MAX_TRANSCRIPT_TURNS + 20) {
        session
            .apply(LiveVoiceEvent::AppendTranscript {
                turn_id: format!("turn-{idx}"),
                segment_id: format!("seg-{idx}"),
                role: LiveV2Role::User,
                text: format!("msg {idx}"),
                is_final: true,
                now_ms: idx as i64,
            })
            .expect("append");
    }
    assert_eq!(
        session.snapshot().transcript_turns.len(),
        MAX_TRANSCRIPT_TURNS
    );

    // Invalid user-caption interrupt rejected by protocol parser
    let binding = LiveV2SessionBinding {
        session_id: "sess-2".to_owned(),
        epoch: "ep-2".to_owned(),
        scope_revision: 1,
    };
    let bad_user_interrupt = json!({
        "v": 2,
        "sessionId": "sess-2",
        "epoch": "ep-2",
        "seq": 1,
        "scopeRevision": 1,
        "payload": {
            "kind": "caption",
            "turnId": "t-1",
            "role": "user",
            "segmentId": "s-1",
            "utteranceId": "u-1",
            "rev": 1,
            "op": "interrupt"
        }
    })
    .to_string();
    assert!(parse_live_v2_server_frame(&bad_user_interrupt, &binding).is_err());

    let ctrl = build_live_v2_control_frame(
        &binding,
        "evt-1",
        &LiveV2ControlKind::Playback {
            output_generation: "gen-9".to_owned(),
            heard_ms: 350,
        },
    )
    .expect("ctrl");
    assert!(ctrl.contains("\"playback\"") && ctrl.contains("\"heardMs\":350"));
    assert!(
        build_live_v2_control_frame(
            &binding,
            "evt-2",
            &LiveV2ControlKind::Resync { after_seq: -1 },
        )
        .is_err()
    );
}

#[test]
fn p1_snapshot_recovery_replaces_active_segments_and_rejects_stale_rewind() {
    let mut session = connect_live_session();

    // Seq 1: initial assistant append ("Hello ")
    let seq1 = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 1, "scopeRevision": 1,
        "payload": {
            "kind": "caption", "turnId": "t-1", "outputGeneration": "gen-1",
            "role": "assistant", "segmentId": "seg-1", "utteranceId": "utt-1",
            "rev": 1, "op": "append", "text": "Hello "
        }
    })
    .to_string();
    session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: seq1,
            now_ms: 100,
        })
        .expect("seq1");

    // Seq 2: same rev (1) re-delivery must NOT double text
    let dup_rev = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 2, "scopeRevision": 1,
        "payload": {
            "kind": "caption", "turnId": "t-1", "outputGeneration": "gen-1",
            "role": "assistant", "segmentId": "seg-1", "utteranceId": "utt-1",
            "rev": 1, "op": "append", "text": "Hello "
        }
    })
    .to_string();
    session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: dup_rev,
            now_ms: 110,
        })
        .expect("dup rev");
    assert_eq!(session.snapshot().transcript_turns[0].text, "Hello ");

    // Seq 5 with higher scopeRevision 4 triggers gap resync without bumping binding.scope_revision
    let gap = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 5, "scopeRevision": 4,
        "payload": {
            "kind": "phase", "turnId": "t-1", "input": "listening", "output": "thinking"
        }
    })
    .to_string();
    let gap_res = session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: gap,
            now_ms: 120,
        })
        .expect("gap");
    assert!(!gap_res.accepted);
    assert!(session.snapshot().needs_resync);
    assert_eq!(
        session.snapshot().binding.expect("binding").scope_revision,
        1
    );

    // Stale snapshot (throughSeq 1 < last_seq 2) must be rejected without rewinding last_seq
    let stale_snap = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 1, "scopeRevision": 1,
        "payload": {
            "kind": "snapshot", "throughSeq": 1,
            "activeSegments": [], "recentFinals": [], "generations": [], "jobs": [], "notices": []
        }
    })
    .to_string();
    let stale_res = session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: stale_snap,
            now_ms: 125,
        })
        .expect("stale snap");
    assert!(!stale_res.accepted);
    assert_eq!(session.snapshot().last_seq, 2);
    assert!(session.snapshot().needs_resync);

    // Valid recovery snapshot at scopeRevision 1 carries full text with op: append -> must NOT duplicate
    let recovery_snap = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 6, "scopeRevision": 1,
        "payload": {
            "kind": "snapshot", "throughSeq": 6,
            "recentFinals": [{
                "firstSeq": 1,
                "caption": {
                    "turnId": "t-0", "role": "user", "segmentId": "seg-0",
                    "utteranceId": "utt-0", "rev": 1, "op": "final", "text": "Hi"
                }
            }],
            "activeSegments": [{
                "firstSeq": 2,
                "caption": {
                    "turnId": "t-1", "outputGeneration": "gen-1", "role": "assistant",
                    "segmentId": "seg-1", "utteranceId": "utt-1", "rev": 3,
                    "op": "append", "text": "Hello world"
                }
            }],
            "generations": [{ "turnId": "t-1", "outputGeneration": "gen-1", "cut": false }],
            "jobs": [],
            "notices": []
        }
    })
    .to_string();
    let snap_res = session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: recovery_snap,
            now_ms: 130,
        })
        .expect("recovery snap");
    assert!(snap_res.accepted);
    let snap = session.snapshot();
    assert!(!snap.needs_resync);
    assert_eq!(snap.last_seq, 6);
    assert_eq!(snap.transcript_turns.len(), 2);
    assert_eq!(snap.transcript_turns[0].text, "Hi");
    assert_eq!(snap.transcript_turns[1].text, "Hello world");
}

#[test]
fn p1_cut_generation_isolation_initial_gap_and_epoch_reconnect_reset() {
    let mut session = connect_live_session();

    // P1-3: Initial gap at last_seq == 0 (first frame seq == 3) requests Resync { afterSeq: 0 }
    let initial_gap = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 3, "scopeRevision": 2,
        "payload": { "kind": "phase", "turnId": "t-1", "input": "listening", "output": "thinking" }
    })
    .to_string();
    let res = session
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: initial_gap,
            now_ms: 10,
        })
        .expect("initial gap");
    assert!(!res.accepted);
    assert!(res.actions.iter().any(
        |a| matches!(a, LiveVoiceAction::SendControlFrame { raw_json } if raw_json.contains("\"afterSeq\":0"))
    ));
    assert_eq!(
        session.snapshot().binding.expect("binding").scope_revision,
        1
    );

    // Fresh session for P1-2 checks
    let mut s = connect_live_session();
    let play1 = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 1, "scopeRevision": 1,
        "payload": { "kind": "phase", "turnId": "t-1", "outputGeneration": "g-1", "input": "listening", "output": "playing" }
    })
    .to_string();
    s.apply(LiveVoiceEvent::IngestServerFrame {
        raw_json: play1,
        now_ms: 100,
    })
    .expect("play1");
    let cap1 = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 2, "scopeRevision": 1,
        "payload": { "kind": "caption", "turnId": "t-1", "outputGeneration": "g-1", "role": "assistant", "segmentId": "s-1", "utteranceId": "u-1", "rev": 1, "op": "append", "text": "Part 1" }
    })
    .to_string();
    s.apply(LiveVoiceEvent::IngestServerFrame {
        raw_json: cap1,
        now_ms: 110,
    })
    .expect("cap1");

    // Barge-in cuts g-1 and clears active_output_generation
    let cut = s
        .apply(LiveVoiceEvent::TriggerBargeIn {
            reason: Some("user_spoke".to_owned()),
            expected_output_generation: Some("g-1".to_owned()),
            expected_turn_id: None,
        })
        .expect("cut");
    assert!(cut.accepted);
    assert_eq!(s.snapshot().active_output_generation, None);

    // Delayed Append for cut g-1 must NOT mutate transcript
    let late_append = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 3, "scopeRevision": 1,
        "payload": { "kind": "caption", "turnId": "t-1", "outputGeneration": "g-1", "role": "assistant", "segmentId": "s-1", "utteranceId": "u-1", "rev": 2, "op": "append", "text": " SHOULD_NOT_APPEND" }
    })
    .to_string();
    s.apply(LiveVoiceEvent::IngestServerFrame {
        raw_json: late_append,
        now_ms: 120,
    })
    .expect("late");
    assert_eq!(s.snapshot().transcript_turns[0].text, "Part 1");

    // Playing phase with outputGeneration: None while cut_active must NOT resume Speaking
    let play_none = json!({
        "v": 2, "sessionId": "sess-1", "epoch": "ep-1", "seq": 4, "scopeRevision": 1,
        "payload": { "kind": "phase", "turnId": "t-1", "input": "listening", "output": "playing" }
    })
    .to_string();
    s.apply(LiveVoiceEvent::IngestServerFrame {
        raw_json: play_none,
        now_ms: 130,
    })
    .expect("play_none");
    assert_eq!(s.state(), LiveVoiceState::Interrupted);
    assert!(!s.snapshot().audio_playback_active);

    // After settling back to Listening, stale barge-in on g-1 or None must be rejected
    s.apply(LiveVoiceEvent::SettleInterrupted).expect("settle");
    let stale_barge = s
        .apply(LiveVoiceEvent::TriggerBargeIn {
            reason: None,
            expected_output_generation: Some("g-1".to_owned()),
            expected_turn_id: None,
        })
        .expect("stale barge");
    assert!(!stale_barge.accepted);

    // Reconnect clears per-epoch cut_generations so epoch-2 "g-1" plays normally
    s.apply(LiveVoiceEvent::TransportDropped {
        recoverable: true,
        retry_after_ms: Some(1000),
        reason: None,
    })
    .expect("drop");
    s.apply(LiveVoiceEvent::ReconnectSucceeded {
        started: sample_started("sess-2", "ep-2"),
    })
    .expect("reconnect");
    let ep2_play = json!({
        "v": 2, "sessionId": "sess-2", "epoch": "ep-2", "seq": 1, "scopeRevision": 1,
        "payload": { "kind": "phase", "turnId": "t-1", "outputGeneration": "g-1", "input": "listening", "output": "playing" }
    })
    .to_string();
    let ep2_res = s
        .apply(LiveVoiceEvent::IngestServerFrame {
            raw_json: ep2_play,
            now_ms: 200,
        })
        .expect("ep2");
    assert_eq!(ep2_res.state, LiveVoiceState::Speaking);
    assert!(ep2_res.audio_playback_active);
}

#[test]
fn the_shared_approval_frames_are_read_and_a_damaged_payload_is_refused() {
    let golden: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/live-v2-approval.json"
    ))
    .expect("golden frames");
    let binding = LiveV2SessionBinding {
        session_id: "s1".to_owned(),
        epoch: "e1".to_owned(),
        scope_revision: 1,
    };
    let parse =
        |frame: &serde_json::Value| parse_live_v2_server_frame(&frame.to_string(), &binding);
    for name in ["withApproval", "snapshotWithApproval", "withoutApproval"] {
        let frame = parse(&golden[name]).expect(name);
        assert_eq!(
            serde_json::to_value(&frame).expect("frame")["payload"],
            golden[name]["payload"]
        );
    }
    for (field, value) in [
        ("text", json!(" ")),
        ("digest", json!("")),
        ("action", json!("x".repeat(257))),
        ("note", json!("unknown")),
    ] {
        let mut bad = golden["withApproval"].clone();
        bad["payload"]["approval"][field] = value;
        assert!(parse(&bad).is_err(), "{field}");
    }
}
