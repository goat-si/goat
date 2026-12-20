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
}
