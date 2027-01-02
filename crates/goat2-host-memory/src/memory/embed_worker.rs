//! The Bekko embedding worker: `goat2-host --memory-embed-worker` runs the ONNX Runtime session in its
//! own process so that none of its memory (model, tokenizer parse peak, ONNX Runtime allocations, glibc
//! arenas) stays in `goat2-host`. The host side is [`super::embed_helper`].
//!
//! Wire format: one JSON object per line. The worker first writes a [`Hello`] line, then answers each
//! [`Request`] line with one [`Response`] line carrying the same `id`. The worker exits with code 0
//! when stdin closes (the host went away or unloaded the model) or when no request arrived for its idle
//! limit (a safety net; the host normally stops it first).

use std::ffi::OsString;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use goat2_memory::MemoryError;
use goat2_memory::semantic::BekkoInferenceBackend;
use serde::{Deserialize, Serialize};

/// The hidden `goat2-host` argument that turns the process into an embedding worker.
pub const WORKER_FLAG: &str = "--memory-embed-worker";
/// Worker environment variable: seconds without a request before the worker exits by itself.
pub const IDLE_EXIT_ENV: &str = "GOAT2_EMBED_WORKER_IDLE_SECS";
/// Worker environment variable: maximum footprint/RSS bytes before the worker recycles cleanly
/// after finishing a batch (`0` disables RSS-based recycling).
pub const MAX_RSS_ENV: &str = "GOAT2_EMBED_WORKER_MAX_RSS_BYTES";
/// Worker environment variable: maximum worker lifetime in seconds before clean self-recycle
/// (`0` disables age-based recycling).
pub const MAX_AGE_ENV: &str = "GOAT2_EMBED_WORKER_MAX_AGE_SECS";
/// Name in the [`Hello`] line.
pub const HELLO_NAME: &str = "goat2-embed-worker";
/// Wire protocol version; the host refuses a worker that speaks another one.
pub const PROTOCOL_VERSION: u32 = 1;
/// Longest accepted line in either direction (a batch of vectors or texts stays far below it).
pub const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;
/// Idle limit when the host passes none.
pub const DEFAULT_WORKER_IDLE_EXIT: Duration = Duration::from_secs(120);
/// Default footprint/RSS recycle ceiling (576 MiB on macOS where ONNX CPU_MEMORY_ARENA holds
/// ~515 MiB steady-state after indexing; 384 MiB on Linux; Windows currently relies on idle/age
/// recycling because `current_process_footprint_bytes` is unimplemented there).
#[cfg(target_os = "macos")]
pub const DEFAULT_WORKER_MAX_RSS_BYTES: u64 = 576 * 1024 * 1024;
#[cfg(not(target_os = "macos"))]
pub const DEFAULT_WORKER_MAX_RSS_BYTES: u64 = 384 * 1024 * 1024;
/// Default maximum worker lifetime (10 minutes) so periodic turns cannot pin a worker forever.
pub const DEFAULT_WORKER_MAX_AGE: Duration = Duration::from_secs(600);
/// Inactivity period after a request before trimming freed heap pages once while idle.
pub const DEFAULT_IDLE_TRIM_AFTER: Duration = Duration::from_secs(15);

/// Lifecycle limits controlling idle exit, idle heap trimming, and RSS/age self-recycling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerLimits {
    pub idle_exit: Duration,
    pub idle_trim_after: Duration,
    /// `0` disables RSS-based self-recycling.
    pub max_rss_bytes: u64,
    /// `None` disables age-based self-recycling.
    pub max_age: Option<Duration>,
}

impl WorkerLimits {
    /// Limits for the real worker process, reading [`IDLE_EXIT_ENV`], [`MAX_RSS_ENV`], and
    /// [`MAX_AGE_ENV`] with safe production defaults.
    pub fn from_env() -> Self {
        let idle_exit = idle_exit_from_env();
        let max_rss_bytes = std::env::var(MAX_RSS_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_WORKER_MAX_RSS_BYTES);
        let max_age = match std::env::var(MAX_AGE_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            Some(0) => None,
            Some(secs) => Some(Duration::from_secs(secs)),
            None => Some(DEFAULT_WORKER_MAX_AGE),
        };
        Self {
            idle_exit,
            idle_trim_after: DEFAULT_IDLE_TRIM_AFTER.min(idle_exit),
            max_rss_bytes,
            max_age,
        }
    }

    /// Idle-only limits (no RSS or max-age recycle), used by in-process unit tests that share the
    /// test binary's address space.
    pub fn for_idle_only(idle_exit: Duration) -> Self {
        Self {
            idle_exit,
            idle_trim_after: DEFAULT_IDLE_TRIM_AFTER.min(idle_exit),
            max_rss_bytes: 0,
            max_age: None,
        }
    }
}

/// First line the worker writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub hello: String,
    pub protocol: u32,
}

impl Hello {
    pub fn current() -> Self {
        Self {
            hello: HELLO_NAME.to_owned(),
            protocol: PROTOCOL_VERSION,
        }
    }
}

/// One request line from the host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Loads the verified model and tokenizer into the worker's session.
    Load {
        id: u64,
        model: PathBuf,
        tokenizer: PathBuf,
    },
    /// Embeds `texts` with the loaded session.
    Embed { id: u64, texts: Vec<String> },
}

impl Request {
    pub fn id(&self) -> u64 {
        match self {
            Self::Load { id, .. } | Self::Embed { id, .. } => *id,
        }
    }
}

/// One response line from the worker.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ram_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vectors: Option<Vec<Vec<f32>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// True when the worker is exiting cleanly after this response (RSS or age recycle threshold).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recycling: bool,
}

impl Response {
    fn failed(id: u64, err: impl ToString) -> Self {
        Self {
            id,
            ok: false,
            error: Some(err.to_string()),
            ..Self::default()
        }
    }
}

/// Reads one newline-terminated line of at most [`MAX_LINE_BYTES`]. `Ok(None)` at end of input; an
/// over-long line is an error (the stream cannot be resynchronised safely).
pub fn read_bounded_line(reader: &mut impl BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.len() > MAX_LINE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "embedding protocol line too long",
        ));
    }
    while matches!(line.last(), Some(b'\n' | b'\r')) {
        line.pop();
    }
    Ok(Some(line))
}

/// Entry point of `goat2-host --memory-embed-worker` (limits from [`IDLE_EXIT_ENV`],
/// [`MAX_RSS_ENV`], and [`MAX_AGE_ENV`]); returns the exit code. Extra arguments are ignored.
pub fn run_from_args(_args: impl Iterator<Item = OsString>) -> i32 {
    let limits = WorkerLimits::from_env();
    let backend: Arc<dyn BekkoInferenceBackend> =
        match goat2_memory::semantic::default_onnx_backend() {
            Some(backend) => backend,
            None => Arc::new(NoRuntimeBackend),
        };
    serve_with_limits(
        backend,
        std::io::BufReader::new(std::io::stdin()),
        std::io::stdout(),
        limits,
        true,
        goat2_host_kit::heap::current_process_footprint_bytes,
    )
}

/// The idle limit [`IDLE_EXIT_ENV`] sets, or [`DEFAULT_WORKER_IDLE_EXIT`].
pub fn idle_exit_from_env() -> Duration {
    std::env::var(IDLE_EXIT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .map_or(DEFAULT_WORKER_IDLE_EXIT, Duration::from_secs)
}

/// Serves requests from `input` until it closes, a write fails, or `idle` passes without a request.
/// Returns 0 on those clean exits and 2 when the input is unreadable or a line is too long. With
/// `exit_process_on_eof` (a real worker process) the reader ends the process the moment input closes,
/// even while an inference is stuck, so a worker never outlives its host.
pub fn serve<R, W>(
    backend: Arc<dyn BekkoInferenceBackend>,
    input: R,
    output: W,
    idle: Duration,
    exit_process_on_eof: bool,
) -> i32
where
    R: BufRead + Send + 'static,
    W: Write,
{
    serve_with_limits(
        backend,
        input,
        output,
        WorkerLimits::for_idle_only(idle),
        exit_process_on_eof,
        || None,
    )
}

/// Like [`serve`], enforcing [`WorkerLimits`] (idle exit, idle heap trim, RSS/footprint ceiling,
/// and maximum worker age) with an injectable footprint reader for deterministic tests.
pub fn serve_with_limits<R, W, F>(
    backend: Arc<dyn BekkoInferenceBackend>,
    input: R,
    mut output: W,
    limits: WorkerLimits,
    exit_process_on_eof: bool,
    rss_reader: F,
) -> i32
where
    R: BufRead + Send + 'static,
    W: Write,
    F: Fn() -> Option<u64>,
{
    if write_line(&mut output, &Hello::current()).is_err() {
        return 0;
    }
    let (tx, rx) = mpsc::sync_channel::<std::io::Result<Option<Vec<u8>>>>(1);
    std::thread::spawn(move || {
        let mut input = input;
        loop {
            let line = read_bounded_line(&mut input);
            let is_eof = matches!(line, Ok(None));
            let stop = !matches!(line, Ok(Some(_)));
            if exit_process_on_eof && is_eof {
                // Non-blocking try_send so a hung inference with a queued request can never block
                // EOF teardown; give an idle main loop 150 ms to unload cleanly before exiting.
                if tx.try_send(line).is_ok() {
                    std::thread::sleep(Duration::from_millis(150));
                }
                std::process::exit(0);
            }
            if tx.send(line).is_err() || stop {
                return;
            }
        }
    });
    let started = Instant::now();
    let mut last_activity = started;
    let mut needs_idle_trim = false;
    loop {
        let now = Instant::now();
        let idle_remaining = limits
            .idle_exit
            .saturating_sub(now.saturating_duration_since(last_activity));
        if idle_remaining.is_zero() {
            emit_clean_recycle(&mut output);
            backend.unload();
            goat2_host_kit::heap::release_free_heap();
            return 0;
        }
        let mut wait = idle_remaining;
        if let Some(max_age) = limits.max_age {
            let age_remaining = max_age.saturating_sub(now.saturating_duration_since(started));
            if age_remaining.is_zero() {
                emit_clean_recycle(&mut output);
                backend.unload();
                goat2_host_kit::heap::release_free_heap();
                return 0;
            }
            wait = wait.min(age_remaining);
        }
        if needs_idle_trim && limits.idle_trim_after < limits.idle_exit {
            let trim_remaining = limits
                .idle_trim_after
                .saturating_sub(now.saturating_duration_since(last_activity));
            if trim_remaining.is_zero() {
                goat2_host_kit::heap::release_free_heap();
                needs_idle_trim = false;
                if rss_exceeded(limits.max_rss_bytes, &rss_reader) {
                    emit_clean_recycle(&mut output);
                    backend.unload();
                    goat2_host_kit::heap::release_free_heap();
                    return 0;
                }
            } else {
                wait = wait.min(trim_remaining);
            }
        }
        let line = match rx.recv_timeout(wait) {
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) => {
                backend.unload();
                goat2_host_kit::heap::release_free_heap();
                return 0;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => return 2,
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        needs_idle_trim = true;
        let (mut response, is_embed) = match serde_json::from_slice::<Request>(&line) {
            Ok(request) => {
                let is_embed = matches!(request, Request::Embed { .. });
                (handle(backend.as_ref(), request), is_embed)
            }
            Err(err) => (
                Response::failed(0, format!("invalid embedding request: {err}")),
                false,
            ),
        };
        let recycle_now = is_embed
            && (limits
                .max_age
                .is_some_and(|max_age| started.elapsed() >= max_age)
                || rss_exceeded(limits.max_rss_bytes, &rss_reader));
        if recycle_now {
            response.recycling = true;
        }
        if write_line(&mut output, &response).is_err() {
            backend.unload();
            goat2_host_kit::heap::release_free_heap();
            return 0;
        }
        // Stamp completion too so a slow Load/Embed never looks immediately idle on the next tick.
        last_activity = Instant::now();
        if recycle_now {
            backend.unload();
            goat2_host_kit::heap::release_free_heap();
            return 0;
        }
    }
}

fn emit_clean_recycle(output: &mut impl Write) {
    let notice = Response {
        id: 0,
        ok: true,
        recycling: true,
        ..Response::default()
    };
    let _ = write_line(output, &notice);
}

fn rss_exceeded(max_rss_bytes: u64, rss_reader: &impl Fn() -> Option<u64>) -> bool {
    max_rss_bytes > 0 && rss_reader().is_some_and(|rss| rss >= max_rss_bytes)
}

fn handle(backend: &dyn BekkoInferenceBackend, request: Request) -> Response {
    match request {
        Request::Load {
            id,
            model,
            tokenizer,
        } => {
            backend.unload();
            let res = match backend.load(&model, &tokenizer) {
                Ok(ram_bytes) => Response {
                    id,
                    ok: true,
                    ram_bytes: Some(ram_bytes),
                    ..Response::default()
                },
                Err(err) => Response::failed(id, err),
            };
            // Parsing tokenizer.json peaks near 400 MB; release freed glibc arenas in the worker.
            goat2_host_kit::heap::release_free_heap();
            res
        }
        Request::Embed { id, texts } => {
            if !backend.is_loaded() {
                return Response::failed(id, "embedding worker has no loaded model");
            }
            let res = match backend.embed_batch(&texts) {
                Ok(vectors) => Response {
                    id,
                    ok: true,
                    vectors: Some(vectors),
                    ..Response::default()
                },
                Err(err) => Response::failed(id, err),
            };
            // Return transient tensor/arena allocations to the OS before sampling footprint.
            goat2_host_kit::heap::release_free_heap();
            res
        }
    }
}

fn write_line(output: &mut impl Write, value: &impl Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    line.push(b'\n');
    output.write_all(&line)?;
    output.flush()
}

/// Backend of a build without ONNX Runtime: every load fails, so the host keeps Exact + FTS5.
struct NoRuntimeBackend;

impl BekkoInferenceBackend for NoRuntimeBackend {
    fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, MemoryError> {
        Err(MemoryError::IndexUnavailable(
            "this build has no ONNX Runtime; using Exact+FTS5 fallback".to_owned(),
        ))
    }
    fn unload(&self) {}
    fn is_loaded(&self) -> bool {
        false
    }
    fn embed_batch(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        Err(MemoryError::IndexUnavailable(
            "this build has no ONNX Runtime".to_owned(),
        ))
    }
}
