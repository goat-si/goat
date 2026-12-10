use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio_tungstenite::tungstenite::Message as ClientMsg;

use super::*;
use crate::speech::{
    AccelerationPreference, AccelerationStateMachine, LocalRelaySpeechBackend, SpeechServerEvent,
    SpeechService, router,
};

#[test]
fn in_process_audio_lock_rejects_concurrent_acquire_and_releases_on_drop() {
    let tmp = tempfile::tempdir().unwrap();
    let lock_path = default_lock_path(tmp.path());

    let owner1 = AudioLockOwner::current_process("dict-1", AudioCaptureKind::Dictation);
    let guard1 = AudioCaptureLock::try_acquire(&lock_path, owner1.clone()).expect("first acquire");
    assert_eq!(guard1.owner(), &owner1);
    assert!(lock_path.exists());

    // Second acquire on the same normalized path (even via a non-canonical relative segment)
    // immediately fails non-blockingly with Busy and reports the holding owner.
    let unnormalized = tmp
        .path()
        .join("speech")
        .join(".")
        .join("audio-capture.lock");
    let owner2 = AudioLockOwner::current_process("live-2", AudioCaptureKind::LiveVoice);
    let err = AudioCaptureLock::try_acquire(&unnormalized, owner2.clone())
        .expect_err("second concurrent acquire must fail with busy");
    match err {
        AudioLockError::Busy { holder, .. } => {
            assert_eq!(holder.as_ref(), Some(&owner1));
        }
        other => panic!("expected Busy error, got {other:?}"),
    }

    // Dropping the first guard releases the lock while keeping the lock file on disk.
    drop(guard1);
    assert!(lock_path.exists(), "lock file must never be unlinked");

    let guard2 =
        AudioCaptureLock::try_acquire(&lock_path, owner2.clone()).expect("re-acquire after drop");
    assert_eq!(guard2.owner(), &owner2);
}

#[cfg(unix)]
#[test]
fn symlink_audio_lock_path_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("real.lock");
    std::fs::write(&target, b"").unwrap();
    let link = tmp.path().join("symlink.lock");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let owner = AudioLockOwner::current_process("sym-1", AudioCaptureKind::Dictation);
    let err = AudioCaptureLock::try_acquire(&link, owner).expect_err("symlink lock must fail");
    assert!(
        matches!(err, AudioLockError::InvalidPath { .. }),
        "expected InvalidPath for symlink, got {err:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cross_process_flock_blocks_while_held_and_releases_on_sigkill_crash() {
    let tmp = tempfile::tempdir().unwrap();
    let lock_path = default_lock_path(tmp.path());
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let ready_file = tmp.path().join("lock.ready");
    let script = tmp.path().join("hold_lock.py");

    let lock_json = serde_json::to_string(lock_path.to_str().unwrap()).unwrap();
    let ready_json = serde_json::to_string(ready_file.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import fcntl, json, os, signal
lock_path = {lock_json}
ready_file = {ready_json}
fd = open(lock_path, 'a+')
fcntl.flock(fd.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
fd.seek(0)
fd.truncate()
fd.write(json.dumps({{'sessionId': 'ext-session', 'kind': 'live_voice', 'pid': os.getpid()}}) + '\n')
fd.flush()
with open(ready_file + '.tmp', 'w') as f:
    f.write(str(os.getpid()))
os.rename(ready_file + '.tmp', ready_file)
signal.pause()
"#
        ),
    )
    .unwrap();

    let mut child = tokio::process::Command::new("python3")
        .arg(&script)
        .kill_on_drop(true)
        .spawn()
        .expect("spawn lock holder child");

    // Wait for child to prove it holds flock before asserting contention.
    let mut child_pid: Option<u32> = None;
    for _ in 0..200 {
        if let Ok(text) = std::fs::read_to_string(&ready_file)
            && let Ok(pid) = text.trim().parse::<u32>()
        {
            child_pid = Some(pid);
            break;
        }
        // discipline-allow: test-fixed-sleep polling readiness marker written by child process
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let child_pid = child_pid.expect("child process never signaled lock acquisition");

    // Non-blocking acquire in parent MUST fail immediately with Busy + child metadata.
    let parent_owner = AudioLockOwner::current_process("parent-dict", AudioCaptureKind::Dictation);
    let err = AudioCaptureLock::try_acquire(&lock_path, parent_owner.clone())
        .expect_err("lock held by another process must fail non-blockingly");
    match err {
        AudioLockError::Busy { holder, .. } => {
            let holder = holder.expect("unix advisory flock exposes holder metadata");
            assert_eq!(holder.session_id, "ext-session");
            assert_eq!(holder.kind, AudioCaptureKind::LiveVoice);
            assert_eq!(holder.pid, child_pid);
        }
        other => panic!("expected Busy error, got {other:?}"),
    }

    // Abruptly crash the child process (SIGKILL) and reap it; the OS kernel must immediately
    // release the flock with no manual cleanup.
    child.kill().await.expect("SIGKILL child");
    let _ = child.wait().await;

    let acquired = AudioCaptureLock::try_acquire(&lock_path, parent_owner)
        .expect("OS releases flock immediately after holder crashes");
    assert_eq!(acquired.owner().session_id, "parent-dict");
}

#[tokio::test]
async fn ws_relay_acquire_audio_lock_prevents_collision_and_releases_on_close() {
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "lock-token".into(),
        std::sync::Arc::new(LocalRelaySpeechBackend),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = router(service.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Session 1 uses the default local dictation `start` payload (no acquireAudioLock flag needed)
    // and automatically acquires the cooperative host audio capture lock.
    let (mut ws1, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/mic-1?token=lock-token"
    ))
    .await
    .unwrap();
    ws1.send(ClientMsg::Text(
        json!({
            "type": "start",
            "sampleRateHz": 16000,
            "locale": "en"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let ready = tokio::time::timeout(Duration::from_secs(5), ws1.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMsg::Text(ready_txt) = ready else {
        panic!("expected Ready text frame");
    };
    assert!(matches!(
        serde_json::from_str::<SpeechServerEvent>(&ready_txt).unwrap(),
        SpeechServerEvent::Ready { .. }
    ));

    // Session 2 (default local live_voice) collides with session 1 -> non-blocking busy error.
    let (mut ws2, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/mic-2?token=lock-token"
    ))
    .await
    .unwrap();
    ws2.send(ClientMsg::Text(
        json!({
            "type": "start",
            "sampleRateHz": 16000,
            "captureKind": "live_voice"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let busy = tokio::time::timeout(Duration::from_secs(5), ws2.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMsg::Text(busy_txt) = busy else {
        panic!("expected Error text frame");
    };
    match serde_json::from_str::<SpeechServerEvent>(&busy_txt).unwrap() {
        SpeechServerEvent::Error { code, message } => {
            assert_eq!(code, "audio_capture_busy");
            assert!(message.contains("mic-1"), "message={message}");
        }
        other => panic!("expected audio_capture_busy Error, got {other:?}"),
    }

    // Binary-first local session also collides with session 1 rather than bypassing the lock.
    let (mut ws_bin, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/mic-bin?token=lock-token"
    ))
    .await
    .unwrap();
    ws_bin
        .send(ClientMsg::Binary(vec![0x11u8; 64].into()))
        .await
        .unwrap();
    let bin_busy = tokio::time::timeout(Duration::from_secs(5), ws_bin.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMsg::Text(bin_busy_txt) = bin_busy else {
        panic!("expected Error text frame for binary-first collision");
    };
    assert!(matches!(
        serde_json::from_str::<SpeechServerEvent>(&bin_busy_txt).unwrap(),
        SpeechServerEvent::Error { code, .. } if code == "audio_capture_busy"
    ));

    // A remote-mic session (`?remoteAudio=true`) does NOT contend for the host's local mic lock.
    let (mut ws_remote, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/remote-1?token=lock-token&remoteAudio=true"
    ))
    .await
    .unwrap();
    ws_remote
        .send(ClientMsg::Text(
            json!({"type": "start", "sampleRateHz": 16000})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let remote_ready = tokio::time::timeout(Duration::from_secs(5), ws_remote.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMsg::Text(remote_ready_txt) = remote_ready else {
        panic!("expected Ready text frame for remote session");
    };
    assert!(matches!(
        serde_json::from_str::<SpeechServerEvent>(&remote_ready_txt).unwrap(),
        SpeechServerEvent::Ready { .. }
    ));
    let _ = ws_remote.close(None).await;
    drop(ws_remote);

    // Closing session 1 releases the audio lock so session 3 succeeds cleanly.
    ws1.send(ClientMsg::Text(
        json!({"type": "cancel"}).to_string().into(),
    ))
    .await
    .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), ws1.next()).await;
    let _ = ws1.close(None).await;
    drop(ws1);

    // Wait until session 1 unregisters and drops its lock guard.
    for _ in 0..200 {
        if service.active_session_count() == 0 {
            break;
        }
        // discipline-allow: test-fixed-sleep waiting for server-side session teardown after WS close
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let (mut ws3, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/mic-3?token=lock-token"
    ))
    .await
    .unwrap();
    ws3.send(ClientMsg::Text(
        json!({
            "type": "start",
            "sampleRateHz": 16000,
            "acquireAudioLock": true
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let ready3 = tokio::time::timeout(Duration::from_secs(5), ws3.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMsg::Text(ready3_txt) = ready3 else {
        panic!("expected Ready text frame for session 3");
    };
    assert!(matches!(
        serde_json::from_str::<SpeechServerEvent>(&ready3_txt).unwrap(),
        SpeechServerEvent::Ready { .. }
    ));

    let _ = ws3.close(None).await;
    server.abort();
}

#[tokio::test]
async fn ws_relay_local_start_cannot_bypass_audio_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "lock-bypass-tok".into(),
        std::sync::Arc::new(LocalRelaySpeechBackend),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = router(service.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Session 1 holds the host cooperative audio capture lock.
    let (mut ws1, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/local-holder?token=lock-bypass-tok"
    ))
    .await
    .unwrap();
    ws1.send(ClientMsg::Text(
        json!({"type": "start", "sampleRateHz": 16000})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ready = tokio::time::timeout(Duration::from_secs(5), ws1.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMsg::Text(ready_txt) = ready else {
        panic!("expected Ready text frame for session 1");
    };
    assert!(matches!(
        serde_json::from_str::<SpeechServerEvent>(&ready_txt).unwrap(),
        SpeechServerEvent::Ready { .. }
    ));

    // Session 2 is a local connection attempting to disable locking via `acquireAudioLock: false`.
    // Local capture lock enforcement is host-authoritative, so this MUST fail with audio_capture_busy.
    let (mut ws2, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/local-bypass?token=lock-bypass-tok"
    ))
    .await
    .unwrap();
    ws2.send(ClientMsg::Text(
        json!({
            "type": "start",
            "sampleRateHz": 16000,
            "acquireAudioLock": false
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), ws2.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMsg::Text(reply_txt) = reply else {
        panic!("expected Error text frame for bypass attempt");
    };
    match serde_json::from_str::<SpeechServerEvent>(&reply_txt).unwrap() {
        SpeechServerEvent::Error { code, message } => {
            assert_eq!(code, "audio_capture_busy");
            assert!(message.contains("local-holder"), "message={message}");
        }
        other => {
            panic!("expected audio_capture_busy Error on acquireAudioLock=false, got {other:?}")
        }
    }

    let _ = ws1.close(None).await;
    let _ = ws2.close(None).await;
    server.abort();
}
