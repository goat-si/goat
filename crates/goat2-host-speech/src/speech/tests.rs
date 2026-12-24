use std::io::Cursor;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, ReadBuf};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message as ClientMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::StatusCode;

use super::*;

struct MockSpeechBackend {
    gate: Option<watch::Receiver<bool>>,
    first_chunk_entered: Option<Arc<tokio::sync::Notify>>,
    fail_on_gpu: bool,
    chunks_seen: AtomicUsize,
}

impl MockSpeechBackend {
    fn simple() -> Arc<Self> {
        Arc::new(Self {
            gate: None,
            first_chunk_entered: None,
            fail_on_gpu: false,
            chunks_seen: AtomicUsize::new(0),
        })
    }

    fn gated(gate: watch::Receiver<bool>, entered: Arc<tokio::sync::Notify>) -> Arc<Self> {
        Arc::new(Self {
            gate: Some(gate),
            first_chunk_entered: Some(entered),
            fail_on_gpu: false,
            chunks_seen: AtomicUsize::new(0),
        })
    }

    fn gpu_crashing() -> Arc<Self> {
        Arc::new(Self {
            gate: None,
            first_chunk_entered: None,
            fail_on_gpu: true,
            chunks_seen: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl SpeechBackend for MockSpeechBackend {
    async fn transcribe_chunk(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        pcm16: &[u8],
        accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        if let Some(entered) = &self.first_chunk_entered {
            entered.notify_waiters();
        }
        if let Some(gate) = &self.gate {
            let mut rx = gate.clone();
            let _ = rx.wait_for(|open| *open).await;
        }
        if self.fail_on_gpu && accelerator.is_gpu() {
            return Err(SpeechBackendError::Crash(CrashKind::GpuInitFailed {
                detail: "simulated gpu init failure".to_owned(),
            }));
        }
        let idx = self.chunks_seen.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(Some(format!(
            "chunk-{idx}:{}b:{}",
            pcm16.len(),
            accelerator.label()
        )))
    }

    async fn finish_session(
        &self,
        _session_id: &str,
        config: &SpeechSessionConfig,
        total_bytes: u64,
        accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        if self.fail_on_gpu && accelerator.is_gpu() {
            return Err(SpeechBackendError::Crash(CrashKind::DeviceLost {
                detail: "simulated gpu device lost".to_owned(),
            }));
        }
        let locale = config.locale.as_deref().unwrap_or("auto");
        Ok(format!(
            "final:{total_bytes}b:{}:{}:{}",
            config.sample_rate_hz,
            locale,
            accelerator.label()
        ))
    }
}

async fn spawn_speech_server(service: Arc<SpeechService>) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let port = listener.local_addr().expect("local_addr").port();
    let app = router(service);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, handle)
}

async fn recv_json_event(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> SpeechServerEvent {
    let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("timed out waiting for speech WS frame")
        .expect("stream ended before expected event")
        .expect("ws frame ok");
    match msg {
        ClientMsg::Text(text) => {
            serde_json::from_str::<SpeechServerEvent>(&text).expect("valid SpeechServerEvent JSON")
        }
        other => panic!("expected text JSON event, got {other:?}"),
    }
}

#[tokio::test]
async fn speech_ws_rejects_bad_auth_invalid_session_id_and_duplicate_session() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "secret-token-123".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Auto, true, "gpu0"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    // Missing token -> 401
    let err = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws/speech/sess-1"))
        .await
        .expect_err("missing token must fail");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected HTTP 401, got {other:?}"),
    }

    // Wrong token -> 401
    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/sess-1?token=wrong"
    ))
    .await
    .expect_err("wrong token must fail");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected HTTP 401, got {other:?}"),
    }

    // Invalid session id -> 400
    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/bad$id?token=secret-token-123"
    ))
    .await
    .expect_err("invalid session_id must fail");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        }
        other => panic!("expected HTTP 400, got {other:?}"),
    }

    // Valid Bearer auth opens session; duplicate session_id gets 409 Conflict
    let mut req = format!("ws://127.0.0.1:{port}/ws/speech/dup-sess")
        .into_client_request()
        .expect("request");
    req.headers_mut().insert(
        "Authorization",
        "Bearer secret-token-123".parse().expect("header"),
    );
    let (mut ws1, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("bearer auth succeeds");

    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/dup-sess?token=secret-token-123"
    ))
    .await
    .expect_err("duplicate session must fail");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::CONFLICT);
        }
        other => panic!("expected HTTP 409, got {other:?}"),
    }

    let _ = ws1.close(None).await;
    server.abort();
}

#[tokio::test]
async fn speech_ws_full_lifecycle_and_odd_pcm16_rejection() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-live".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Auto, true, "gpu0"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/session_ok-1?token=tok-live"
    ))
    .await
    .expect("ws connect");

    // 1. Start session
    ws.send(ClientMsg::Text(
        json!({"type": "start", "sampleRateHz": 16000, "locale": "en"})
            .to_string()
            .into(),
    ))
    .await
    .expect("send start");

    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Ready {
            session_id: "session_ok-1".to_owned(),
            sample_rate_hz: 16000,
            locale: Some("en".to_owned()),
            max_buffered_bytes: SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
            accelerator: "gpu".to_owned(),
        }
    );

    // 2. Odd-length binary PCM16 frame -> invalid_pcm16 error without disconnecting
    ws.send(ClientMsg::Binary(vec![0u8; 3].into()))
        .await
        .expect("send odd frame");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Error { code, .. } => assert_eq!(code, "invalid_pcm16"),
        other => panic!("expected invalid_pcm16 error, got {other:?}"),
    }

    // 3. Valid PCM16 frames -> partial transcripts
    ws.send(ClientMsg::Binary(vec![1u8; 3200].into()))
        .await
        .expect("send valid pcm16");
    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Partial {
            session_id: "session_ok-1".to_owned(),
            text: "chunk-1:3200b:gpu".to_owned(),
            accelerator: "gpu".to_owned(),
        }
    );

    // 4. Finish -> final transcript + closed
    ws.send(ClientMsg::Text(
        json!({"type": "finish"}).to_string().into(),
    ))
    .await
    .expect("send finish");

    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Final {
            session_id: "session_ok-1".to_owned(),
            text: "final:3200b:16000:en:gpu".to_owned(),
            total_bytes: 3200,
            accelerator: "gpu".to_owned(),
        }
    );
    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Closed {
            session_id: "session_ok-1".to_owned(),
            reason: "finished".to_owned(),
        }
    );

    service.shutdown().await;
    assert_eq!(service.active_session_count(), 0);
    server.abort();
}

#[tokio::test]
async fn speech_ws_enforces_128kib_backpressure_bound_and_recovers_after_drain() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (gate_tx, gate_rx) = watch::channel(false);
    let entered = Arc::new(tokio::sync::Notify::new());
    let backend = MockSpeechBackend::gated(gate_rx, entered.clone());
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-bp".to_owned(),
        backend,
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "none"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/bp-session?token=tok-bp"
    ))
    .await
    .expect("ws connect");

    ws.send(ClientMsg::Text(
        json!({"type": "start", "sampleRateHz": 16000})
            .to_string()
            .into(),
    ))
    .await
    .expect("send start");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Ready {
            max_buffered_bytes, ..
        } => assert_eq!(max_buffered_bytes, 131_072),
        other => panic!("expected Ready, got {other:?}"),
    }

    // Push first 64 KiB chunk and wait until consumer holds it in-flight at the gate.
    let notified = entered.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    ws.send(ClientMsg::Binary(vec![0x11; 64 * 1024].into()))
        .await
        .expect("send chunk 1");
    tokio::time::timeout(Duration::from_secs(5), notified)
        .await
        .expect("consumer entered first chunk");

    // Push second 64 KiB chunk -> fills buffer to exact 128 KiB (131,072 bytes).
    ws.send(ClientMsg::Binary(vec![0x22; 64 * 1024].into()))
        .await
        .expect("send chunk 2");

    // Push a third 4 KiB chunk -> MUST trigger backpressure and NEVER exceed 131,072 bytes.
    ws.send(ClientMsg::Binary(vec![0x33; 4096].into()))
        .await
        .expect("send overflow chunk");

    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Backpressure {
            session_id: "bp-session".to_owned(),
            buffered_bytes: SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
            limit_bytes: SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
            dropped_bytes: 4096,
        }
    );
    assert!(
        service.high_water_buffered_bytes() <= SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
        "high-water mark {} exceeded 128 KiB",
        service.high_water_buffered_bytes()
    );

    // Release gate so queued 128 KiB drains cleanly.
    gate_tx.send_replace(true);
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Partial { text, .. } => assert_eq!(text, "chunk-1:65536b:cpu"),
        other => panic!("expected partial 1, got {other:?}"),
    }
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Partial { text, .. } => assert_eq!(text, "chunk-2:65536b:cpu"),
        other => panic!("expected partial 2, got {other:?}"),
    }

    // Now that buffer drained, a new 1024-byte PCM16 chunk succeeds!
    ws.send(ClientMsg::Binary(vec![0x44; 1024].into()))
        .await
        .expect("send post-drain chunk");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Partial { text, .. } => assert_eq!(text, "chunk-3:1024b:cpu"),
        other => panic!("expected partial 3, got {other:?}"),
    }

    ws.send(ClientMsg::Text(
        json!({"type": "finish"}).to_string().into(),
    ))
    .await
    .expect("send finish");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Final { total_bytes, .. } => {
            assert_eq!(total_bytes, (128 * 1024 + 1024) as u64);
        }
        other => panic!("expected Final, got {other:?}"),
    }
    assert!(service.high_water_buffered_bytes() <= SPEECH_PCM_BACKPRESSURE_MAX_BYTES);

    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn speech_service_shutdown_drains_active_sessions_and_rejects_new_ones() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (_gate_tx, gate_rx) = watch::channel(false);
    let entered = Arc::new(tokio::sync::Notify::new());
    let backend = MockSpeechBackend::gated(gate_rx, entered.clone());
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-sd".to_owned(),
        backend,
        AccelerationStateMachine::new(AccelerationPreference::Auto, true, "gpu0"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/active-1?token=tok-sd"
    ))
    .await
    .expect("ws connect");

    let notified = entered.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    ws.send(ClientMsg::Binary(vec![0u8; 512].into()))
        .await
        .expect("send pcm16");
    tokio::time::timeout(Duration::from_secs(5), notified)
        .await
        .expect("consumer active");
    assert_eq!(service.active_session_count(), 1);

    // Shutdown cleanly closes blocked session and drains count to 0.
    service.shutdown().await;
    assert_eq!(service.active_session_count(), 0);

    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Closed {
            session_id: "active-1".to_owned(),
            reason: "shutdown".to_owned(),
        }
    );

    // New connections after shutdown get 503 Service Unavailable.
    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/after-sd?token=tok-sd"
    ))
    .await
    .expect_err("post-shutdown must fail");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
        other => panic!("expected HTTP 503, got {other:?}"),
    }

    server.abort();
}

#[tokio::test]
async fn speech_ws_gpu_crash_falls_back_to_cpu_and_transcribes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-fb".to_owned(),
        MockSpeechBackend::gpu_crashing(),
        AccelerationStateMachine::new(AccelerationPreference::Auto, true, "metal-0"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/fb-sess?token=tok-fb"
    ))
    .await
    .expect("ws connect");

    ws.send(ClientMsg::Text(
        json!({"type": "start", "sampleRateHz": 16000})
            .to_string()
            .into(),
    ))
    .await
    .expect("send start");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Ready { accelerator, .. } => assert_eq!(accelerator, "gpu"),
        other => panic!("expected Ready(gpu), got {other:?}"),
    }

    ws.send(ClientMsg::Binary(vec![0x55; 1600].into()))
        .await
        .expect("send chunk");

    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Fallback {
            previous_backend,
            active_backend,
            ..
        } => {
            assert_eq!(previous_backend, "gpu");
            assert_eq!(active_backend, "cpu");
        }
        other => panic!("expected Fallback event, got {other:?}"),
    }
    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Partial {
            session_id: "fb-sess".to_owned(),
            text: "chunk-1:1600b:cpu".to_owned(),
            accelerator: "cpu".to_owned(),
        }
    );

    ws.send(ClientMsg::Text(
        json!({"type": "finish"}).to_string().into(),
    ))
    .await
    .expect("send finish");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Final { accelerator, .. } => assert_eq!(accelerator, "cpu"),
        other => panic!("expected Final(cpu), got {other:?}"),
    }

    assert_eq!(service.fallback().active_backend(), ActiveAccelerator::Cpu);
    service.shutdown().await;
    server.abort();
}

#[test]
fn acceleration_state_machine_transitions_and_stickiness() {
    let base = Instant::now();
    let sm = AccelerationStateMachine::with_config(
        AccelerationPreference::Auto,
        true,
        "gpu-primary",
        FallbackConfig {
            fatal_gpu_threshold: 1,
            worker_crash_threshold: 2,
            window: Duration::from_secs(60),
        },
    );

    assert_eq!(
        sm.active_backend(),
        ActiveAccelerator::Gpu {
            device: "gpu-primary".to_owned()
        }
    );

    // First generic process crash does not trigger fallback yet (threshold = 2).
    let d1 = sm.record_crash_at(
        CrashKind::ProcessCrash {
            exit_code: Some(139),
        },
        base,
    );
    assert!(!d1.fallback_triggered);
    assert!(d1.active_backend.is_gpu());

    // Second generic process crash within window triggers sticky CPU fallback.
    let d2 = sm.record_crash_at(
        CrashKind::Timeout {
            detail: "stalled".to_owned(),
        },
        base + Duration::from_secs(10),
    );
    assert!(d2.fallback_triggered);
    assert_eq!(d2.active_backend, ActiveAccelerator::Cpu);
    assert_eq!(sm.active_backend(), ActiveAccelerator::Cpu);
    assert!(sm.snapshot().fallback_active);

    // Reset restores GPU; fatal DeviceLost triggers immediate fallback on 1st occurrence.
    assert!(sm.reset_to_preferred().is_gpu());
    let d3 = sm.record_crash_at(
        CrashKind::DeviceLost {
            detail: "reset".to_owned(),
        },
        base + Duration::from_secs(20),
    );
    assert!(d3.fallback_triggered);
    assert_eq!(d3.active_backend, ActiveAccelerator::Cpu);

    // Explicit CPU preference stays on CPU.
    assert_eq!(
        sm.set_preference(AccelerationPreference::Cpu),
        ActiveAccelerator::Cpu
    );
    let d4 = sm.record_crash_at(CrashKind::ProcessCrash { exit_code: Some(1) }, base);
    assert!(!d4.fallback_triggered);
    assert_eq!(d4.active_backend, ActiveAccelerator::Cpu);
}

struct InterruptedReader {
    data: Vec<u8>,
    pos: usize,
    fail_after: Option<usize>,
}

impl AsyncRead for InterruptedReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if let Some(limit) = self.fail_after
            && self.pos >= limit
        {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "simulated network interruption",
            )));
        }
        if self.pos >= self.data.len() {
            return Poll::Ready(Ok(()));
        }
        let max_end = self
            .fail_after
            .map_or(self.data.len(), |l| l.min(self.data.len()));
        let avail = max_end - self.pos;
        let to_copy = avail.min(buf.remaining());
        buf.put_slice(&self.data[self.pos..self.pos + to_copy]);
        self.pos += to_copy;
        Poll::Ready(Ok(()))
    }
}

struct MockModelSource {
    payload: Vec<u8>,
    interrupt_first_at: Option<usize>,
    ignore_range: bool,
    calls: Mutex<Vec<u64>>,
}

#[async_trait]
impl ModelByteSource for MockModelSource {
    async fn open(
        &self,
        _url: &str,
        range_start: u64,
    ) -> Result<ModelByteStream, ModelDownloadError> {
        let mut calls = self.calls.lock().unwrap();
        let attempt = calls.len();
        calls.push(range_start);
        drop(calls);

        let start = if self.ignore_range { 0 } else { range_start };
        let start_usize = usize::try_from(start).unwrap_or(0).min(self.payload.len());
        let slice = self.payload[start_usize..].to_vec();
        let fail_after = if attempt == 0 {
            self.interrupt_first_at
        } else {
            None
        };
        Ok(ModelByteStream {
            start_offset: start,
            reader: Box::pin(InterruptedReader {
                data: slice,
                pos: 0,
                fail_after,
            }),
        })
    }
}

fn sample_model_entry(payload: &[u8]) -> SpeechModelEntry {
    SpeechModelEntry {
        id: "base-en-local".to_owned(),
        name: "Base English".to_owned(),
        filename: "speech-base-en.bin".to_owned(),
        url: "https://models.example.invalid/speech-base-en.bin".to_owned(),
        sha256: sha256_hex(payload),
        size_bytes: payload.len() as u64,
        description: "Test local speech model".to_owned(),
    }
}

#[tokio::test]
async fn model_download_resumes_verifies_sha256_and_skips_if_already_installed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mgr = ModelDownloadManager::new(tmp.path());
    let payload: Vec<u8> = (0..40_000).map(|i| (i % 251) as u8).collect();
    let entry = sample_model_entry(&payload);

    let source = MockModelSource {
        payload: payload.clone(),
        interrupt_first_at: Some(12_345),
        ignore_range: false,
        calls: Mutex::new(Vec::new()),
    };

    // First attempt is interrupted at byte 12,345.
    let err = mgr
        .download(&entry, &source)
        .await
        .expect_err("first attempt interrupted");
    assert!(matches!(err, ModelDownloadError::SourceError(_)));
    let part_path = mgr.part_path(&entry).expect("part_path");
    assert_eq!(
        std::fs::metadata(&part_path).expect("part exists").len(),
        12_345
    );
    assert!(!mgr.final_path(&entry).expect("final_path").exists());

    // Second attempt resumes from offset 12,345, verifies SHA-256, and atomically promotes.
    let events = Mutex::new(Vec::new());
    let (_cancel, receiver) = watch::channel(false);
    let outcome = mgr
        .download_with_progress(&entry, &source, receiver, &|bytes, verifying| {
            events.lock().unwrap().push((bytes, verifying))
        })
        .await
        .expect("resumed download succeeds");
    assert_eq!(
        outcome,
        DownloadOutcome::Downloaded {
            path: mgr.final_path(&entry).expect("final_path"),
            sha256: entry.sha256.clone(),
            size_bytes: payload.len() as u64,
            resumed_from_bytes: 12_345,
        }
    );
    assert!(!part_path.exists());
    assert_eq!(
        std::fs::read(mgr.final_path(&entry).expect("final_path")).expect("read final"),
        payload
    );
    assert_eq!(*source.calls.lock().unwrap(), vec![0, 12_345]);
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&(payload.len() as u64, true))
    );

    // Third attempt detects verified installed file and makes zero network requests.
    let again = mgr
        .download(&entry, &source)
        .await
        .expect("already installed");
    assert_eq!(
        again,
        DownloadOutcome::AlreadyInstalled {
            path: mgr.final_path(&entry).expect("final_path"),
            sha256: entry.sha256.clone(),
            size_bytes: payload.len() as u64,
        }
    );
    assert_eq!(source.calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn model_download_rejects_corrupt_sha256_and_deletes_part_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mgr = ModelDownloadManager::new(tmp.path());
    let expected_payload = vec![0xAAu8; 4096];
    let corrupt_payload = vec![0xBBu8; 4096];
    let entry = sample_model_entry(&expected_payload);

    let source = MockModelSource {
        payload: corrupt_payload,
        interrupt_first_at: None,
        ignore_range: false,
        calls: Mutex::new(Vec::new()),
    };

    let err = mgr
        .download(&entry, &source)
        .await
        .expect_err("corrupt payload must fail SHA-256");
    assert!(matches!(err, ModelDownloadError::ChecksumMismatch { .. }));
    assert!(!mgr.part_path(&entry).expect("part_path").exists());
    assert!(!mgr.final_path(&entry).expect("final_path").exists());
}

#[tokio::test]
async fn failed_repair_removes_same_size_invalid_final_model() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ModelDownloadManager::new(tmp.path());
    let entry = sample_model_entry(b"valid");
    std::fs::create_dir_all(manager.models_dir()).unwrap();
    let final_path = manager.final_path(&entry).unwrap();
    std::fs::write(&final_path, b"wrong").unwrap();
    let source = MockModelSource {
        payload: vec![1],
        interrupt_first_at: None,
        ignore_range: true,
        calls: Mutex::new(Vec::new()),
    };
    assert!(manager.download(&entry, &source).await.is_err());
    assert!(!final_path.exists());
}

#[tokio::test]
async fn model_download_handles_server_ignoring_range_header() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mgr = ModelDownloadManager::new(tmp.path());
    let payload: Vec<u8> = (0..10_000).map(|i| (i % 199) as u8).collect();
    let entry = sample_model_entry(&payload);

    // Pre-seed a partial `.part` file.
    tokio::fs::create_dir_all(mgr.models_dir())
        .await
        .expect("mkdir");
    tokio::fs::write(mgr.part_path(&entry).expect("part"), &payload[..2048])
        .await
        .expect("seed part");

    // Source ignores Range and streams from offset 0.
    let source = MockModelSource {
        payload: payload.clone(),
        interrupt_first_at: None,
        ignore_range: true,
        calls: Mutex::new(Vec::new()),
    };

    let outcome = mgr.download(&entry, &source).await.expect("fallback to 0");
    assert_eq!(
        outcome,
        DownloadOutcome::Downloaded {
            path: mgr.final_path(&entry).expect("final"),
            sha256: entry.sha256.clone(),
            size_bytes: payload.len() as u64,
            resumed_from_bytes: 0,
        }
    );
    assert_eq!(*source.calls.lock().unwrap(), vec![2048]);
}

#[test]
fn manifest_validation_rejects_path_traversal_bad_urls_and_bad_hashes() {
    let valid_payload = b"hello speech model";
    let base = sample_model_entry(valid_payload);
    assert!(base.validate().is_ok());

    for bad_filename in [
        "../escape.bin",
        "sub/model.bin",
        "sub\\model.bin",
        ".hidden",
        "a.part",
        "..",
    ] {
        let mut e = base.clone();
        e.filename = bad_filename.to_owned();
        assert!(
            matches!(e.validate(), Err(ModelDownloadError::InvalidManifest(_))),
            "expected filename {bad_filename:?} to be rejected"
        );
    }

    let mut bad_id = base.clone();
    bad_id.id = "../bad".to_owned();
    assert!(matches!(
        bad_id.validate(),
        Err(ModelDownloadError::InvalidManifest(_))
    ));

    let mut bad_sha = base.clone();
    bad_sha.sha256 = "NOT_HEX".to_owned();
    assert!(matches!(
        bad_sha.validate(),
        Err(ModelDownloadError::InvalidManifest(_))
    ));

    let mut bad_url = base.clone();
    bad_url.url = "http://remote.example.com/model.bin".to_owned();
    assert!(matches!(
        bad_url.validate(),
        Err(ModelDownloadError::InvalidManifest(_))
    ));

    let mut loopback_http = base.clone();
    loopback_http.url = "http://127.0.0.1:8080/model.bin".to_owned();
    assert!(loopback_http.validate().is_ok());

    let manifest = SpeechModelManifest {
        version: 1,
        models: vec![base.clone(), base],
    };
    assert!(matches!(
        manifest.validate(),
        Err(ModelDownloadError::InvalidManifest(_))
    ));
}

struct DelayedSource {
    payload: Vec<u8>,
}

#[async_trait]
impl ModelByteSource for DelayedSource {
    async fn open(
        &self,
        _url: &str,
        _range_start: u64,
    ) -> Result<ModelByteStream, ModelDownloadError> {
        Ok(ModelByteStream {
            start_offset: 0,
            reader: Box::pin(Cursor::new(self.payload.clone())),
        })
    }
}

#[tokio::test]
async fn speech_service_download_respects_shutdown_cancellation() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let payload = vec![7u8; 1024];
    let entry = sample_model_entry(&payload);
    service.shutdown().await;

    let err = service
        .download_model(&entry, &DelayedSource { payload })
        .await
        .expect_err("download must fail after shutdown");
    assert!(matches!(err, ModelDownloadError::Cancelled));
}

#[tokio::test]
async fn speech_ws_unattached_service_returns_503_while_attached_serves() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let unattached = SpeechService::new(tmp.path().to_path_buf(), "tok-503".to_owned());
    assert!(!unattached.is_backend_attached());
    assert_eq!(
        unattached.fallback().active_backend(),
        ActiveAccelerator::Cpu
    );

    let (port, server) = spawn_speech_server(unattached.clone()).await;

    // Auth still checked before 503.
    let err = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws/speech/s1"))
        .await
        .expect_err("unauth must fail with 401");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected HTTP 401, got {other:?}"),
    }

    // Session id validation still checked before 503.
    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/bad$id?token=tok-503"
    ))
    .await
    .expect_err("invalid session_id must fail with 400");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        }
        other => panic!("expected HTTP 400, got {other:?}"),
    }

    // Valid auth + session_id fails closed with 503 Service Unavailable.
    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/valid-1?token=tok-503"
    ))
    .await
    .expect_err("unattached backend must return 503");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
        other => panic!("expected HTTP 503, got {other:?}"),
    }
    server.abort();

    // Attached service via `with_components` serves normally.
    let attached = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-ok".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    assert!(attached.is_backend_attached());
    let (ok_port, ok_server) = spawn_speech_server(attached.clone()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{ok_port}/ws/speech/valid-ok?token=tok-ok"
    ))
    .await
    .expect("attached service accepts ws");
    let _ = ws.close(None).await;
    attached.shutdown().await;
    ok_server.abort();
}

struct ConcurrentGpuCrashBackend {
    gpu_barrier: Arc<tokio::sync::Barrier>,
    cpu_chunks: AtomicUsize,
}

#[async_trait]
impl SpeechBackend for ConcurrentGpuCrashBackend {
    async fn transcribe_chunk(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        pcm16: &[u8],
        accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        if accelerator.is_gpu() {
            // Wait until both concurrent sessions are in-flight on GPU simultaneously.
            self.gpu_barrier.wait().await;
            return Err(SpeechBackendError::Crash(CrashKind::DeviceLost {
                detail: "concurrent gpu crash".to_owned(),
            }));
        }
        let n = self.cpu_chunks.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(Some(format!("cpu-retry-{n}:{}b", pcm16.len())))
    }

    async fn finish_session(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        total_bytes: u64,
        accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        Ok(format!("final:{total_bytes}b:{}", accelerator.label()))
    }
}

#[tokio::test]
async fn speech_ws_concurrent_two_session_gpu_crash_retries_both_on_cpu() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let backend = Arc::new(ConcurrentGpuCrashBackend {
        gpu_barrier: Arc::new(tokio::sync::Barrier::new(2)),
        cpu_chunks: AtomicUsize::new(0),
    });
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-conc".to_owned(),
        backend,
        AccelerationStateMachine::new(AccelerationPreference::Auto, true, "gpu-0"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let (mut ws_a, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/conc-a?token=tok-conc&remoteAudio=true"
    ))
    .await
    .expect("ws a");
    let (mut ws_b, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/conc-b?token=tok-conc&remoteAudio=true"
    ))
    .await
    .expect("ws b");

    ws_a.send(ClientMsg::Binary(vec![0x11; 1024].into()))
        .await
        .expect("send a");
    ws_b.send(ClientMsg::Binary(vec![0x22; 2048].into()))
        .await
        .expect("send b");

    for (ws, expected_sid, expected_len) in [
        (&mut ws_a, "conc-a", 1024usize),
        (&mut ws_b, "conc-b", 2048usize),
    ] {
        match recv_json_event(ws).await {
            SpeechServerEvent::Fallback {
                session_id,
                previous_backend,
                active_backend,
                ..
            } => {
                assert_eq!(session_id, expected_sid);
                assert_eq!(previous_backend, "gpu");
                assert_eq!(active_backend, "cpu");
            }
            other => panic!("expected Fallback for {expected_sid}, got {other:?}"),
        }
        match recv_json_event(ws).await {
            SpeechServerEvent::Partial {
                session_id,
                text,
                accelerator,
            } => {
                assert_eq!(session_id, expected_sid);
                assert_eq!(accelerator, "cpu");
                assert!(text.ends_with(&format!(":{expected_len}b")));
            }
            other => panic!("expected Partial for {expected_sid}, got {other:?}"),
        }

        ws.send(ClientMsg::Text(
            json!({"type": "finish"}).to_string().into(),
        ))
        .await
        .expect("send finish");

        match recv_json_event(ws).await {
            SpeechServerEvent::Final {
                session_id,
                total_bytes,
                accelerator,
                ..
            } => {
                assert_eq!(session_id, expected_sid);
                assert_eq!(total_bytes, expected_len as u64);
                assert_eq!(accelerator, "cpu");
            }
            other => panic!("expected Final for {expected_sid}, got {other:?}"),
        }
    }

    assert_eq!(service.fallback().active_backend(), ActiveAccelerator::Cpu);
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn speech_ws_oversized_single_frame_emits_frame_too_large_not_backpressure() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-big".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/big-frame?token=tok-big"
    ))
    .await
    .expect("ws connect");

    // Send a single binary frame larger than 128 KiB (within 256 KiB WS frame cap).
    ws.send(ClientMsg::Binary(
        vec![0x42; SPEECH_PCM_BACKPRESSURE_MAX_BYTES + 2].into(),
    ))
    .await
    .expect("send oversized frame");

    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Error { code, .. } => assert_eq!(code, "frame_too_large"),
        other => panic!("expected frame_too_large Error (not Backpressure), got {other:?}"),
    }

    // Session remains healthy for subsequent valid PCM16 frames.
    ws.send(ClientMsg::Binary(vec![0x24; 640].into()))
        .await
        .expect("send normal frame");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Partial { text, .. } => assert_eq!(text, "chunk-1:640b:cpu"),
        other => panic!("expected Partial after oversized frame, got {other:?}"),
    }

    service.shutdown().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn model_download_rejects_symlink_part_and_uses_sha_scoped_part_path() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mgr = ModelDownloadManager::new(tmp.path());
    let payload_v1 = vec![0x11u8; 4096];
    let payload_v2 = vec![0x22u8; 4096];
    let entry_v1 = sample_model_entry(&payload_v1);
    let entry_v2 = sample_model_entry(&payload_v2);

    // SHA-12 scoped `.part` paths differ between manifest revisions for the same filename.
    let part_v1 = mgr.part_path(&entry_v1).expect("part v1");
    let part_v2 = mgr.part_path(&entry_v2).expect("part v2");
    let expected_v1_name = format!("{}.{}.part", entry_v1.filename, &entry_v1.sha256[..12]);
    assert_eq!(
        part_v1.file_name().and_then(|n| n.to_str()),
        Some(expected_v1_name.as_str())
    );
    assert_ne!(part_v1, part_v2);

    // Symlink at `.part` path is rejected fail-closed with InvalidManifest.
    tokio::fs::create_dir_all(mgr.models_dir())
        .await
        .expect("mkdir");
    let target_file = tmp.path().join("outside-target.bin");
    tokio::fs::write(&target_file, b"untouched")
        .await
        .expect("write target");
    std::os::unix::fs::symlink(&target_file, &part_v1).expect("create symlink");

    let source = MockModelSource {
        payload: payload_v1,
        interrupt_first_at: None,
        ignore_range: false,
        calls: Mutex::new(Vec::new()),
    };
    let err = mgr
        .download(&entry_v1, &source)
        .await
        .expect_err("symlink .part must be rejected");
    assert!(matches!(err, ModelDownloadError::InvalidManifest(_)));
    assert_eq!(source.calls.lock().unwrap().len(), 0);
    assert_eq!(
        tokio::fs::read(&target_file).await.expect("read target"),
        b"untouched"
    );

    // Remove `.part` symlink and verify symlink at final_path is also rejected fail-closed.
    tokio::fs::remove_file(&part_v1)
        .await
        .expect("remove part symlink");
    let final_v1 = mgr.final_path(&entry_v1).expect("final v1");
    std::os::unix::fs::symlink(&target_file, &final_v1).expect("create final symlink");
    let err = mgr
        .download(&entry_v1, &source)
        .await
        .expect_err("symlink final_path must be rejected");
    assert!(matches!(err, ModelDownloadError::InvalidManifest(_)));
    assert_eq!(source.calls.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn model_download_serializes_concurrent_downloads_of_same_filename() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mgr = Arc::new(ModelDownloadManager::new(tmp.path()));
    let payload: Vec<u8> = (0..16_384).map(|i| (i % 239) as u8).collect();
    let entry = sample_model_entry(&payload);

    let source = Arc::new(MockModelSource {
        payload,
        interrupt_first_at: None,
        ignore_range: false,
        calls: Mutex::new(Vec::new()),
    });

    let mgr1 = mgr.clone();
    let entry1 = entry.clone();
    let src1 = source.clone();
    let mgr2 = mgr.clone();
    let entry2 = entry.clone();
    let src2 = source.clone();

    let (res1, res2) = tokio::join!(
        async move { mgr1.download(&entry1, src1.as_ref()).await },
        async move { mgr2.download(&entry2, src2.as_ref()).await },
    );

    let out1 = res1.expect("first concurrent download ok");
    let out2 = res2.expect("second concurrent download ok");
    assert_eq!(
        source.calls.lock().unwrap().len(),
        1,
        "second downloader must observe AlreadyInstalled after lock release"
    );
    let downloaded_count = usize::from(matches!(out1, DownloadOutcome::Downloaded { .. }))
        + usize::from(matches!(out2, DownloadOutcome::Downloaded { .. }));
    let installed_count = usize::from(matches!(out1, DownloadOutcome::AlreadyInstalled { .. }))
        + usize::from(matches!(out2, DownloadOutcome::AlreadyInstalled { .. }));
    assert_eq!(downloaded_count, 1);
    assert_eq!(installed_count, 1);
}

async fn spawn_speech_server_with_tickets(
    service: Arc<SpeechService>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let port = listener.local_addr().expect("local_addr").port();
    let app = router_with_tickets(service, tickets);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, handle)
}

#[tokio::test]
async fn speech_ws_accepts_single_use_ticket_and_rejects_replay_or_origin_mismatch() {
    use crate::auth::ws_ticket::{WsTicketPrincipal, WsTicketStore};

    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "speech-ui-token".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Auto, true, "gpu0"),
    );
    let tickets = WsTicketStore::default();
    let (port, server) = spawn_speech_server_with_tickets(service.clone(), tickets.clone()).await;

    // 1. Valid single-use ticket connects cleanly.
    let t1 = tickets.mint(WsTicketPrincipal::ui()).unwrap();
    let url1 = format!(
        "ws://127.0.0.1:{port}/ws/speech/ticket-ok?ticket={}",
        t1.ticket
    );
    let (mut ws, resp) = tokio_tungstenite::connect_async(&url1)
        .await
        .expect("valid ticket must connect");
    assert_eq!(resp.status(), StatusCode::SWITCHING_PROTOCOLS);
    ws.send(ClientMsg::Text(
        json!({"type": "start", "sampleRateHz": 16000})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert!(matches!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Ready { .. }
    ));
    let _ = ws.close(None).await;

    // 2. Replaying the same ticket MUST fail with 401 Unauthorized.
    let replay_url = format!(
        "ws://127.0.0.1:{port}/ws/speech/ticket-replay?ticket={}",
        t1.ticket
    );
    match tokio_tungstenite::connect_async(&replay_url).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected HTTP 401 on replayed ticket, got {other:?}"),
    }

    // 3. Origin-bound ticket rejects mismatched Origin with 401 and burns the ticket.
    let t_origin_bad = tickets
        .mint(WsTicketPrincipal::ui().with_origin("goat2://app"))
        .unwrap();
    let mut bad_req = format!(
        "ws://127.0.0.1:{port}/ws/speech/ticket-origin-bad?ticket={}",
        t_origin_bad.ticket
    )
    .into_client_request()
    .unwrap();
    bad_req
        .headers_mut()
        .insert("Origin", "http://localhost:5733".parse().unwrap());
    match tokio_tungstenite::connect_async(bad_req).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected HTTP 401 on mismatched Origin, got {other:?}"),
    }

    // 4. Origin-bound ticket with matching Origin connects cleanly.
    let t_origin_ok = tickets
        .mint(WsTicketPrincipal::ui().with_origin("goat2://app"))
        .unwrap();
    let mut ok_req = format!(
        "ws://127.0.0.1:{port}/ws/speech/ticket-origin-ok?ticket={}",
        t_origin_ok.ticket
    )
    .into_client_request()
    .unwrap();
    ok_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let (mut ws_origin, resp_origin) = tokio_tungstenite::connect_async(ok_req)
        .await
        .expect("matching origin ticket must connect");
    assert_eq!(resp_origin.status(), StatusCode::SWITCHING_PROTOCOLS);
    let _ = ws_origin.close(None).await;

    // 5. Invalid ?ticket= MUST NOT fall back to ?token= (fail closed with 401).
    let invalid_with_token = format!(
        "ws://127.0.0.1:{port}/ws/speech/ticket-fail-closed?ticket=bad&token=speech-ui-token"
    );
    match tokio_tungstenite::connect_async(&invalid_with_token).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected HTTP 401 on invalid ticket even with token, got {other:?}"),
    }

    service.shutdown().await;
    server.abort();
}

fn build_pcm16_wav_with_channels(sample_rate_hz: u32, channels: u16, pcm16: &[u8]) -> Vec<u8> {
    let data_len = u32::try_from(pcm16.len()).expect("wav data len");
    let riff_size = 36u32 + data_len;
    let block_align = channels * 2;
    let byte_rate = sample_rate_hz * u32::from(block_align);
    let mut out = Vec::with_capacity(44 + pcm16.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm16);
    out
}

fn build_pcm16_wav(sample_rate_hz: u32, pcm16: &[u8]) -> Vec<u8> {
    build_pcm16_wav_with_channels(sample_rate_hz, 1, pcm16)
}

#[tokio::test]
async fn speech_http_status_and_models_require_auth_and_report_honest_availability() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::new(tmp.path().to_path_buf(), "tok-status".to_owned());
    // Ensure default unattached state even if host env had GOAT2_ENABLE_SPEECH_RELAY set.
    service.detach_backend();

    // Populate models dir with one installed model, one `.part` staging file, and one hidden file.
    tokio::fs::create_dir_all(service.models().models_dir())
        .await
        .expect("mkdir models");
    tokio::fs::write(
        service.models().models_dir().join("whisper-tiny.gguf"),
        vec![0xAB; 2048],
    )
    .await
    .expect("write installed model");
    tokio::fs::write(
        service
            .models()
            .models_dir()
            .join("whisper-base.gguf.0123456789ab.part"),
        vec![0xCD; 512],
    )
    .await
    .expect("write part file");
    tokio::fs::write(service.models().models_dir().join(".hidden"), b"ignore")
        .await
        .expect("write hidden file");

    let (port, server) = spawn_speech_server(service.clone()).await;
    let client = reqwest::Client::new();

    // Unauthenticated status & models -> 401
    let unauth_status = client
        .get(format!("http://127.0.0.1:{port}{SPEECH_STATUS_PATH}"))
        .send()
        .await
        .expect("unauth status req");
    assert_eq!(unauth_status.status(), reqwest::StatusCode::UNAUTHORIZED);

    let unauth_models = client
        .get(format!("http://127.0.0.1:{port}{SPEECH_MODELS_PATH}"))
        .send()
        .await
        .expect("unauth models req");
    assert_eq!(unauth_models.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Authenticated status when unattached -> 200 with honest unavailable state + installed models
    let resp = client
        .get(format!("http://127.0.0.1:{port}{SPEECH_STATUS_PATH}"))
        .bearer_auth("tok-status")
        .send()
        .await
        .expect("auth status req");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let status: SpeechCapabilityStatus = resp.json().await.expect("parse capability status");
    assert!(!status.backend_attached);
    assert_eq!(status.state, SpeechCapabilityState::Unavailable);
    assert!(status.reason.is_some());
    assert_eq!(status.active_sessions, 0);
    assert_eq!(status.models_dir, SPEECH_MODELS_RELATIVE_DIR);
    assert!(
        !status
            .models_dir
            .contains(&tmp.path().display().to_string()),
        "modelsDir must never leak host absolute paths: {}",
        status.models_dir
    );
    assert_eq!(
        status.models,
        vec![InstalledSpeechModel {
            filename: "whisper-tiny.gguf".to_owned(),
            size_bytes: 2048,
        }]
    );

    // Authenticated GET /api/speech/models returns only installed models (no .part or dotfiles)
    let models_resp = client
        .get(format!("http://127.0.0.1:{port}{SPEECH_MODELS_PATH}"))
        .bearer_auth("tok-status")
        .send()
        .await
        .expect("auth models req");
    assert_eq!(models_resp.status(), reqwest::StatusCode::OK);
    let models_body: SpeechModelsResponse = models_resp.json().await.expect("parse models");
    assert_eq!(models_body.models_dir, SPEECH_MODELS_RELATIVE_DIR);
    assert!(
        !models_body
            .models_dir
            .contains(&tmp.path().display().to_string()),
        "modelsDir must never leak host absolute paths: {}",
        models_body.models_dir
    );
    assert_eq!(models_body.models, status.models);

    // A backend alone is insufficient until the selected model is installed.
    service.attach_backend(MockSpeechBackend::simple());
    let ready_resp = client
        .get(format!("http://127.0.0.1:{port}{SPEECH_STATUS_PATH}"))
        .bearer_auth("tok-status")
        .send()
        .await
        .expect("ready status req");
    assert_eq!(ready_resp.status(), reqwest::StatusCode::OK);
    let ready_status: SpeechCapabilityStatus = ready_resp.json().await.expect("parse ready status");
    assert!(ready_status.backend_attached);
    assert_eq!(ready_status.state, SpeechCapabilityState::Unavailable);
    assert_eq!(
        ready_status.reason.as_deref(),
        Some("No voice model is downloaded yet.")
    );
    let model = service.model(&service.settings().model_id).unwrap();
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .unwrap()
        .set_len(model.size)
        .unwrap();
    assert_eq!(
        service.capability_status().state,
        SpeechCapabilityState::Ready
    );

    server.abort();
}

#[tokio::test]
async fn speech_http_transcribe_enforces_auth_bounds_honest_503_and_gpu_fallback() {
    use base64::Engine as _;

    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-http".to_owned(),
        MockSpeechBackend::gpu_crashing(),
        AccelerationStateMachine::new(AccelerationPreference::Auto, true, "gpu0"),
    );
    service.detach_backend();

    let (port, server) = spawn_speech_server(service.clone()).await;
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}{SPEECH_TRANSCRIBE_PATH}");

    let pcm16 = vec![0x34u8; 3200];
    let audio_b64 = base64::engine::general_purpose::STANDARD.encode(&pcm16);

    // 1. Unauthenticated -> 401
    let resp = client
        .post(&url)
        .json(&json!({ "audioBase64": audio_b64, "sampleRateHz": 16000, "locale": "en" }))
        .send()
        .await
        .expect("unauth transcribe");
    assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. Unattached backend -> honest 503 BEFORE reading/validating large bodies
    let resp = client
        .post(&url)
        .bearer_auth("tok-http")
        .json(&json!({ "audioBase64": audio_b64, "sampleRateHz": 16000, "locale": "en" }))
        .send()
        .await
        .expect("unavailable transcribe");
    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let err_json: serde_json::Value = resp.json().await.expect("503 json");
    assert_eq!(err_json["ok"], false);
    assert_eq!(err_json["code"], "speech_unavailable");

    // Attach GPU-crashing mock backend before payload validation & transcription checks.
    service.attach_backend(MockSpeechBackend::gpu_crashing());

    // 3. Invalid payloads -> 400 (bad base64, odd PCM16 length, bad sampleRateHz)
    let bad_b64 = client
        .post(&url)
        .bearer_auth("tok-http")
        .json(&json!({ "audioBase64": "!!!not-base64!!!", "sampleRateHz": 16000 }))
        .send()
        .await
        .expect("bad base64");
    assert_eq!(bad_b64.status(), reqwest::StatusCode::BAD_REQUEST);

    let odd_pcm = base64::engine::general_purpose::STANDARD.encode([0x01u8, 0x02, 0x03]);
    let bad_odd = client
        .post(&url)
        .bearer_auth("tok-http")
        .json(&json!({ "audioBase64": odd_pcm, "sampleRateHz": 16000 }))
        .send()
        .await
        .expect("odd pcm");
    assert_eq!(bad_odd.status(), reqwest::StatusCode::BAD_REQUEST);

    let bad_rate = client
        .post(&url)
        .bearer_auth("tok-http")
        .json(&json!({ "audioBase64": audio_b64, "sampleRateHz": 1234 }))
        .send()
        .await
        .expect("bad rate");
    assert_eq!(bad_rate.status(), reqwest::StatusCode::BAD_REQUEST);

    // 4. Oversized body (> 22 MiB) -> 413 Payload Too Large
    // Send only HTTP/1.1 headers with an oversized Content-Length (zero body bytes) so the
    // server's immediate 413 rejection before body read never races with unread TCP bytes.
    let oversized_len = SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES + 128;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect for oversized body");
    let raw_req = format!(
        "POST {SPEECH_TRANSCRIBE_PATH} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer tok-http\r\n\
         Content-Type: audio/pcm\r\n\
         Content-Length: {oversized_len}\r\n\
         Connection: close\r\n\
         \r\n"
    );
    stream
        .write_all(raw_req.as_bytes())
        .await
        .expect("write oversized request headers");
    stream
        .flush()
        .await
        .expect("flush oversized request headers");
    let mut raw_resp = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut raw_resp))
        .await
        .expect("timed out waiting for early 413 response before body bytes")
        .expect("read 413 response");
    let resp_str = String::from_utf8(raw_resp).expect("413 response utf8");
    let (head, body) = resp_str
        .split_once("\r\n\r\n")
        .expect("413 response header/body split");
    let status_line = head.lines().next().expect("413 status line");
    assert_eq!(status_line, "HTTP/1.1 413 Payload Too Large");
    let has_connection_close = head.lines().skip(1).any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("connection")
                && value.trim().eq_ignore_ascii_case("close")
        })
    });
    assert!(
        has_connection_close,
        "early 413 response must include Connection: close, got headers:\n{head}"
    );
    let too_large_json: serde_json::Value = serde_json::from_str(body).expect("413 json");
    assert_eq!(too_large_json["ok"], false);
    assert_eq!(too_large_json["code"], "payload_too_large");

    // 5. Attached GPU-crashing mock backend -> triggers GPU->CPU fallback and returns 200 transcript
    let ok_resp = client
        .post(&url)
        .bearer_auth("tok-http")
        .json(&json!({ "audioBase64": audio_b64, "sampleRateHz": 16000, "locale": "ko" }))
        .send()
        .await
        .expect("attached transcribe");
    assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
    let ok_json: serde_json::Value = ok_resp.json().await.expect("200 json");
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["text"], "final:3200b:16000:ko:cpu");
    assert_eq!(ok_json["accelerator"], "cpu");
    assert_eq!(ok_json["fallbackActive"], true);
    assert_eq!(ok_json["totalBytes"], 3200);

    // 6. WAV container binary POST extracts PCM16 data and WAV sample rate cleanly
    let wav_bytes = build_pcm16_wav(24_000, &pcm16);
    let wav_resp = client
        .post(format!("{url}?locale=en"))
        .bearer_auth("tok-http")
        .header("Content-Type", "audio/wav")
        .body(wav_bytes.clone())
        .send()
        .await
        .expect("wav transcribe");
    assert_eq!(wav_resp.status(), reqwest::StatusCode::OK);
    let wav_json: serde_json::Value = wav_resp.json().await.expect("wav json");
    assert_eq!(wav_json["ok"], true);
    assert_eq!(wav_json["text"], "final:3200b:24000:en:cpu");
    assert_eq!(wav_json["totalBytes"], 3200);

    // 7. WAV with matching ?sampleRateHz= succeeds and uses WAV header rate
    let wav_matching = client
        .post(format!("{url}?sampleRateHz=24000&locale=en"))
        .bearer_auth("tok-http")
        .header("Content-Type", "audio/wav")
        .body(wav_bytes.clone())
        .send()
        .await
        .expect("wav matching rate");
    assert_eq!(wav_matching.status(), reqwest::StatusCode::OK);
    let wav_matching_json: serde_json::Value = wav_matching.json().await.expect("matching json");
    assert_eq!(wav_matching_json["text"], "final:3200b:24000:en:cpu");

    // 8. WAV with mismatched ?sampleRateHz= is rejected with 400 (WAV header is authoritative)
    let wav_mismatch = client
        .post(format!("{url}?sampleRateHz=16000&locale=en"))
        .bearer_auth("tok-http")
        .header("Content-Type", "audio/wav")
        .body(wav_bytes)
        .send()
        .await
        .expect("wav mismatch rate");
    assert_eq!(wav_mismatch.status(), reqwest::StatusCode::BAD_REQUEST);
    let mismatch_json: serde_json::Value = wav_mismatch.json().await.expect("mismatch json");
    assert_eq!(mismatch_json["ok"], false);
    assert_eq!(mismatch_json["code"], "invalid_audio");
    assert!(
        mismatch_json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("does not match WAV header sample rate")
    );

    // 9. Stereo (2-channel) WAV is rejected with 400
    let stereo_wav = build_pcm16_wav_with_channels(16_000, 2, &pcm16);
    let stereo_resp = client
        .post(format!("{url}?locale=en"))
        .bearer_auth("tok-http")
        .header("Content-Type", "audio/wav")
        .body(stereo_wav)
        .send()
        .await
        .expect("stereo wav");
    assert_eq!(stereo_resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let stereo_json: serde_json::Value = stereo_resp.json().await.expect("stereo json");
    assert_eq!(stereo_json["ok"], false);
    assert_eq!(stereo_json["code"], "invalid_audio");
    assert!(
        stereo_json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("mono (1-channel)")
    );

    assert_eq!(service.active_session_count(), 0);
    server.abort();
}

struct CountingGatedBackend {
    in_flight: AtomicUsize,
    target_in_flight: usize,
    saturated_notify: Arc<tokio::sync::Notify>,
    release_rx: watch::Receiver<bool>,
}

#[async_trait]
impl SpeechBackend for CountingGatedBackend {
    async fn transcribe_chunk(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        _pcm16: &[u8],
        _accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        let prev = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        if prev >= self.target_in_flight {
            self.saturated_notify.notify_waiters();
        }
        let mut rx = self.release_rx.clone();
        let _ = rx.wait_for(|open| *open).await;
        Ok(None)
    }

    async fn finish_session(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        total_bytes: u64,
        accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        Ok(format!("ok:{total_bytes}b:{}", accelerator.label()))
    }
}

#[tokio::test]
async fn speech_http_transcribe_enforces_concurrency_limit_and_recovers() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (release_tx, release_rx) = watch::channel(false);
    let saturated_notify = Arc::new(tokio::sync::Notify::new());
    let backend = Arc::new(CountingGatedBackend {
        in_flight: AtomicUsize::new(0),
        target_in_flight: SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT,
        saturated_notify: saturated_notify.clone(),
        release_rx,
    });
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-limit".to_owned(),
        backend.clone(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}{SPEECH_TRANSCRIBE_PATH}");
    let pcm16 = vec![0x12u8; 640];

    let notified = saturated_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    let mut handles = Vec::with_capacity(SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT);
    for _ in 0..SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT {
        let c = client.clone();
        let u = url.clone();
        let body = pcm16.clone();
        handles.push(tokio::spawn(async move {
            c.post(u)
                .bearer_auth("tok-limit")
                .header("Content-Type", "audio/pcm")
                .body(body)
                .send()
                .await
                .expect("in-flight transcribe request")
        }));
    }

    // Wait until all max concurrent requests are actively inside the backend.
    if backend.in_flight.load(Ordering::SeqCst) < SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT {
        tokio::time::timeout(Duration::from_secs(5), notified)
            .await
            .expect("all concurrent requests entered backend");
    }

    // One additional concurrent request must be rejected immediately with 429 speech_busy.
    let busy_resp = client
        .post(&url)
        .bearer_auth("tok-limit")
        .header("Content-Type", "audio/pcm")
        .body(pcm16.clone())
        .send()
        .await
        .expect("busy transcribe request");
    assert_eq!(busy_resp.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);
    let busy_json: serde_json::Value = busy_resp.json().await.expect("429 json");
    assert_eq!(busy_json["ok"], false);
    assert_eq!(busy_json["code"], "speech_busy");
    assert!(
        busy_json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("too many concurrent transcription requests")
    );

    // Release in-flight requests and verify all complete cleanly.
    release_tx.send_replace(true);
    for handle in handles {
        let resp = handle.await.expect("join handle");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let _ = resp.bytes().await.expect("drain in-flight response body");
    }

    // Subsequent request succeeds once permits have dropped.
    let after_resp = client
        .post(&url)
        .bearer_auth("tok-limit")
        .header("Content-Type", "audio/pcm")
        .body(pcm16)
        .send()
        .await
        .expect("post-drain transcribe request");
    assert_eq!(after_resp.status(), reqwest::StatusCode::OK);
    let after_json: serde_json::Value = after_resp.json().await.expect("post-drain json");
    assert_eq!(after_json["ok"], true);
    assert_eq!(after_json["text"], "ok:640b:cpu");

    server.abort();
}

#[tokio::test]
async fn speech_ws_works_end_to_end_after_dynamic_attach_and_fails_closed_after_detach() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::new(tmp.path().to_path_buf(), "tok-dyn".to_owned());
    service.detach_backend();

    let (port, server) = spawn_speech_server(service.clone()).await;

    // Before attach -> 503
    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/dyn-1?token=tok-dyn"
    ))
    .await
    .expect_err("unattached ws must fail with 503");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
        other => panic!("expected HTTP 503, got {other:?}"),
    }

    // Dynamically attach backend -> WS works end-to-end
    service.attach_backend(MockSpeechBackend::simple());
    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/dyn-2?token=tok-dyn"
    ))
    .await
    .expect("ws connects after attach_backend");

    ws.send(ClientMsg::Text(
        json!({"type": "start", "sampleRateHz": 16000, "locale": "en"})
            .to_string()
            .into(),
    ))
    .await
    .expect("send start");
    assert!(matches!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Ready { .. }
    ));

    ws.send(ClientMsg::Binary(vec![0x55u8; 640].into()))
        .await
        .expect("send audio");
    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Partial {
            session_id: "dyn-2".to_owned(),
            text: "chunk-1:640b:cpu".to_owned(),
            accelerator: "cpu".to_owned(),
        }
    );

    ws.send(ClientMsg::Text(
        json!({"type": "finish"}).to_string().into(),
    ))
    .await
    .expect("send finish");
    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Final {
            session_id: "dyn-2".to_owned(),
            text: "final:640b:16000:en:cpu".to_owned(),
            total_bytes: 640,
            accelerator: "cpu".to_owned(),
        }
    );
    assert_eq!(
        recv_json_event(&mut ws).await,
        SpeechServerEvent::Closed {
            session_id: "dyn-2".to_owned(),
            reason: "finished".to_owned(),
        }
    );

    // Detach -> subsequent WS upgrade fails closed again with 503
    service.detach_backend();
    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/dyn-3?token=tok-dyn"
    ))
    .await
    .expect_err("detached ws must fail with 503");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
        other => panic!("expected HTTP 503, got {other:?}"),
    }

    server.abort();
}

#[tokio::test]
async fn speech_http_cors_preflight_and_response_headers_enforce_origin_allowlist() {
    use base64::Engine as _;

    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-cors".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;
    let client = reqwest::Client::new();
    let allowed_origin = "goat2://app";
    let evil_origin = "https://evil.example";

    // 1. OPTIONS preflight with allowed desktop origin -> 204 No Content with exact CORS headers (never 405).
    for (path, expected_methods) in [
        (SPEECH_STATUS_PATH, "GET, OPTIONS"),
        (SPEECH_MODELS_PATH, "GET, OPTIONS"),
        (SPEECH_TRANSCRIBE_PATH, "POST, OPTIONS"),
    ] {
        let url = format!("http://127.0.0.1:{port}{path}");
        let resp = client
            .request(reqwest::Method::OPTIONS, &url)
            .header("Origin", allowed_origin)
            .header("Access-Control-Request-Method", "GET")
            .header(
                "Access-Control-Request-Headers",
                "authorization, content-type",
            )
            .send()
            .await
            .expect("allowed preflight");
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::NO_CONTENT,
            "OPTIONS {path} with allowed origin must return 204, not 405"
        );
        assert_eq!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some(allowed_origin),
            "OPTIONS {path} must echo allowed origin"
        );
        assert_eq!(
            resp.headers().get("vary").and_then(|v| v.to_str().ok()),
            Some("Origin"),
            "OPTIONS {path} must set Vary: Origin"
        );
        assert_eq!(
            resp.headers()
                .get("access-control-allow-methods")
                .and_then(|v| v.to_str().ok()),
            Some(expected_methods),
            "OPTIONS {path} allow-methods mismatch"
        );
        let allow_headers = resp
            .headers()
            .get("access-control-allow-headers")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        assert!(
            allow_headers.contains("authorization") && allow_headers.contains("content-type"),
            "OPTIONS {path} allow-headers missing authorization/content-type: {allow_headers}"
        );
        assert_eq!(
            resp.headers()
                .get("access-control-max-age")
                .and_then(|v| v.to_str().ok()),
            Some("600"),
            "OPTIONS {path} max-age mismatch"
        );

        // 2. OPTIONS preflight with untrusted origin -> 403 Forbidden without Access-Control-Allow-Origin.
        let evil_resp = client
            .request(reqwest::Method::OPTIONS, &url)
            .header("Origin", evil_origin)
            .send()
            .await
            .expect("evil preflight");
        assert_eq!(
            evil_resp.status(),
            reqwest::StatusCode::FORBIDDEN,
            "OPTIONS {path} with untrusted origin must return 403"
        );
        assert!(
            evil_resp
                .headers()
                .get("access-control-allow-origin")
                .is_none(),
            "OPTIONS {path} with untrusted origin must omit Access-Control-Allow-Origin"
        );
    }

    // 3. GET /api/speech/status and GET /api/speech/models: authorized (200) & unauthorized (401)
    //    echo allowed Origin + Vary: Origin, and omit Access-Control-Allow-Origin for disallowed Origin.
    for path in [SPEECH_STATUS_PATH, SPEECH_MODELS_PATH] {
        let url = format!("http://127.0.0.1:{port}{path}");

        let ok_resp = client
            .get(&url)
            .bearer_auth("tok-cors")
            .header("Origin", allowed_origin)
            .send()
            .await
            .expect("authed get");
        assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
        assert_eq!(
            ok_resp
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some(allowed_origin)
        );
        assert_eq!(
            ok_resp.headers().get("vary").and_then(|v| v.to_str().ok()),
            Some("Origin")
        );

        let unauth_resp = client
            .get(&url)
            .header("Origin", allowed_origin)
            .send()
            .await
            .expect("unauth get");
        assert_eq!(unauth_resp.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(
            unauth_resp
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some(allowed_origin)
        );
        assert_eq!(
            unauth_resp
                .headers()
                .get("vary")
                .and_then(|v| v.to_str().ok()),
            Some("Origin")
        );

        let evil_get = client
            .get(&url)
            .bearer_auth("tok-cors")
            .header("Origin", evil_origin)
            .send()
            .await
            .expect("evil get");
        assert_eq!(evil_get.status(), reqwest::StatusCode::OK);
        assert!(
            evil_get
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
    }

    // 4. POST /api/speech/transcribe: authorized (200), unauthorized (401), invalid (400), and disallowed Origin.
    let transcribe_url = format!("http://127.0.0.1:{port}{SPEECH_TRANSCRIBE_PATH}");
    let audio_b64 = base64::engine::general_purpose::STANDARD.encode(vec![0x11u8; 640]);

    let ok_post = client
        .post(&transcribe_url)
        .bearer_auth("tok-cors")
        .header("Origin", allowed_origin)
        .json(&json!({ "audioBase64": audio_b64, "sampleRateHz": 16000, "locale": "en" }))
        .send()
        .await
        .expect("authed transcribe");
    assert_eq!(ok_post.status(), reqwest::StatusCode::OK);
    assert_eq!(
        ok_post
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(allowed_origin)
    );
    assert_eq!(
        ok_post.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    let unauth_post = client
        .post(&transcribe_url)
        .header("Origin", allowed_origin)
        .json(&json!({ "audioBase64": audio_b64 }))
        .send()
        .await
        .expect("unauth transcribe");
    assert_eq!(unauth_post.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth_post
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(allowed_origin)
    );
    assert_eq!(
        unauth_post
            .headers()
            .get("vary")
            .and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    let bad_post = client
        .post(&transcribe_url)
        .bearer_auth("tok-cors")
        .header("Origin", allowed_origin)
        .json(&json!({ "audioBase64": "!!!invalid!!!" }))
        .send()
        .await
        .expect("bad transcribe");
    assert_eq!(bad_post.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_post
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(allowed_origin)
    );
    assert_eq!(
        bad_post.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    let evil_post = client
        .post(&transcribe_url)
        .bearer_auth("tok-cors")
        .header("Origin", evil_origin)
        .json(&json!({ "audioBase64": audio_b64 }))
        .send()
        .await
        .expect("evil transcribe");
    assert_eq!(evil_post.status(), reqwest::StatusCode::OK);
    assert!(
        evil_post
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );

    server.abort();
}

#[tokio::test]
async fn speech_router_with_tickets_and_guard_allows_bound_port_and_dev_origins_through_middleware()
{
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::new(tmp.path().to_path_buf(), "tok-guarded".to_owned());
    service.detach_backend();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let port = listener.local_addr().expect("local_addr").port();
    let http_guard = crate::http_guard::HttpGuard::new(crate::http_guard::HttpGuardConfig::base(
        Some(port),
        true,
    ));
    let tickets = crate::auth::ws_ticket::WsTicketStore::default();
    let app = router_with_tickets_and_guard(service.clone(), tickets, http_guard.clone()).layer(
        axum::middleware::from_fn_with_state(http_guard, crate::http_guard::middleware),
    );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::new();
    let bound_origin = format!("http://127.0.0.1:{port}");
    let dev_origin = "http://localhost:5733";
    let evil_origin = "https://evil.example";

    // Bound-port loopback origin and Vite dev origin pass middleware + OPTIONS preflight -> 204.
    for origin in [bound_origin.as_str(), dev_origin] {
        let resp = client
            .request(
                reqwest::Method::OPTIONS,
                format!("http://127.0.0.1:{port}{SPEECH_MODELS_PATH}"),
            )
            .header("Origin", origin)
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .expect("preflight");
        assert_eq!(resp.status(), reqwest::StatusCode::NO_CONTENT);
        assert_eq!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some(origin)
        );
        assert_eq!(
            resp.headers().get("vary").and_then(|v| v.to_str().ok()),
            Some("Origin")
        );
    }

    // Untrusted origin is rejected with 403 Forbidden without Access-Control-Allow-Origin.
    let evil_resp = client
        .request(
            reqwest::Method::OPTIONS,
            format!("http://127.0.0.1:{port}{SPEECH_STATUS_PATH}"),
        )
        .header("Origin", evil_origin)
        .send()
        .await
        .expect("evil preflight");
    assert_eq!(evil_resp.status(), reqwest::StatusCode::FORBIDDEN);
    assert!(
        evil_resp
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );

    // Detached backend 503 error response on POST /api/speech/transcribe still includes CORS headers.
    let err_503 = client
        .post(format!("http://127.0.0.1:{port}{SPEECH_TRANSCRIBE_PATH}"))
        .bearer_auth("tok-guarded")
        .header("Origin", dev_origin)
        .header("Sec-Fetch-Site", "cross-site")
        .json(&json!({ "audioBase64": "AAAA" }))
        .send()
        .await
        .expect("503 transcribe");
    assert_eq!(err_503.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        err_503
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(dev_origin)
    );
    assert_eq!(
        err_503.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    server.abort();
}

#[tokio::test]
async fn speech_http_transcribe_oversized_body_returns_clean_413_without_tcp_rst() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-oversized".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}{SPEECH_TRANSCRIBE_PATH}");

    // 1. Real reqwest oversized Content-Length body (> 22 MiB, no Expect: 100-continue):
    //    8 sequential POSTs reusing a single Bytes allocation must each receive a clean 413
    //    with `Connection: close` and JSON error body rather than EPIPE/ECONNRESET.
    let oversized_len = SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES + 128;
    let oversized_body = axum::body::Bytes::from(vec![b'A'; oversized_len]);
    for attempt in 0..8 {
        let resp = client
            .post(&url)
            .bearer_auth("tok-oversized")
            .header("Content-Type", "audio/pcm")
            .body(oversized_body.clone())
            .send()
            .await
            .unwrap_or_else(|err| {
                panic!(
                    "oversized Content-Length request #{attempt} failed with transport error: {err}"
                )
            });
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::PAYLOAD_TOO_LARGE,
            "oversized Content-Length request #{attempt} must return 413"
        );
        assert_eq!(
            resp.headers()
                .get(axum::http::header::CONNECTION)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.eq_ignore_ascii_case("close")),
            Some(true),
            "oversized Content-Length request #{attempt} must include Connection: close"
        );
        let err_json: serde_json::Value = resp.json().await.unwrap_or_else(|err| {
            panic!("oversized Content-Length request #{attempt} json: {err}")
        });
        assert_eq!(err_json["ok"], false);
        assert_eq!(err_json["code"], "payload_too_large");
    }

    // 2. Real reqwest chunked/streaming oversized body (no Content-Length, 24 MiB in 64 KiB chunks).
    let chunk = axum::body::Bytes::from(vec![b'B'; 64 * 1024]);
    let stream =
        futures_util::stream::iter((0..384).map(move |_| Ok::<_, std::io::Error>(chunk.clone())));
    let chunked_resp = client
        .post(&url)
        .bearer_auth("tok-oversized")
        .header("Content-Type", "audio/pcm")
        .body(reqwest::Body::wrap_stream(stream))
        .send()
        .await
        .unwrap_or_else(|err| {
            panic!("oversized chunked request failed with transport error: {err}")
        });
    assert_eq!(
        chunked_resp.status(),
        reqwest::StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        chunked_resp
            .headers()
            .get(axum::http::header::CONNECTION)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.eq_ignore_ascii_case("close")),
        Some(true),
        "oversized chunked 413 response must include Connection: close"
    );
    let chunked_json: serde_json::Value = chunked_resp.json().await.expect("chunked 413 json");
    assert_eq!(chunked_json["ok"], false);
    assert_eq!(chunked_json["code"], "payload_too_large");

    // 3. Raw TCP Expect: 100-continue with oversized Content-Length (0 body bytes, write half open):
    //    must reject immediately with 413 (no `100 Continue` prefix), `Connection: close`, and EOF.
    let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect for Expect: 100-continue oversized body");
    let raw_req = format!(
        "POST {SPEECH_TRANSCRIBE_PATH} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer tok-oversized\r\n\
         Content-Type: audio/pcm\r\n\
         Content-Length: {oversized_len}\r\n\
         Expect: 100-continue\r\n\
         \r\n"
    );
    tcp.write_all(raw_req.as_bytes())
        .await
        .expect("write Expect: 100-continue headers");
    tcp.flush()
        .await
        .expect("flush Expect: 100-continue headers");
    let mut raw_resp = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), tcp.read_to_end(&mut raw_resp))
        .await
        .expect("timed out waiting for immediate 413 + EOF on Expect: 100-continue")
        .expect("read Expect: 100-continue 413 response");
    let resp_str = String::from_utf8(raw_resp).expect("Expect: 100-continue 413 response utf8");
    assert!(
        resp_str.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
        "expected direct HTTP/1.1 413 without 100 Continue prefix, got: {resp_str:?}"
    );
    let (head, body) = resp_str
        .split_once("\r\n\r\n")
        .expect("Expect: 100-continue 413 header/body split");
    let has_connection_close = head.lines().skip(1).any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("connection")
                && value.trim().eq_ignore_ascii_case("close")
        })
    });
    assert!(
        has_connection_close,
        "Expect: 100-continue 413 response must include Connection: close, got headers:\n{head}"
    );
    let expect_json: serde_json::Value =
        serde_json::from_str(body).expect("Expect: 100-continue 413 json");
    assert_eq!(expect_json["ok"], false);
    assert_eq!(expect_json["code"], "payload_too_large");

    // 4. Post-rejection health & permit release: a valid small PCM16 request succeeds immediately.
    let pcm16 = vec![0x2Au8; 1600];
    let ok_resp = client
        .post(format!("{url}?sampleRateHz=16000&locale=en"))
        .bearer_auth("tok-oversized")
        .header("Content-Type", "audio/pcm")
        .body(pcm16)
        .send()
        .await
        .expect("post-rejection valid transcribe");
    assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
    let ok_json: serde_json::Value = ok_resp.json().await.expect("post-rejection 200 json");
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["text"], "final:1600b:16000:en:cpu");
    assert_eq!(ok_json["accelerator"], "cpu");
    assert_eq!(ok_json["totalBytes"], 1600);

    assert_eq!(service.active_session_count(), 0);
    server.abort();
}

/// The Python 3 the fake speech helpers run on: the first of `python3`, `py -3` (the Windows launcher) and
/// `python` that runs Python 3, resolved to its `sys.executable` so the backend spawns the interpreter itself
/// (no launcher process in between). Windows installs `python3` and `python` as Microsoft Store stubs that exit
/// 9009, so trying `python3` alone fails every helper round trip there.
fn python3() -> std::path::PathBuf {
    static PYTHON: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    PYTHON
        .get_or_init(|| {
            let probe = "import sys; assert sys.version_info[0] == 3; print(sys.executable)";
            [&["python3"][..], &["py", "-3"], &["python"]]
                .into_iter()
                .find_map(|command| {
                    let out = std::process::Command::new(command[0])
                        .args(&command[1..])
                        .args(["-c", probe])
                        .output()
                        .ok()?;
                    let path = String::from_utf8(out.stdout).ok()?.trim().to_owned();
                    (out.status.success() && !path.is_empty()).then(|| path.into())
                })
                .expect("the fake speech helpers need Python 3 on PATH (python3, py -3 or python)")
        })
        .clone()
}

#[tokio::test]
async fn helper_round_trip_retries_cpu_and_cancels() {
    use super::helper::HelperSpeechBackend;
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::new(tmp.path().to_owned(), "token".into());
    let model = service.model(&service.settings().model_id).unwrap();
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .unwrap()
        .set_len(model.size)
        .unwrap();
    let pid_file = tmp.path().join("pid");
    let trace_file = tmp.path().join("trace");
    let script = tmp.path().join("helper.py");
    let pid_json = serde_json::to_string(pid_file.to_str().unwrap()).unwrap();
    let trace_json = serde_json::to_string(trace_file.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import json, sys, os
pid_file = {pid_json}
trace_file = {trace_json}
for line in sys.stdin:
    req = json.loads(line)
    with open(trace_file, 'a') as f: f.write(json.dumps(req) + '\n')
    kind = req['kind']
    out = {{'id': req['id'], 'ok': True}}
    if kind == 'load':
        if req['acceleration'] == 'auto': out['ok'] = False
        else:
            with open(pid_file, 'w') as f: f.write(str(os.getpid()))
            out['supportsStreaming'] = True
    elif kind == 'feed': out['preview'] = {{'committed':'Americans', 'tentative':'s, ask'}}
    elif kind == 'finish': out['text'] = 'final text'
    print(json.dumps(out), flush=True)
"#
        ),
    )
    .unwrap();
    let backend = HelperSpeechBackend::new(&service, python3(), vec![script.into()]);
    let config = SpeechSessionConfig {
        sample_rate_hz: 24_000,
        locale: Some("en-US".into()),
    };
    let preview = backend
        .transcribe_chunk("first", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .unwrap();
    assert_eq!(preview.as_deref(), Some("Americanss, ask"));
    let pid: u32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    // A9: the engine leads its own group; it is in host.json engineGroups while it lives, so a
    // SIGKILLed host's engine is ended by the app or the next host start. Red before: never recorded.
    #[cfg(unix)]
    assert!(
        goat2_engine_api::owned_groups::pgids().contains(&(pid as i32)),
        "the live speech engine's group is recorded"
    );
    backend.cancel_session("first").await;
    #[cfg(unix)]
    assert!(
        !goat2_engine_api::owned_groups::pgids().contains(&(pid as i32)),
        "released when the session ends"
    );
    #[cfg(target_os = "linux")]
    tokio::time::timeout(Duration::from_secs(10), async {
        while std::path::Path::new(&format!("/proc/{pid}")).exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("helper process exits after cancel");
    #[cfg(not(target_os = "linux"))]
    let _ = pid;
    backend
        .transcribe_chunk("second", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .unwrap();
    assert_eq!(
        backend
            .finish_session("second", &config, 2, &ActiveAccelerator::Cpu)
            .await
            .unwrap(),
        "final text"
    );
    let trace = std::fs::read_to_string(trace_file).unwrap();
    let requests: Vec<serde_json::Value> = trace
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(requests[0]["acceleration"], "auto");
    assert_eq!(requests[1]["acceleration"], "cpu");
    assert_eq!(requests[2]["language"], "en");
    assert_eq!(requests[3]["sampleRateHz"], 24_000);
}

#[tokio::test]
async fn non_streaming_helper_buffers_and_transcribes_once() {
    use super::helper::HelperSpeechBackend;
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::new(tmp.path().to_owned(), "token".into());
    let model = service.model(&service.settings().model_id).unwrap();
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .unwrap()
        .set_len(model.size)
        .unwrap();
    let trace = tmp.path().join("trace");
    let script = tmp.path().join("helper.py");
    std::fs::write(
        &script,
        format!(
            r#"import json, sys
for line in sys.stdin:
    req = json.loads(line)
    with open({}, 'a') as f: f.write(json.dumps(req) + '\n')
    out = {{'id':req['id'], 'ok':True}}
    if req['kind'] == 'load': out['supportsStreaming'] = False
    if req['kind'] == 'transcribe': out['text'] = 'one shot'
    print(json.dumps(out), flush=True)
"#,
            serde_json::to_string(trace.to_str().unwrap()).unwrap()
        ),
    )
    .unwrap();
    let backend = HelperSpeechBackend::new(&service, python3(), vec![script.into()]);
    let config = SpeechSessionConfig {
        sample_rate_hz: 24_000,
        locale: Some("en-GB".into()),
    };
    assert_eq!(
        backend
            .transcribe_chunk("s", &config, &[1, 0], &ActiveAccelerator::Cpu)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        backend
            .transcribe_chunk("s", &config, &[2, 0], &ActiveAccelerator::Cpu)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        backend
            .finish_session("s", &config, 4, &ActiveAccelerator::Cpu)
            .await
            .unwrap(),
        "one shot"
    );
    let lines = std::fs::read_to_string(trace).unwrap();
    let requests: Vec<serde_json::Value> = lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1]["kind"], "transcribe");
    assert_eq!(requests[1]["sampleRateHz"], 24_000);
    assert_eq!(requests[1]["pcm16"], "AQACAA==");
    assert_eq!(requests[1]["language"], "en");
    assert_eq!(
        backend
            .transcribe_oneshot(&config, &[1, 0, 2, 0])
            .await
            .unwrap(),
        "one shot"
    );
    let lines = std::fs::read_to_string(tmp.path().join("trace")).unwrap();
    let requests: Vec<serde_json::Value> = lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // Turn 2 reuses the warm resident worker from turn 1 without a second `load` request.
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2]["kind"], "transcribe");
    assert_eq!(requests[2]["sampleRateHz"], 24_000);
}

struct PausedModelSource {
    writer: tokio::sync::Mutex<Option<tokio::io::DuplexStream>>,
}
#[async_trait]
impl ModelByteSource for PausedModelSource {
    async fn open(
        &self,
        _url: &str,
        _range_start: u64,
    ) -> Result<ModelByteStream, ModelDownloadError> {
        let (reader, mut writer) = tokio::io::duplex(1024);
        writer.write_all(&[1, 2, 3, 4]).await.unwrap();
        *self.writer.lock().await = Some(writer);
        Ok(ModelByteStream {
            start_offset: 0,
            reader: Box::pin(reader),
        })
    }
}

#[tokio::test]
async fn model_management_http_selection_removal_and_download_progress() {
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::new(tmp.path().to_owned(), "token".into());
    let model = service.model(&service.settings().model_id).unwrap();
    let (port, server) = spawn_speech_server(service.clone()).await;
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}/api/speech");
    assert_eq!(
        client
            .get(format!("{base}/catalog"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
    let catalog: serde_json::Value = client
        .get(format!("{base}/catalog"))
        .bearer_auth("token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalog["selectedModelId"], model.id);
    assert_eq!(catalog["models"][0]["installed"], false);
    let select = format!("{base}/models/select");
    let body = json!({"modelId": model.id});
    let response = client
        .post(&select)
        .bearer_auth("token")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        response.json::<serde_json::Value>().await.unwrap()["code"],
        "not_installed"
    );
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .unwrap()
        .set_len(model.size)
        .unwrap();
    let part = service.models().part_path(&model.download_entry()).unwrap();
    std::fs::write(&part, b"partial").unwrap();
    assert_eq!(
        client
            .post(&select)
            .bearer_auth("token")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );
    let guard = service.try_register_session("busy".into()).unwrap();
    let remove = format!("{base}/models/remove");
    assert_eq!(
        client
            .post(&remove)
            .bearer_auth("token")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::CONFLICT
    );
    drop(guard);
    assert_eq!(
        client
            .post(&remove)
            .bearer_auth("token")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );
    assert!(!part.exists());
    let source = Arc::new(PausedModelSource {
        writer: tokio::sync::Mutex::new(None),
    });
    *service.model_source.write().unwrap() = source;
    assert_eq!(
        client
            .post(format!("{base}/models/download"))
            .bearer_auth("token")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::ACCEPTED
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if service
                .download_snapshot()
                .is_some_and(|s| s.downloaded_bytes == 4)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("download makes progress");
    let status: serde_json::Value = client
        .get(format!("{base}/status"))
        .bearer_auth("token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["download"]["downloadedBytes"], 4);
    assert_eq!(status["download"]["totalBytes"], model.size);
    assert_eq!(
        client
            .post(format!("{base}/models/download"))
            .bearer_auth("token")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::CONFLICT
    );
    assert_eq!(
        client
            .post(format!("{base}/models/cancel"))
            .bearer_auth("token")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while service.download_snapshot().is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("download cancels");
    let failing_source = Arc::new(MockModelSource {
        payload: vec![1, 2, 3],
        interrupt_first_at: None,
        ignore_range: true,
        calls: Mutex::new(Vec::new()),
    });
    service.start_download(&model.id, failing_source).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while service
            .download_snapshot()
            .is_none_or(|s| s.state != "failed")
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("download failure is reported");
    let unknown = json!({"modelId":"unknown/model"});
    assert_eq!(
        client
            .post(select)
            .bearer_auth("token")
            .json(&unknown)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NOT_FOUND
    );
    server.abort();
}

#[tokio::test]
async fn speech_ws_enforces_concurrent_session_cap_and_releases_permit_on_disconnect() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-cap".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let mut sockets = Vec::new();
    for i in 0..4 {
        let (ws, _) = tokio_tungstenite::connect_async(format!(
            "ws://127.0.0.1:{port}/ws/speech/cap-{i}?token=tok-cap"
        ))
        .await
        .unwrap_or_else(|e| panic!("session {i} should connect: {e}"));
        sockets.push(ws);
    }
    assert_eq!(service.active_session_count(), 4);

    // 5th concurrent session must be rejected cleanly with 429 Too Many Requests.
    let err = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/cap-overflow?token=tok-cap"
    ))
    .await
    .expect_err("5th concurrent speech WS session must fail with 429");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        }
        other => panic!("expected HTTP 429, got {other:?}"),
    }

    // Closing one active session must release its permit so a new session succeeds.
    let mut first = sockets.remove(0);
    let _ = first.close(None).await;
    drop(first);
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.active_session_count() >= 4 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("disconnected session releases slot");

    let (mut replacement, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/cap-replacement?token=tok-cap"
    ))
    .await
    .expect("replacement session succeeds after permit release");
    let _ = replacement.close(None).await;
    for mut ws in sockets {
        let _ = ws.close(None).await;
    }
    service.shutdown().await;
    assert_eq!(service.active_session_count(), 0);
    server.abort();
}

#[tokio::test]
async fn speech_ws_rejects_invalid_locale_on_start() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-loc".to_owned(),
        MockSpeechBackend::simple(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/bad-locale?token=tok-loc"
    ))
    .await
    .expect("ws connect");

    let oversized = "a".repeat(65);
    for bad_locale in ["../etc/passwd", "en\r\nX-Injected: 1", oversized.as_str()] {
        ws.send(ClientMsg::Text(
            json!({"type": "start", "sampleRateHz": 16000, "locale": bad_locale})
                .to_string()
                .into(),
        ))
        .await
        .expect("send bad start");
        match recv_json_event(&mut ws).await {
            SpeechServerEvent::Error { code, .. } => assert_eq!(
                code, "invalid_config",
                "expected invalid_config for locale {bad_locale:?}"
            ),
            other => panic!("expected invalid_config error for {bad_locale:?}, got {other:?}"),
        }
    }

    // Valid locale still starts cleanly afterwards.
    ws.send(ClientMsg::Text(
        json!({"type": "start", "sampleRateHz": 16000, "locale": "en-US"})
            .to_string()
            .into(),
    ))
    .await
    .expect("send valid start");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Ready { locale, .. } => assert_eq!(locale.as_deref(), Some("en-US")),
        other => panic!("expected Ready, got {other:?}"),
    }

    let _ = ws.close(None).await;
    service.shutdown().await;
    server.abort();
}

struct FailingChunkBackend {
    cancels: AtomicUsize,
}

#[async_trait]
impl SpeechBackend for FailingChunkBackend {
    async fn transcribe_chunk(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        _pcm16: &[u8],
        _accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        Err(SpeechBackendError::Failed("simulated chunk failure".into()))
    }

    async fn finish_session(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        _total_bytes: u64,
        _accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        Ok(String::new())
    }

    async fn cancel_session(&self, _session_id: &str) {
        self.cancels.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn speech_ws_cancels_backend_and_closes_session_on_fatal_chunk_error() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let backend = Arc::new(FailingChunkBackend {
        cancels: AtomicUsize::new(0),
    });
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-err".to_owned(),
        backend.clone(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/chunk-err?token=tok-err"
    ))
    .await
    .expect("ws connect");

    ws.send(ClientMsg::Text(
        json!({"type": "start", "sampleRateHz": 16000})
            .to_string()
            .into(),
    ))
    .await
    .expect("send start");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Ready { .. } => {}
        other => panic!("expected Ready, got {other:?}"),
    }

    ws.send(ClientMsg::Binary(vec![0x11; 320].into()))
        .await
        .expect("send chunk");
    match recv_json_event(&mut ws).await {
        SpeechServerEvent::Error { code, .. } => assert_eq!(code, "transcription_failed"),
        other => panic!("expected transcription_failed error, got {other:?}"),
    }
    let closed_msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("expected Closed event promptly after fatal chunk error")
        .expect("stream frame present")
        .expect("ws frame ok");
    match closed_msg {
        ClientMsg::Text(text) => {
            let ev: SpeechServerEvent = serde_json::from_str(&text).expect("valid JSON");
            assert_eq!(
                ev,
                SpeechServerEvent::Closed {
                    session_id: "chunk-err".to_owned(),
                    reason: "error".to_owned(),
                }
            );
        }
        other => panic!("expected Closed text event, got {other:?}"),
    }
    assert_eq!(
        backend.cancels.load(Ordering::SeqCst),
        1,
        "fatal chunk error must cancel backend session"
    );

    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn helper_tears_down_and_respawns_child_on_chunk_error() {
    use super::helper::HelperSpeechBackend;
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::new(tmp.path().to_owned(), "token".into());
    let model = service.model(&service.settings().model_id).unwrap();
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .unwrap()
        .set_len(model.size)
        .unwrap();
    let pid_log = tmp.path().join("pids.log");
    let script = tmp.path().join("helper_err.py");
    let pid_log_json = serde_json::to_string(pid_log.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import base64, json, os, sys
pid_log = {pid_log_json}
for line in sys.stdin:
    req = json.loads(line)
    kind = req['kind']
    if kind == 'load':
        with open(pid_log, 'a') as f:
            f.write(f"{{os.getpid()}}\n")
        print(json.dumps({{'id': req['id'], 'ok': True, 'supportsStreaming': True}}), flush=True)
    elif kind == 'begin':
        print(json.dumps({{'id': req['id'], 'ok': True}}), flush=True)
    elif kind == 'feed':
        raw = base64.b64decode(req['pcm16'])
        if raw and raw[0] == 2:
            # Desynced/failing reply while child stays alive
            print(json.dumps({{'id': 999999, 'ok': False}}), flush=True)
        else:
            print(json.dumps({{'id': req['id'], 'ok': True, 'preview': {{'committed': 'ok', 'tentative': ''}}}}), flush=True)
"#
        ),
    )
    .unwrap();
    let backend = HelperSpeechBackend::new(&service, python3(), vec![script.into()]);
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en-US".into()),
    };
    let ok1 = backend
        .transcribe_chunk("s-err", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("first chunk proves child started");
    assert_eq!(ok1.as_deref(), Some("ok"));

    let err = backend
        .transcribe_chunk("s-err", &config, &[2, 0], &ActiveAccelerator::Cpu)
        .await
        .expect_err("second chunk must fail");
    assert!(err.to_string().contains("failed"));

    // Subsequent chunk for the same session must spawn a fresh child (different PID) rather than
    // reusing the desynced helper process.
    let ok2 = backend
        .transcribe_chunk("s-err", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("respawned child succeeds");
    assert_eq!(ok2.as_deref(), Some("ok"));

    let pids: Vec<u32> = std::fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .map(|l| l.trim().parse::<u32>().unwrap())
        .collect();
    assert_eq!(
        pids.len(),
        2,
        "errored helper child must be torn down and respawned, got pids {pids:?}"
    );
    assert_ne!(pids[0], pids[1]);
    backend.cancel_session("s-err").await;
}

#[tokio::test]
async fn helper_tears_down_and_respawns_child_on_request_timeout() {
    use super::helper::HelperSpeechBackend;
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::new(tmp.path().to_owned(), "token".into());
    let model = service.model(&service.settings().model_id).unwrap();
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .unwrap()
        .set_len(model.size)
        .unwrap();
    let pid_log = tmp.path().join("pids_timeout.log");
    let script = tmp.path().join("helper_timeout.py");
    let pid_log_json = serde_json::to_string(pid_log.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import base64, json, os, sys, time
pid_log = {pid_log_json}
for line in sys.stdin:
    req = json.loads(line)
    kind = req['kind']
    if kind == 'load':
        with open(pid_log, 'a') as f:
            f.write(f"{{os.getpid()}}\n")
        print(json.dumps({{'id': req['id'], 'ok': True, 'supportsStreaming': True}}), flush=True)
    elif kind == 'begin':
        print(json.dumps({{'id': req['id'], 'ok': True}}), flush=True)
    elif kind == 'feed':
        raw = base64.b64decode(req['pcm16'])
        if raw and raw[0] == 9:
            time.sleep(30)
        else:
            print(json.dumps({{'id': req['id'], 'ok': True, 'preview': {{'committed': 'alive', 'tentative': ''}}}}), flush=True)
"#
        ),
    )
    .unwrap();
    // Arm short request timeout only on feed/begin; load still keeps its 15s startup budget,
    // and chunk #1 completes a full round-trip proving the child is running before chunk #2 hangs.
    let backend = HelperSpeechBackend::new(&service, python3(), vec![script.into()])
        .with_request_timeout(Duration::from_millis(350));
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en-US".into()),
    };

    let ok1 = backend
        .transcribe_chunk("s-timeout", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("initial chunk proves child started");
    assert_eq!(ok1.as_deref(), Some("alive"));

    let timeout_err = backend
        .transcribe_chunk("s-timeout", &config, &[9, 0], &ActiveAccelerator::Cpu)
        .await
        .expect_err("hung helper chunk must time out");
    assert!(
        timeout_err.to_string().contains("timed out"),
        "expected timeout error, got: {timeout_err}"
    );

    // Subsequent chunk must respawn a fresh child with a new PID and succeed cleanly.
    let ok2 = backend
        .transcribe_chunk("s-timeout", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("respawned helper after timeout must succeed");
    assert_eq!(ok2.as_deref(), Some("alive"));

    let pids: Vec<u32> = std::fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .map(|l| l.trim().parse::<u32>().unwrap())
        .collect();
    assert_eq!(
        pids.len(),
        2,
        "expected respawn after timeout, got {pids:?}"
    );
    assert_ne!(pids[0], pids[1]);
    backend.cancel_session("s-timeout").await;
}

#[test]
fn speech_ws_bounded_event_queue_coalesces_and_fails_closed_on_overflow() {
    use super::relay::{
        OutEventOutcome, SPEECH_SERVER_EVENT_CHANNEL_CAPACITY, try_enqueue_server_event,
    };

    let (tx, mut rx) =
        tokio::sync::mpsc::channel::<SpeechServerEvent>(SPEECH_SERVER_EVENT_CHANNEL_CAPACITY);
    let mut overflow_drops = 0usize;

    // Fill bounded channel to exact capacity.
    for i in 0..SPEECH_SERVER_EVENT_CHANNEL_CAPACITY {
        let outcome = try_enqueue_server_event(
            &tx,
            SpeechServerEvent::Error {
                code: format!("err-{i}"),
                message: "queued".to_owned(),
            },
            &mut overflow_drops,
        );
        assert_eq!(outcome, OutEventOutcome::Sent);
    }

    // Non-coalesceable Error on a full channel fails closed with Overflow (never blocks/grows).
    assert_eq!(
        try_enqueue_server_event(
            &tx,
            SpeechServerEvent::Error {
                code: "bad_frame".to_owned(),
                message: "overflow".to_owned(),
            },
            &mut overflow_drops,
        ),
        OutEventOutcome::Overflow
    );

    // Coalesceable Backpressure drops gracefully up to the sustained cap, then fails closed.
    let bp = SpeechServerEvent::Backpressure {
        session_id: "s".to_owned(),
        buffered_bytes: SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
        limit_bytes: SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
        dropped_bytes: 1024,
    };
    let mut coalesced = 0usize;
    let mut hit_overflow = false;
    for _ in 0..100 {
        match try_enqueue_server_event(&tx, bp.clone(), &mut overflow_drops) {
            OutEventOutcome::Coalesced => coalesced += 1,
            OutEventOutcome::Overflow => {
                hit_overflow = true;
                break;
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
    assert!(
        coalesced > 0,
        "expected initial Backpressure frames to coalesce"
    );
    assert!(
        hit_overflow,
        "sustained Backpressure overflow on full channel must fail closed"
    );

    // Drain confirms total buffered events never exceeded SPEECH_SERVER_EVENT_CHANNEL_CAPACITY.
    let mut drained = 0usize;
    while rx.try_recv().is_ok() {
        drained += 1;
    }
    assert_eq!(drained, SPEECH_SERVER_EVENT_CHANNEL_CAPACITY);
}

#[tokio::test]
async fn https_source_enforces_timeouts_and_validates_redirects() {
    use super::management::{HttpsSource, is_allowed_https_redirect};

    // 1. Redirect target validation matrix
    for allowed in [
        "https://huggingface.co/org/model/resolve/main/a.gguf",
        "https://cdn-lfs.hf.co/repos/abc/model.gguf",
        "https://cas-bridge.xethub.hf.co/xet-bridge-us/model.gguf",
        "https://models.example.com/v2/model.gguf",
    ] {
        let url = reqwest::Url::parse(allowed).unwrap();
        assert!(
            is_allowed_https_redirect(Some("models.example.com"), &url),
            "expected redirect target {allowed} to be allowed"
        );
    }
    for blocked in [
        "http://huggingface.co/model.gguf",
        "https://127.0.0.1/model.gguf",
        "https://169.254.169.254/latest/meta-data/",
        "https://[::1]/model.gguf",
        "https://localhost/model.gguf",
        "https://evil.internal/model.gguf",
        "https://evil.example.net/model.gguf",
        "https://user:pass@huggingface.co/model.gguf",
    ] {
        let url = reqwest::Url::parse(blocked).unwrap();
        assert!(
            !is_allowed_https_redirect(Some("models.example.com"), &url),
            "expected redirect target {blocked} to be rejected"
        );
    }

    // 2. Stalled TCP server fails promptly within configured timeouts rather than hanging forever.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stalled listener");
    let port = listener.local_addr().unwrap().port();
    let accept_task = tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.expect("accept");
        tokio::time::sleep(Duration::from_secs(30)).await;
    });

    let err = tokio::time::timeout(
        Duration::from_secs(5),
        HttpsSource.open_with_timeouts(
            &format!("https://127.0.0.1:{port}/model.bin"),
            0,
            Duration::from_millis(150),
            Duration::from_millis(150),
            Duration::from_millis(300),
        ),
    )
    .await
    .expect("HttpsSource must fail within its own timeout budget")
    .err()
    .expect("stalled TLS handshake must return error");
    assert!(matches!(err, ModelDownloadError::SourceError(_)));
    accept_task.abort();
}

#[test]
fn speech_service_auto_discovers_tools_speech_engine_when_env_unset() {
    use super::worker::native::{CONTRACT_FILE, LIBRARY_FILE};
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().join("tools").join("speech-engine");
    std::fs::create_dir_all(&dir).expect("create speech-engine dir");
    std::fs::write(dir.join(CONTRACT_FILE), b"{}").expect("write contract");
    std::fs::write(dir.join(LIBRARY_FILE), b"lib").expect("write library");
    let worker = WorkerCommand {
        program: "goat2-host".into(),
        args: vec!["--speech-worker".into()],
    };
    let service = SpeechService::new_with_env(
        tmp.path().to_path_buf(),
        "tok-auto".to_owned(),
        None,
        None,
        None,
        Some(&worker),
    );
    assert!(
        service.is_backend_attached(),
        "the service must auto-discover <data_dir>/tools/speech-engine when the env is unset"
    );
}

#[test]
fn speech_engine_discovery_supports_bundled_server_archive_and_honors_env_override_and_symlink_guards()
 {
    use super::worker::native::{CONTRACT_FILE, LIBRARY_FILE};
    let tmp = tempfile::tempdir().expect("tempdir");
    let exe_dir = tmp.path().join("server-archive");
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&exe_dir).expect("create exe_dir");
    std::fs::create_dir_all(&data_dir).expect("create data_dir");
    // Mark as packaged server archive with runtime-manifest.json.
    std::fs::write(exe_dir.join("runtime-manifest.json"), b"{}").expect("write manifest");
    let engine = |root: &Path| {
        let dir = root.join("speech-engine");
        std::fs::create_dir_all(&dir).expect("create engine dir");
        std::fs::write(dir.join(CONTRACT_FILE), b"{}").expect("write contract");
        std::fs::write(dir.join(LIBRARY_FILE), b"lib").expect("write library");
        dir
    };
    let bundled = engine(&exe_dir);
    let worker = WorkerCommand {
        program: "goat2-host".into(),
        args: vec!["--speech-worker".into()],
    };

    // 1. Auto-discovers the bundled speech-engine folder beside goat2-host.
    assert_eq!(
        resolve_speech_engine_from(&data_dir, Some(&exe_dir), None),
        Some(bundled.clone())
    );
    let service = SpeechService::new_with_env(
        data_dir.clone(),
        "tok-bundled".to_owned(),
        Some(&exe_dir),
        None,
        None,
        Some(&worker),
    );
    assert!(service.is_backend_attached());
    // Without a worker command there is no local engine, even with the folder present.
    let no_worker = SpeechService::new_with_env(
        data_dir.clone(),
        "tok-none".to_owned(),
        Some(&exe_dir),
        None,
        None,
        None,
    );
    assert!(!no_worker.is_backend_attached());

    // 2. An explicit GOAT2_SPEECH_ENGINE_DIR wins over the bundled folder.
    assert_eq!(
        resolve_speech_engine_from(&data_dir, Some(&exe_dir), Some("/custom/engine".into())),
        Some(PathBuf::from("/custom/engine"))
    );

    // 3. A folder missing its library is not an engine; the capability pack is used instead.
    std::fs::remove_file(bundled.join(LIBRARY_FILE)).expect("remove library");
    assert_eq!(
        resolve_speech_engine_from(&data_dir, Some(&exe_dir), None),
        None
    );
    let pack = engine(&data_dir.join("tools"));
    assert_eq!(
        resolve_speech_engine_from(&data_dir, Some(&exe_dir), None),
        Some(pack)
    );
    std::fs::write(bundled.join(LIBRARY_FILE), b"lib").expect("restore library");

    // 4. Security invariant on packaged hosts: a symlinked bundled library fails closed.
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside-lib");
        std::fs::write(&outside, "evil").expect("write outside");
        std::fs::remove_file(bundled.join(LIBRARY_FILE)).expect("remove library");
        std::os::unix::fs::symlink(&outside, bundled.join(LIBRARY_FILE)).expect("symlink library");
        assert_eq!(
            resolve_speech_engine_from(&data_dir, Some(&exe_dir), None),
            None,
            "a symlinked bundled engine library must fail closed on a packaged host"
        );
    }
}

/// The host starts its own binary as the speech worker with the engine folder as the last argument, and
/// never in Node mode (the Electron RunAsNode fuse can stay off for speech).
#[cfg(unix)]
#[tokio::test]
async fn speech_sessions_start_the_worker_command_with_the_engine_folder_and_no_node_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let report = tmp.path().join("report.json");
    let script = tmp.path().join("worker.py");
    let report_json = serde_json::to_string(report.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import json, os, sys
for line in sys.stdin:
    req = json.loads(line)
    if req['kind'] == 'load':
        with open({report_json} + '.tmp', 'w') as f:
            json.dump({{'argv': sys.argv[1:], 'node_mode': 'ELECTRON_RUN_AS_NODE' in os.environ}}, f)
        os.rename({report_json} + '.tmp', {report_json})
        print(json.dumps({{'id': req['id'], 'ok': True, 'supportsStreaming': False}}), flush=True)
    elif req['kind'] == 'transcribe':
        print(json.dumps({{'id': req['id'], 'ok': True, 'text': 'hi'}}), flush=True)
"#
        ),
    )
    .unwrap();
    let worker = WorkerCommand {
        program: "python3".into(),
        args: vec![script.clone().into_os_string(), "--speech-worker".into()],
    };
    let engine_dir = tmp.path().join("engine");
    let service = SpeechService::new_with_env(
        data_dir,
        "token".into(),
        None,
        None,
        Some(engine_dir.clone().into_os_string()),
        Some(&worker),
    );
    assert!(service.is_backend_attached());
    let model = service.model(&service.settings().model_id).unwrap();
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .unwrap()
        .set_len(model.size)
        .unwrap();
    let backend = service.current_backend().expect("worker backend attached");
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: None,
    };
    let text = backend
        .transcribe_oneshot(&config, &[1, 0, 2, 0])
        .await
        .expect("one-shot through the worker");
    assert_eq!(text, "hi");
    let report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
    assert_eq!(
        report["argv"],
        serde_json::json!(["--speech-worker", engine_dir.to_str().unwrap()])
    );
    assert_eq!(report["node_mode"], serde_json::json!(false));
}

/// A session stuck in an engine request never sees host shutdown: once the drain times out the
/// service ends the engine and what it started, so neither outlives the host (#4771).
#[cfg(unix)]
#[tokio::test]
async fn shutdown_ends_stuck_speech_engines_and_their_children() {
    use super::helper::HelperSpeechBackend;
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::new(tmp.path().to_owned(), "token".into());
    let model = service.model(&service.settings().model_id).unwrap();
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .unwrap()
        .set_len(model.size)
        .unwrap();
    let pids = tmp.path().join("pids");
    let script = tmp.path().join("helper_stuck.py");
    let pids_json = serde_json::to_string(pids.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import base64, json, os, subprocess, sys, time
pids = {pids_json}
for line in sys.stdin:
    req = json.loads(line)
    kind = req['kind']
    if kind == 'load':
        child = subprocess.Popen(['sleep', '300'])
        with open(pids + '.tmp', 'w') as f:
            f.write(f"{{os.getpid()}} {{child.pid}}")
        os.rename(pids + '.tmp', pids)
        print(json.dumps({{'id': req['id'], 'ok': True, 'supportsStreaming': True}}), flush=True)
    elif kind == 'begin':
        print(json.dumps({{'id': req['id'], 'ok': True}}), flush=True)
    elif kind == 'feed':
        time.sleep(300)
"#
        ),
    )
    .unwrap();
    let backend = Arc::new(HelperSpeechBackend::new(
        &service,
        "python3".into(),
        vec![script.into()],
    ));
    service.attach_backend(backend.clone());
    let guard = service
        .try_register_session("s-stuck".into())
        .expect("session registers");
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en-US".into()),
    };
    let stuck = tokio::spawn({
        let backend = backend.clone();
        async move {
            let result = backend
                .transcribe_chunk("s-stuck", &config, &[1, 0], &ActiveAccelerator::Cpu)
                .await;
            drop(guard);
            result
        }
    });
    // The engine proves it started (and started its own child) before shutdown is armed.
    let deadline = Instant::now() + Duration::from_secs(10);
    let (engine, grandchild) = loop {
        if let Ok(text) = std::fs::read_to_string(&pids) {
            let mut it = text.split_whitespace().map(|p| p.parse::<i32>().unwrap());
            break (it.next().unwrap(), it.next().unwrap());
        }
        assert!(Instant::now() < deadline, "speech engine never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    service.shutdown().await;

    let result = tokio::time::timeout(Duration::from_secs(10), stuck)
        .await
        .expect("the stuck request ends once its engine is gone")
        .unwrap();
    assert!(result.is_err(), "a killed engine cannot answer: {result:?}");
    let gone = |pid: i32| {
        // SAFETY: a liveness probe, no signal is sent.
        let missing = unsafe { libc::kill(pid, 0) != 0 };
        missing
            || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit(')')
                    .next()
                    .is_some_and(|rest| rest.trim_start().starts_with('Z'))
            })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !(gone(engine) && gone(grandchild)) {
        assert!(
            Instant::now() < deadline,
            "engine {engine} or its child {grandchild} outlived speech shutdown"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(service.active_session_count(), 0);
}

#[tokio::test]
async fn catalog_http_filters_opt_in_models_preserves_auth_before_query_and_blocks_incompatible_actions()
 {
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::new(tmp.path().to_owned(), "token".into());
    let (port, server) = spawn_speech_server(service.clone()).await;
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}/api/speech");

    // Auth runs before query parsing, even for malformed query strings, with CORS headers intact.
    let unauth = client
        .get(format!("{base}/catalog?includeOptIn=%ZZ"))
        .header("Origin", "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("goat2://app")
    );

    // Default catalog hides 0.6.0 opt-in models and apiModels, while exposing 0.4.1 multilingual models.
    let default_cat: serde_json::Value = client
        .get(format!("{base}/catalog"))
        .bearer_auth("token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let default_ids: Vec<&str> = default_cat["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert!(default_ids.contains(&"handy-computer/moonshine-tiny-ja-gguf"));
    assert!(!default_ids.contains(&"handy-computer/cohere-transcribe-2.0-nano-gguf"));
    assert!(default_cat.get("apiModels").is_none());

    // Opt-in query exposes 0.6.0 models (marked compatible: false) and apiModels.
    let opt_in_cat: serde_json::Value = client
        .get(format!("{base}/catalog?includeOptIn=true"))
        .bearer_auth("token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cohere_nano = opt_in_cat["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "handy-computer/cohere-transcribe-2.0-nano-gguf")
        .expect("opt-in catalog lists Cohere Transcribe 2 Nano");
    assert_eq!(cohere_nano["optIn"], true);
    assert_eq!(cohere_nano["compatible"], false);
    assert_eq!(cohere_nano["minEngineVersion"], "0.6.0");
    assert!(
        opt_in_cat["apiModels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "openai/gpt-4o-mini-transcribe")
    );

    // Downloading or selecting a 0.6.0 model on the 0.4.1 engine fails closed with 409 engine_upgrade_required.
    let nano_id = "handy-computer/cohere-transcribe-2.0-nano-gguf";
    let dl = client
        .post(format!("{base}/models/download"))
        .bearer_auth("token")
        .json(&json!({"modelId": nano_id}))
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        dl.json::<serde_json::Value>().await.unwrap()["code"],
        "engine_upgrade_required"
    );

    let nano_model = service.model(nano_id).unwrap();
    std::fs::create_dir_all(service.models().models_dir()).unwrap();
    std::fs::File::create(service.models().models_dir().join(&nano_model.filename))
        .unwrap()
        .set_len(nano_model.size)
        .unwrap();
    let sel = client
        .post(format!("{base}/models/select"))
        .bearer_auth("token")
        .json(&json!({"modelId": nano_id}))
        .send()
        .await
        .unwrap();
    assert_eq!(sel.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        sel.json::<serde_json::Value>().await.unwrap()["code"],
        "engine_upgrade_required"
    );

    // API-only metadata IDs are rejected as unknown_model (404) by local model actions.
    let api_dl = client
        .post(format!("{base}/models/download"))
        .bearer_auth("token")
        .json(&json!({"modelId": "openai/gpt-4o-mini-transcribe"}))
        .send()
        .await
        .unwrap();
    assert_eq!(api_dl.status(), reqwest::StatusCode::NOT_FOUND);
    assert_eq!(
        api_dl.json::<serde_json::Value>().await.unwrap()["code"],
        "unknown_model"
    );

    server.abort();
}

#[tokio::test]
async fn speech_http_transcribe_takes_m4a_and_ogg_opus_and_refuses_the_rest() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok-http".to_owned(),
        MockSpeechBackend::gpu_crashing(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let (port, server) = spawn_speech_server(service.clone()).await;
    let client = reqwest::Client::new();
    let post = async |content_type: &str, body: &'static [u8]| {
        let response = client
            .post(format!(
                "http://127.0.0.1:{port}{SPEECH_TRANSCRIBE_PATH}?locale=ko&sampleRateHz=48000"
            ))
            .bearer_auth("tok-http")
            .header("Content-Type", content_type)
            .body(body)
            .send()
            .await
            .expect("transcribe");
        let status = response.status().as_u16();
        (
            status,
            response.json::<serde_json::Value>().await.expect("json"),
        )
    };
    let m4a = include_bytes!("relay/fixtures/tone-1s.m4a");
    let opus = include_bytes!("relay/fixtures/tone-1s.opus.ogg");
    for (content_type, body) in [
        ("audio/mp4", &m4a[..]),
        ("audio/x-m4a", &m4a[..]),
        ("audio/ogg; codecs=opus", &opus[..]),
        ("audio/opus", &opus[..]),
    ] {
        let (status, json) = post(content_type, body).await;
        assert_eq!(status, 200, "{content_type}: {json}");
        // The engine hears 16 kHz mono, whatever the file or the query says.
        let bytes = json["totalBytes"].as_u64().unwrap();
        assert!(
            (31_000..=35_000).contains(&bytes),
            "{content_type}: {bytes}"
        );
        assert_eq!(json["text"], format!("final:{bytes}b:16000:ko:cpu"));
    }
    for (content_type, body, status, code) in [
        ("audio/mp4", &opus[..], 400, "invalid_audio"),
        ("audio/ogg", &m4a[..], 400, "invalid_audio"),
        ("audio/mp4", &m4a[..200], 400, "invalid_audio"),
        (
            "audio/mp4",
            &include_bytes!("relay/fixtures/silence-302s.m4a")[..],
            413,
            "audio_too_long",
        ),
        (
            "audio/opus",
            &include_bytes!("relay/fixtures/silence-302s.opus.ogg")[..],
            413,
            "audio_too_long",
        ),
        ("audio/webm", &opus[..], 400, "unsupported_content_type"),
    ] {
        let (got, json) = post(content_type, body).await;
        assert_eq!((got, json["code"].as_str()), (status, Some(code)));
    }
    assert_eq!(service.active_session_count(), 0);
    // Every permit is back.
    let permits: Vec<_> = (0..SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT)
        .map_while(|_| service.try_acquire_http_transcribe_permit())
        .collect();
    assert_eq!(permits.len(), SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT);
    server.abort();
}
