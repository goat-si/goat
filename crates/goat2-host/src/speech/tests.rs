use std::io::Cursor;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::io::{AsyncRead, ReadBuf};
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
    let outcome = mgr
        .download(&entry, &source)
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
