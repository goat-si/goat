use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::contracts::AcpRegistryOperationErrorReason as Reason;
use super::download_resume::{
    ContentRange, DOWNLOAD_RETRY_BASE_DELAY, DownloadOpenError, DownloadStream,
    MAX_STALLED_RETRIES, download_resumable, http_stream_from, parse_content_range,
    partial_path_for, retry_backoff_delay,
};
use super::index::{Agent, BinaryTarget};
use super::install::{ARCHIVE_REQUEST_TIMEOUT, ArchiveDownload, ByteStream, Fault};

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn test_agent_and_target(url: &str, sha256: Option<String>) -> (Agent, BinaryTarget) {
    let agent: Agent = serde_json::from_value(json!({
        "id": "resume-agent",
        "name": "Resume Agent",
        "version": "1.0.0",
        "description": "test",
        "distribution": {
            "binary": {
                "linux-x86_64": {
                    "archive": url,
                    "cmd": "agent",
                    "sha256": sha256,
                }
            }
        }
    }))
    .expect("valid test agent");
    let target = agent
        .distribution
        .binary
        .as_ref()
        .expect("binary distribution")["linux-x86_64"]
        .clone();
    (agent, target)
}

/// Thin HTTP transport delegating to `http_stream_from` for local mock HTTP servers.
struct LocalHttpDownload {
    client: reqwest::Client,
}

impl LocalHttpDownload {
    fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("client"),
        }
    }
}

#[async_trait]
impl ArchiveDownload for LocalHttpDownload {
    async fn open(&self, url: &str) -> Result<ByteStream, String> {
        super::install::http_stream(&self.client, url).await
    }

    async fn open_from(&self, url: &str, offset: u64) -> Result<DownloadStream, DownloadOpenError> {
        http_stream_from(&self.client, url, offset).await
    }
}

async fn read_http_request_head(socket: &mut tokio::net::TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let n = socket.read(&mut byte).await.expect("read request");
        assert_eq!(n, 1, "unexpected EOF while reading HTTP request head");
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head).into_owned()
}

fn header_value<'a>(request_head: &'a str, name: &str) -> Option<&'a str> {
    let lower_name = name.to_ascii_lowercase();
    request_head.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        (k.trim().to_ascii_lowercase() == lower_name).then(|| v.trim())
    })
}

#[test]
fn parses_valid_and_invalid_content_range_headers() {
    assert_eq!(
        parse_content_range("bytes 10-19/20"),
        Some(ContentRange::Bytes {
            start: 10,
            end: 19,
            total: Some(20)
        })
    );
    assert_eq!(
        parse_content_range("BYTES 0-0/*"),
        Some(ContentRange::Bytes {
            start: 0,
            end: 0,
            total: None
        })
    );
    assert_eq!(
        parse_content_range("bytes */1024"),
        Some(ContentRange::Unsatisfied { total: 1024 })
    );
    for invalid in [
        "",
        "items 0-10/20",
        "bytes 10-5/20",
        "bytes 0-20/20",
        "bytes 0-10/5",
        "bytes */*",
        "bytes abc-10/20",
    ] {
        assert_eq!(
            parse_content_range(invalid),
            None,
            "expected None for {invalid:?}"
        );
    }
}

#[test]
fn exponential_backoff_schedule_doubles_deterministically() {
    assert_eq!(
        retry_backoff_delay(0, DOWNLOAD_RETRY_BASE_DELAY),
        Duration::ZERO
    );
    assert_eq!(
        retry_backoff_delay(1, DOWNLOAD_RETRY_BASE_DELAY),
        Duration::from_millis(250)
    );
    assert_eq!(
        retry_backoff_delay(2, DOWNLOAD_RETRY_BASE_DELAY),
        Duration::from_millis(500)
    );
    assert_eq!(
        retry_backoff_delay(3, DOWNLOAD_RETRY_BASE_DELAY),
        Duration::from_millis(1_000)
    );
    assert_eq!(retry_backoff_delay(2, Duration::ZERO), Duration::ZERO);
}

#[tokio::test]
async fn resumes_interrupted_http_download_with_206_and_validates_content_range() {
    let payload: Vec<u8> = (0u8..=255).cycle().take(4_096).collect();
    let split = 1_500usize;
    let payload_for_server = payload.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        // Attempt 1: declare full length, send only the first `split` bytes, then close.
        let (mut s1, _) = listener.accept().await.unwrap();
        let head1 = read_http_request_head(&mut s1).await;
        assert_eq!(header_value(&head1, "range"), None);
        let resp1 = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload_for_server.len()
        );
        s1.write_all(resp1.as_bytes()).await.unwrap();
        s1.write_all(&payload_for_server[..split]).await.unwrap();
        drop(s1);

        // Attempt 2: expect `Range: bytes=<split>-`, answer 206 with matching Content-Range.
        let (mut s2, _) = listener.accept().await.unwrap();
        let head2 = read_http_request_head(&mut s2).await;
        assert_eq!(
            header_value(&head2, "range"),
            Some(format!("bytes={split}-").as_str())
        );
        let tail = &payload_for_server[split..];
        let resp2 = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {split}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload_for_server.len() - 1,
            payload_for_server.len(),
            tail.len()
        );
        s2.write_all(resp2.as_bytes()).await.unwrap();
        s2.write_all(tail).await.unwrap();
    });

    let dir = tempfile::tempdir().unwrap();
    let archive_path = dir.path().join("agent.bin");
    let url = format!("http://{addr}/agent.bin");
    let (agent, target) = test_agent_and_target(&url, Some(sha256_hex(&payload)));

    download_resumable(
        &LocalHttpDownload::new(),
        &agent,
        &target,
        &archive_path,
        ARCHIVE_REQUEST_TIMEOUT,
        Duration::ZERO,
    )
    .await
    .expect("resumed download succeeds");

    server.await.unwrap();
    assert_eq!(std::fs::read(&archive_path).unwrap(), payload);
    assert!(!partial_path_for(&archive_path).exists());
}

#[tokio::test]
async fn falls_back_to_full_overwrite_when_server_replies_200_to_range_request() {
    let payload: Vec<u8> = b"abcdefghijklmnopqrstuvwxyz0123456789".repeat(64);
    let split = 512usize;
    let payload_for_server = payload.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        // Attempt 1: send partial bytes then disconnect.
        let (mut s1, _) = listener.accept().await.unwrap();
        let _ = read_http_request_head(&mut s1).await;
        let resp1 = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload_for_server.len()
        );
        s1.write_all(resp1.as_bytes()).await.unwrap();
        s1.write_all(&payload_for_server[..split]).await.unwrap();
        drop(s1);

        // Attempt 2: receives Range header, ignores it and replies 200 OK with the full body.
        let (mut s2, _) = listener.accept().await.unwrap();
        let head2 = read_http_request_head(&mut s2).await;
        assert_eq!(
            header_value(&head2, "range"),
            Some(format!("bytes={split}-").as_str())
        );
        let resp2 = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload_for_server.len()
        );
        s2.write_all(resp2.as_bytes()).await.unwrap();
        s2.write_all(&payload_for_server).await.unwrap();
    });

    let dir = tempfile::tempdir().unwrap();
    let archive_path = dir.path().join("agent.bin");
    let url = format!("http://{addr}/agent.bin");
    let (agent, target) = test_agent_and_target(&url, Some(sha256_hex(&payload)));

    download_resumable(
        &LocalHttpDownload::new(),
        &agent,
        &target,
        &archive_path,
        ARCHIVE_REQUEST_TIMEOUT,
        Duration::ZERO,
    )
    .await
    .expect("200 OK fallback overwrites cleanly");

    server.await.unwrap();
    assert_eq!(std::fs::read(&archive_path).unwrap(), payload);
    assert!(!partial_path_for(&archive_path).exists());
}

#[tokio::test]
async fn rejects_206_with_mismatched_content_range() {
    let payload: Vec<u8> = b"0123456789".repeat(100);
    let split = 200usize;
    let payload_for_server = payload.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut s1, _) = listener.accept().await.unwrap();
        let _ = read_http_request_head(&mut s1).await;
        let resp1 = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload_for_server.len()
        );
        s1.write_all(resp1.as_bytes()).await.unwrap();
        s1.write_all(&payload_for_server[..split]).await.unwrap();
        drop(s1);

        // Misbehaving server claims bytes 0-.. instead of starting at `split`.
        let (mut s2, _) = listener.accept().await.unwrap();
        let _ = read_http_request_head(&mut s2).await;
        let resp2 = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload_for_server.len() - 1,
            payload_for_server.len(),
            payload_for_server.len()
        );
        s2.write_all(resp2.as_bytes()).await.unwrap();
        s2.write_all(&payload_for_server).await.unwrap();
    });

    let dir = tempfile::tempdir().unwrap();
    let archive_path = dir.path().join("agent.bin");
    let url = format!("http://{addr}/agent.bin");
    let (agent, target) = test_agent_and_target(&url, Some(sha256_hex(&payload)));

    let err = download_resumable(
        &LocalHttpDownload::new(),
        &agent,
        &target,
        &archive_path,
        ARCHIVE_REQUEST_TIMEOUT,
        Duration::ZERO,
    )
    .await
    .expect_err("mismatched Content-Range must fail");

    server.await.unwrap();
    assert!(matches!(
        err,
        Fault::Registry(ref e) if e.reason == Reason::DownloadFailed
    ));
    assert!(!archive_path.exists());
    assert!(!partial_path_for(&archive_path).exists());
}

#[tokio::test]
async fn completes_preseeded_partial_on_416_matching_total() {
    let payload = b"complete-archive-bytes".to_vec();
    let len = payload.len();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut s1, _) = listener.accept().await.unwrap();
        let head = read_http_request_head(&mut s1).await;
        assert_eq!(
            header_value(&head, "range"),
            Some(format!("bytes={len}-").as_str())
        );
        let resp = format!(
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        s1.write_all(resp.as_bytes()).await.unwrap();
    });

    let dir = tempfile::tempdir().unwrap();
    let archive_path = dir.path().join("agent.bin");
    std::fs::write(partial_path_for(&archive_path), &payload).unwrap();
    let url = format!("http://{addr}/agent.bin");
    let (agent, target) = test_agent_and_target(&url, Some(sha256_hex(&payload)));

    download_resumable(
        &LocalHttpDownload::new(),
        &agent,
        &target,
        &archive_path,
        ARCHIVE_REQUEST_TIMEOUT,
        Duration::ZERO,
    )
    .await
    .expect("complete partial verified via 416");

    server.await.unwrap();
    assert_eq!(std::fs::read(&archive_path).unwrap(), payload);
    assert!(!partial_path_for(&archive_path).exists());
}

enum ScriptStep {
    TransientErr,
    Partial {
        resumed: bool,
        chunk: Vec<u8>,
        fail_after: bool,
    },
}

struct ScriptedDownload {
    steps: Vec<ScriptStep>,
    index: AtomicUsize,
    observed_offsets: Arc<std::sync::Mutex<Vec<u64>>>,
}

#[async_trait]
impl ArchiveDownload for ScriptedDownload {
    async fn open(&self, _: &str) -> Result<ByteStream, String> {
        Err("unused".into())
    }

    async fn open_from(&self, _: &str, offset: u64) -> Result<DownloadStream, DownloadOpenError> {
        self.observed_offsets.lock().unwrap().push(offset);
        let idx = self.index.fetch_add(1, Ordering::SeqCst);
        match self.steps.get(idx) {
            Some(ScriptStep::TransientErr) => Err(DownloadOpenError::Transient("503".into())),
            Some(ScriptStep::Partial {
                resumed,
                chunk,
                fail_after,
            }) => {
                let mut items: Vec<Result<Vec<u8>, String>> = Vec::new();
                if !chunk.is_empty() {
                    items.push(Ok(chunk.clone()));
                }
                if *fail_after {
                    items.push(Err("reset".into()));
                }
                Ok(DownloadStream {
                    resumed: *resumed,
                    total_bytes: None,
                    stream: futures::stream::iter(items).boxed(),
                })
            }
            None => Err(DownloadOpenError::Fatal("exhausted".into())),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn progress_resets_stalled_retry_budget_and_exhaustion_stops_after_three_stalls() {
    let dir = tempfile::tempdir().unwrap();
    let offsets = Arc::new(std::sync::Mutex::new(Vec::new()));
    // 2 stalls -> progress ("abcd") resets retry budget -> 2 more stalls -> final chunk ("efgh").
    let transport = ScriptedDownload {
        steps: vec![
            ScriptStep::TransientErr,
            ScriptStep::TransientErr,
            ScriptStep::Partial {
                resumed: false,
                chunk: b"abcd".to_vec(),
                fail_after: true,
            },
            ScriptStep::TransientErr,
            ScriptStep::TransientErr,
            ScriptStep::Partial {
                resumed: true,
                chunk: b"efgh".to_vec(),
                fail_after: false,
            },
        ],
        index: AtomicUsize::new(0),
        observed_offsets: Arc::clone(&offsets),
    };
    let archive_path = dir.path().join("ok.bin");
    let (agent, target) = test_agent_and_target(
        "https://registry.test/ok.bin",
        Some(sha256_hex(b"abcdefgh")),
    );
    download_resumable(
        &transport,
        &agent,
        &target,
        &archive_path,
        ARCHIVE_REQUEST_TIMEOUT,
        DOWNLOAD_RETRY_BASE_DELAY,
    )
    .await
    .expect("progress resets stalled retry budget");
    assert_eq!(std::fs::read(&archive_path).unwrap(), b"abcdefgh");
    assert_eq!(*offsets.lock().unwrap(), vec![0, 0, 0, 4, 4, 4]);

    // 4 consecutive zero-progress failures (1 initial + MAX_STALLED_RETRIES = 3) must fail.
    let stall_offsets = Arc::new(std::sync::Mutex::new(Vec::new()));
    let always_stalled = ScriptedDownload {
        steps: (0..=MAX_STALLED_RETRIES + 2)
            .map(|_| ScriptStep::TransientErr)
            .collect(),
        index: AtomicUsize::new(0),
        observed_offsets: Arc::clone(&stall_offsets),
    };
    let fail_path = dir.path().join("fail.bin");
    let err = download_resumable(
        &always_stalled,
        &agent,
        &target,
        &fail_path,
        ARCHIVE_REQUEST_TIMEOUT,
        DOWNLOAD_RETRY_BASE_DELAY,
    )
    .await
    .expect_err("must fail after 3 stalled retries");
    assert!(matches!(
        err,
        Fault::Registry(ref e) if e.reason == Reason::DownloadFailed
    ));
    assert_eq!(stall_offsets.lock().unwrap().len(), MAX_STALLED_RETRIES + 1);
    assert!(!fail_path.exists());
    assert!(!partial_path_for(&fail_path).exists());
}
