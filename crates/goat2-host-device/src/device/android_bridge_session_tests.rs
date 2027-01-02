use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

use super::super::android_bridge_client::line_frames;
use super::super::test_support::bridge_phone::chat_screen;
use super::*;

fn pair() -> (Arc<AndroidBridgeSession>, BufReader<DuplexStream>) {
    let (host, phone) = tokio::io::duplex(64 * 1024);
    let (sink, stream) = line_frames(host);
    let session = AndroidBridgeSession::start(sink, stream, Arc::default(), ReplyLedger::default());
    session.set_live_epoch(Some(1));
    (Arc::new(session), BufReader::new(phone))
}

async fn next(phone: &mut BufReader<DuplexStream>, op: &str) -> Value {
    let mut line = String::new();
    phone.read_line(&mut line).await.unwrap();
    let request: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(request["op"], op, "{request}");
    request
}

async fn answer(phone: &mut BufReader<DuplexStream>, request: &Value, result: Value) {
    let line = json!({ "id": request["id"], "ok": true, "result": result }).to_string() + "\n";
    phone.get_mut().write_all(line.as_bytes()).await.unwrap();
}

async fn show(phone: &mut BufReader<DuplexStream>) {
    let request = next(phone, "observe").await;
    let mut screen = chat_screen();
    screen["snapshotId"] = json!("s1");
    answer(phone, &request, screen).await;
}

fn pause_and_resume(session: &AndroidBridgeSession) {
    session.raise_pause();
    assert!(session.finish_resume(session.pauses()));
    assert_eq!(session.level(), FenceLevel::Open);
}

/// Runs an operation, with a pause and a resume while it looks at the screen before it acts.
macro_rules! paused_midway {
    ($session:ident, $phone:ident, $call:expr) => {{
        let running = {
            let $session = $session.clone();
            tokio::spawn(async move { $call.await })
        };
        let look = next(&mut $phone, "observe").await;
        pause_and_resume(&$session);
        let mut screen = chat_screen();
        screen["snapshotId"] = json!("s1");
        answer(&mut $phone, &look, screen).await;
        let ended = running.await.unwrap().unwrap_err();
        assert_eq!(
            (ended.code.as_str(), ended.maybe_sent),
            ("control_lost", false)
        );
    }};
}

#[tokio::test]
async fn nothing_that_started_before_a_pause_acts_after_the_resume() {
    let (session, mut phone) = pair();
    let looking = session.clone();
    let looked = tokio::spawn(async move { looking.observe().await });
    show(&mut phone).await;
    looked.await.unwrap().unwrap();

    let far = Duration::from_millis(300);
    paused_midway!(session, phone, session.tap_point(150.0, 220.0, 1));
    paused_midway!(
        session,
        phone,
        session.swipe((900.0, 900.0), (900.0, 300.0), Duration::ZERO, far, 1)
    );
    paused_midway!(
        session,
        phone,
        session.type_text(None, BridgeText::new("hi"), 1)
    );
    paused_midway!(session, phone, session.press("back", 1));
    paused_midway!(session, phone, session.open_app("com.example.notes", 1));

    // An operation that only waited for its turn is as old as one that had started.
    let turn = session.input.lock().await;
    let waiting = {
        let session = session.clone();
        tokio::spawn(async move { session.press("home", 1).await })
    };
    // The test runs on one thread, so the operation gets as far as it can: to the lock.
    tokio::task::yield_now().await;
    pause_and_resume(&session);
    drop(turn);
    assert_eq!(waiting.await.unwrap().unwrap_err().code, "control_lost");

    // The next frame is the look of an operation given after the resume, so nothing else went out.
    let running = {
        let session = session.clone();
        tokio::spawn(async move {
            let hold = Duration::from_millis(650);
            session
                .swipe((900.0, 900.0), (900.0, 300.0), hold, far, 1)
                .await
        })
    };
    show(&mut phone).await;
    let drag = next(&mut phone, "swipe").await;
    assert_eq!(
        (&drag["params"]["holdMs"], &drag["params"]["durationMs"]),
        (&json!(650), &json!(300))
    );
    answer(&mut phone, &drag, json!({})).await;
    running.await.unwrap().unwrap();
}

#[tokio::test]
async fn pinch_and_rotate_validate_both_finger_paths_and_dispatch() {
    let (session, mut phone) = pair();
    let looked = tokio::spawn({
        let s = session.clone();
        async move { s.observe().await }
    });
    show(&mut phone).await;
    looked.await.unwrap().unwrap();

    let ms = Duration::from_millis(250);
    let pinched = tokio::spawn({
        let s = session.clone();
        async move { s.pinch((540.0, 1200.0), 1.5, Some(200.0), ms, 1).await }
    });
    show(&mut phone).await;
    let req = next(&mut phone, "pinch").await;
    assert_eq!(
        (&req["params"]["scale"], &req["params"]["spanPt"]),
        (&json!(1.5), &json!(200.0))
    );
    answer(&mut phone, &req, json!({})).await;
    pinched.await.unwrap().unwrap();

    let rotated = tokio::spawn({
        let s = session.clone();
        async move {
            s.rotate(
                (540.0, 1200.0),
                std::f64::consts::FRAC_PI_4,
                Some(120.0),
                ms,
                1,
            )
            .await
        }
    });
    show(&mut phone).await;
    let req = next(&mut phone, "rotate").await;
    assert_eq!(req["params"]["radiusPt"], json!(120.0));
    answer(&mut phone, &req, json!({})).await;
    rotated.await.unwrap().unwrap();

    // Password field intersecting only finger 2 (center is clear) is refused unsent.
    let blocked = tokio::spawn({
        let s = session.clone();
        async move { s.pinch((540.0, 1200.0), 2.0, Some(200.0), ms, 1).await }
    });
    let look = next(&mut phone, "observe").await;
    let mut screen = chat_screen();
    screen["snapshotId"] = json!("s1");
    screen["nodes"].as_array_mut().unwrap().push(json!({
        "ref": "@e9", "role": "edit_text", "bounds": { "x": 660, "y": 1180, "width": 100, "height": 40 },
        "enabled": true, "editable": true, "focused": false, "passwordField": true,
    }));
    answer(&mut phone, &look, screen).await;
    let err = blocked.await.unwrap().unwrap_err();
    assert_eq!(
        (err.code.as_str(), err.maybe_sent),
        ("secure_element_blocked", false)
    );
    paused_midway!(
        session,
        phone,
        session.pinch((540.0, 1200.0), 1.5, Some(200.0), ms, 1)
    );
}
