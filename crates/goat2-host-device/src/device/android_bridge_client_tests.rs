use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

use super::super::android_bridge_protocol::{
    BridgeBounds, BridgeResponse, BridgeText, NotificationReplyResult, NotificationsResult,
    ObserveResult, ResolveUrlResult, ScreenshotResult,
};
use super::*;

const SOON: Duration = Duration::from_secs(10);

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/android_bridge_v1.json")).unwrap()
}

/// A client on a raw stream, and the phone's end of it.
fn pair() -> (Arc<AndroidBridgeClient>, BufReader<DuplexStream>) {
    let (host, phone) = tokio::io::duplex(64 * 1024);
    let (sink, stream) = line_frames(host);
    let client = AndroidBridgeClient::start(sink, stream, Arc::new(|_| {}));
    client.set_live_epoch(Some(7));
    (Arc::new(client), BufReader::new(phone))
}

async fn next(phone: &mut BufReader<DuplexStream>) -> Value {
    let mut line = String::new();
    phone.read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).unwrap()
}

async fn say(phone: &mut BufReader<DuplexStream>, frame: Value) {
    let line = format!("{frame}\n");
    phone.get_mut().write_all(line.as_bytes()).await.unwrap();
}

fn pass(client: &AndroidBridgeClient) -> ControlPass {
    client.admit(7).unwrap()
}

fn tap() -> BridgeCommand {
    BridgeCommand::Tap {
        x: 1.0,
        y: 2.0,
        snapshot_id: None,
    }
}

#[test]
fn every_shared_vector_reads_and_writes_the_same() {
    let v = vectors();
    assert_eq!(
        v["protocol"],
        super::super::android_bridge_protocol::ANDROID_BRIDGE_PROTOCOL
    );
    let mut ops = std::collections::BTreeSet::new();
    for frame in v["requests"].as_array().unwrap() {
        let request: BridgeRequest = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(&serde_json::to_value(&request).unwrap(), frame);
        ops.insert(frame["op"].as_str().unwrap().to_owned());
    }
    assert_eq!(ops.len(), 16, "every operation has a vector: {ops:?}");
    for entry in v["responses"].as_array().unwrap() {
        let raw = entry["frame"].to_string();
        let Some(BridgeInbound::Response(response)) = BridgeInbound::parse(raw.as_bytes()) else {
            panic!("{raw}");
        };
        let result = response.result.unwrap();
        let op = entry["op"].as_str().unwrap();
        let read = match op {
            "health" => serde_json::from_value::<HealthResult>(result).is_ok(),
            "observe" => serde_json::from_value::<ObserveResult>(result)
                .is_ok_and(|r| r.sanitized().is_some_and(|r| r.nodes.len() == 2)),
            "screenshot" => serde_json::from_value::<ScreenshotResult>(result).is_ok(),
            "notifications_list" => serde_json::from_value::<NotificationsResult>(result)
                .is_ok_and(|r| r.sanitized().notifications.len() == 1),
            "notification_reply" => {
                serde_json::from_value::<NotificationReplyResult>(result).is_ok()
            }
            "control_state" => serde_json::from_value::<ControlStateResult>(result).is_ok(),
            "resolve_url" => serde_json::from_value::<ResolveUrlResult>(result).is_ok(),
            _ => false,
        };
        assert!(read, "{op}");
    }
    for frame in v["refusals"].as_array().unwrap() {
        let response: BridgeResponse = serde_json::from_value(frame.clone()).unwrap();
        assert!(!response.ok);
        let error = response.error.unwrap();
        assert_eq!(safe_code(&error.code).0, error.code);
    }
    for frame in v["events"].as_array().unwrap() {
        let event: BridgeEvent = serde_json::from_value(frame.clone()).unwrap();
        assert_ne!(event.event, BridgeEventKind::Unknown);
        assert_eq!(&serde_json::to_value(&event).unwrap(), frame);
    }
}

#[test]
fn text_and_phone_messages_never_show_in_debug_output() {
    let command = BridgeCommand::Type {
        text: BridgeText::new("s3cret"),
        vault_secret: true,
        snapshot_id: None,
        ref_id: None,
    };
    let error: BridgeResponse = serde_json::from_value(json!({
        "id": "1", "ok": false, "error": { "code": "S3CRET echo", "message": "s3cret" },
    }))
    .unwrap();
    let shown = format!("{command:?} {:?}", error.error);
    assert!(!shown.to_lowercase().contains("s3cret"), "{shown}");
}

#[tokio::test]
async fn an_unanswered_input_is_unknown_and_an_unanswered_read_is_not() {
    let (client, mut phone) = pair();
    let short = Duration::from_millis(50);
    let lost = client
        .call_raw(tap(), Some(pass(&client)), short)
        .await
        .unwrap_err();
    assert!(lost.maybe_sent, "the phone may have tapped");
    assert_eq!(next(&mut phone).await["op"], "tap");
    let read = client
        .call_raw(BridgeCommand::Observe {}, None, short)
        .await;
    assert!(!read.unwrap_err().maybe_sent);
}

#[tokio::test]
async fn input_needs_the_live_lease_and_a_lost_one_is_never_written() {
    let (client, mut phone) = pair();
    let live = pass(&client);
    for refused in [
        client.call_raw(tap(), None, SOON).await.unwrap_err(),
        client.admit(6).unwrap_err(),
    ] {
        assert_eq!(
            (refused.code.as_str(), refused.maybe_sent),
            ("control_lost", false)
        );
    }
    client.set_live_epoch(None);
    assert!(client.call_raw(tap(), Some(live), SOON).await.is_err());
    // The first thing on the wire is the read after them.
    let reader = client.clone();
    let read =
        tokio::spawn(async move { reader.call_raw(BridgeCommand::Observe {}, None, SOON).await });
    let request = next(&mut phone).await;
    assert_eq!(request["op"], "observe");
    say(
        &mut phone,
        json!({ "id": request["id"], "ok": true, "result": {} }),
    )
    .await;
    read.await.unwrap().unwrap();
}

#[tokio::test]
async fn pause_and_revoke_block_and_only_an_answered_resume_opens() {
    let (client, mut phone) = pair();
    let given = pass(&client);
    say(
        &mut phone,
        json!({ "event": "paused", "tsMs": 1, "payload": {} }),
    )
    .await;
    assert_eq!(
        client.level_changed(FenceMark::START).await.level,
        FenceLevel::Paused
    );
    assert_eq!(
        client
            .call_raw(tap(), Some(given), SOON)
            .await
            .unwrap_err()
            .code,
        "paused"
    );
    // Another pause lands while the resume is on its way: the older resume does not undo it.
    let resuming = client.clone();
    let pauses = client.pauses();
    let resume = tokio::spawn(async move { resuming.ask_resume(SOON).await });
    let request = next(&mut phone).await;
    assert_eq!(request["params"]["action"], "resume");
    client.raise_pause();
    let running =
        json!({ "id": request["id"], "ok": true, "result": { "paused": false, "revoked": false } });
    say(&mut phone, running).await;
    resume.await.unwrap().unwrap();
    assert!(!client.finish_resume(pauses));
    assert_eq!(client.level(), FenceLevel::Paused);

    // A newer pause is a change of its own, although the level stays the same.
    let paused = client.mark();
    client.raise_pause();
    assert_ne!(client.level_changed(paused).await, paused);

    let paused = client.mark();
    say(
        &mut phone,
        json!({ "event": "revoked", "tsMs": 1, "payload": {} }),
    )
    .await;
    assert_eq!(
        client.level_changed(paused).await.level,
        FenceLevel::Revoked
    );
    let read = client.call_raw(BridgeCommand::Observe {}, None, SOON).await;
    assert_eq!(read.unwrap_err().code, "revoked");
}

#[tokio::test]
async fn an_input_that_waited_through_a_pause_and_a_resume_is_never_written() {
    let (client, mut phone) = pair();
    // More than the stream takes at once, so the writer waits for the phone with this one.
    let long = BridgeCommand::Type {
        text: BridgeText::new("x".repeat(200_000)),
        vault_secret: false,
        snapshot_id: None,
        ref_id: None,
    };
    let given = pass(&client);
    let mut calls = Vec::new();
    for command in [long, tap()] {
        let caller = client.clone();
        calls.push(tokio::spawn(async move {
            caller.call_raw(command, Some(given), SOON).await
        }));
        while client.pending.lock().unwrap().len() < calls.len() {
            tokio::task::yield_now().await;
        }
    }
    // The lease of the input is live again right after the resume.
    client.raise_pause();
    assert!(client.finish_resume(client.pauses()));
    assert_eq!(client.level(), FenceLevel::Open);
    let stale = client.call_raw(tap(), Some(given), SOON).await.unwrap_err();
    assert_eq!(stale.code, "control_lost");

    assert_eq!(next(&mut phone).await["op"], "type");
    let dropped = calls.pop().unwrap().await.unwrap().unwrap_err();
    assert_eq!(
        (dropped.code.as_str(), dropped.maybe_sent),
        ("control_lost", false)
    );
    // The next thing on the wire is what was given after the resume.
    let caller = client.clone();
    let fresh = pass(&client);
    let after = tokio::spawn(async move { caller.call_raw(tap(), Some(fresh), SOON).await });
    let request = next(&mut phone).await;
    assert_eq!(
        (&request["op"], &request["id"]),
        (&json!("tap"), &json!("3"))
    );
    say(&mut phone, json!({ "id": "3", "ok": true, "result": {} })).await;
    after.await.unwrap().unwrap();
}

/// The writer had a frame in hand when the phone was paused and resumed. Nothing here can take it back, so the phone has to be
/// able to tell.
#[tokio::test]
async fn an_input_names_the_pause_epoch_it_was_admitted_under() {
    let (client, mut phone) = pair();
    let ask = |command, given| {
        let caller = client.clone();
        tokio::spawn(async move { caller.call_raw(command, given, SOON).await })
    };
    let first = ask(tap(), Some(pass(&client)));
    let request = next(&mut phone).await;
    assert!(request.get("pauseEpoch").is_none(), "the phone named none");
    let answer = json!({ "id": request["id"], "ok": true, "result": { "pauseEpoch": 4 } });
    say(&mut phone, answer).await;
    first.await.unwrap().unwrap();

    let given = pass(&client);
    say(
        &mut phone,
        json!({ "event": "service_state", "tsMs": 1, "payload": { "paused": false, "pauseEpoch": 5 } }),
    )
    .await;
    // Read after the event, so the epoch has arrived.
    let read = ask(BridgeCommand::Observe {}, None);
    let request = next(&mut phone).await;
    assert!(request.get("pauseEpoch").is_none(), "looking is no input");
    say(
        &mut phone,
        json!({ "id": request["id"], "ok": true, "result": {} }),
    )
    .await;
    read.await.unwrap().unwrap();
    for (given, epoch) in [(given, 4), (pass(&client), 5)] {
        let _input = ask(tap(), Some(given));
        assert_eq!(next(&mut phone).await["pauseEpoch"], epoch);
    }
}

#[tokio::test]
async fn the_first_reason_a_connection_ended_for_is_the_one_told() {
    // The phone hangs up.
    let (client, phone) = pair();
    drop(phone);
    client.level_changed(FenceMark::START).await;
    client.close(DisconnectCause::ClosedByHost);
    let read = client.call_raw(BridgeCommand::Observe {}, None, SOON).await;
    let read = read.unwrap_err();
    assert_eq!(read.code, "disconnected");
    assert_eq!(read.cause, Some(DisconnectCause::LinkDropped));

    // This host ends it while a call waits.
    let (client, mut phone) = pair();
    let reader = client.clone();
    let read =
        tokio::spawn(async move { reader.call_raw(BridgeCommand::Observe {}, None, SOON).await });
    next(&mut phone).await;
    client.close(DisconnectCause::Replaced);
    let read = read.await.unwrap().unwrap_err();
    assert_eq!(read.cause, Some(DisconnectCause::Replaced));

    // The person takes the access back.
    let (client, mut phone) = pair();
    say(
        &mut phone,
        json!({ "event": "revoked", "tsMs": 1, "payload": {} }),
    )
    .await;
    client.level_changed(FenceMark::START).await;
    drop(phone);
    let refused = client.admit(7).unwrap_err();
    assert_eq!(refused.cause, Some(DisconnectCause::RevokedOnPhone));

    // This host takes it back, and the phone confirms that with the same event.
    let (client, mut phone) = pair();
    client.will_end(DisconnectCause::Unpaired);
    say(
        &mut phone,
        json!({ "event": "revoked", "tsMs": 1, "payload": {} }),
    )
    .await;
    client.level_changed(FenceMark::START).await;
    assert_eq!(client.cause(), Some(DisconnectCause::Unpaired));
}

#[tokio::test]
async fn a_missing_service_names_its_cause_and_never_the_phones_words() {
    for (said, want) in [
        (
            json!("turned_off"),
            Some(DisconnectCause::AccessibilityTurnedOff),
        ),
        (json!("hunter2"), Some(DisconnectCause::Other)),
        (Value::Null, None),
    ] {
        let (client, mut phone) = pair();
        let reader = client.clone();
        let read =
            tokio::spawn(
                async move { reader.call_raw(BridgeCommand::Observe {}, None, SOON).await },
            );
        let id = next(&mut phone).await["id"].clone();
        let error = json!({
            "code": "accessibility_unavailable", "message": "off", "retryable": false,
            "disconnectReason": said,
        });
        say(&mut phone, json!({ "id": id, "ok": false, "error": error })).await;
        let read = read.await.unwrap().unwrap_err();
        assert_eq!(read.cause, want);
        assert!(!format!("{read:?}").contains("hunter2"));
    }
}

#[tokio::test]
async fn a_broken_oversized_or_closed_stream_ends_the_connection() {
    let (client, mut phone) = pair();
    let reader = client.clone();
    let read =
        tokio::spawn(async move { reader.call_raw(BridgeCommand::Observe {}, None, SOON).await });
    next(&mut phone).await;
    say(&mut phone, json!("not a frame")).await;
    // Unreadable frames are skipped; one without an end is not.
    let endless = vec![b'x'; MAX_INBOUND_FRAME_BYTES + 2];
    let _ = phone.get_mut().write_all(&endless).await;
    assert_eq!(read.await.unwrap().unwrap_err().code, "disconnected");
    assert_eq!(client.level(), FenceLevel::Closed);
    assert_eq!(client.cause(), Some(DisconnectCause::ProtocolError));

    // A connection that is over takes no new pause.
    client.raise_pause();
    assert!(!client.is_paused());

    let (client, phone) = pair();
    drop(phone);
    assert_eq!(
        client.level_changed(FenceMark::START).await.level,
        FenceLevel::Closed
    );
}

#[tokio::test]
async fn calls_are_bounded_and_an_abandoned_one_frees_its_place() {
    let (client, _phone) = pair();
    let mut waiting = Vec::new();
    for _ in 0..MAX_IN_FLIGHT {
        let caller = client.clone();
        waiting.push(tokio::spawn(async move {
            caller.call_raw(BridgeCommand::Observe {}, None, SOON).await
        }));
    }
    while client.pending.lock().unwrap().len() < MAX_IN_FLIGHT {
        tokio::task::yield_now().await;
    }
    let busy = client.call_raw(BridgeCommand::Observe {}, None, SOON).await;
    let busy = busy.unwrap_err();
    assert_eq!((busy.code.as_str(), busy.retryable), ("busy", true));
    for call in waiting {
        call.abort();
        let _ = call.await;
    }
    assert!(client.pending.lock().unwrap().is_empty());
    let large = BridgeCommand::Type {
        text: BridgeText::new("x".repeat(MAX_OUTBOUND_FRAME_BYTES)),
        vault_secret: false,
        snapshot_id: None,
        ref_id: None,
    };
    let large = client
        .call_raw(large, Some(pass(&client)), SOON)
        .await
        .unwrap_err();
    assert_eq!(large.code, "request_too_large");
}

#[test]
fn a_line_touches_what_it_passes_through() {
    let field: BridgeBounds =
        serde_json::from_value(json!({ "x": 100, "y": 100, "width": 50, "height": 20 })).unwrap();
    for (from, to, touches) in [
        ((120.0, 0.0), (120.0, 500.0), true),
        ((0.0, 0.0), (300.0, 220.0), true),
        ((100.0, 100.0), (100.0, 100.0), true),
        ((0.0, 110.0), (99.0, 110.0), false),
        ((0.0, 121.0), (300.0, 121.0), false),
        ((0.0, 130.0), (130.0, 0.0), false),
        ((99.0, 99.0), (99.0, 99.0), false),
    ] {
        assert_eq!(field.crossed_by(from, to), touches, "{from:?} to {to:?}");
        assert_eq!(field.crossed_by(to, from), touches, "{to:?} to {from:?}");
    }
}

#[test]
fn a_pause_is_read_whatever_else_the_event_says() {
    for frame in [
        r#"{"event":"paused","tsMs":"soon"}"#,
        r#"{"event":"paused","tsMs":-1,"payload":7}"#,
    ] {
        let Some(BridgeInbound::Event(event)) = BridgeInbound::parse(frame.as_bytes()) else {
            panic!("ignored: {frame}");
        };
        assert_eq!(event.event, BridgeEventKind::Paused);
    }
}
