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
use std::time::Duration;

use goat2_memory::MemoryError;
use goat2_memory::semantic::BekkoInferenceBackend;
use serde::{Deserialize, Serialize};

/// The hidden `goat2-host` argument that turns the process into an embedding worker.
pub const WORKER_FLAG: &str = "--memory-embed-worker";
/// Worker environment variable: seconds without a request before the worker exits by itself.
pub const IDLE_EXIT_ENV: &str = "GOAT2_EMBED_WORKER_IDLE_SECS";
/// Name in the [`Hello`] line.
pub const HELLO_NAME: &str = "goat2-embed-worker";
/// Wire protocol version; the host refuses a worker that speaks another one.
pub const PROTOCOL_VERSION: u32 = 1;
/// Longest accepted line in either direction (a batch of vectors or texts stays far below it).
pub const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;
/// Idle limit when the host passes none.
pub const DEFAULT_WORKER_IDLE_EXIT: Duration = Duration::from_secs(240);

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

/// Entry point of `goat2-host --memory-embed-worker` (idle limit from [`IDLE_EXIT_ENV`]); returns the
/// exit code. Extra arguments are ignored.
pub fn run_from_args(_args: impl Iterator<Item = OsString>) -> i32 {
    let idle = idle_exit_from_env();
    let backend: Arc<dyn BekkoInferenceBackend> =
        match goat2_memory::semantic::default_onnx_backend() {
            Some(backend) => backend,
            None => Arc::new(NoRuntimeBackend),
        };
    serve(
        backend,
        std::io::BufReader::new(std::io::stdin()),
        std::io::stdout(),
        idle,
        true,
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
    mut output: W,
    idle: Duration,
    exit_process_on_eof: bool,
) -> i32
where
    R: BufRead + Send + 'static,
    W: Write,
{
    if write_line(&mut output, &Hello::current()).is_err() {
        return 0;
    }
    let (tx, rx) = mpsc::sync_channel::<std::io::Result<Option<Vec<u8>>>>(1);
    std::thread::spawn(move || {
        let mut input = input;
        loop {
            let line = read_bounded_line(&mut input);
            if exit_process_on_eof && matches!(line, Ok(None)) {
                std::process::exit(0);
            }
            let stop = !matches!(line, Ok(Some(_)));
            if tx.send(line).is_err() || stop {
                return;
            }
        }
    });
    loop {
        let line = match rx.recv_timeout(idle) {
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) | Err(mpsc::RecvTimeoutError::Timeout) => return 0,
            Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => return 2,
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let response = match serde_json::from_slice::<Request>(&line) {
            Ok(request) => handle(backend.as_ref(), request),
            Err(err) => Response::failed(0, format!("invalid embedding request: {err}")),
        };
        if write_line(&mut output, &response).is_err() {
            return 0;
        }
    }
}

fn handle(backend: &dyn BekkoInferenceBackend, request: Request) -> Response {
    match request {
        Request::Load {
            id,
            model,
            tokenizer,
        } => {
            backend.unload();
            match backend.load(&model, &tokenizer) {
                Ok(ram_bytes) => Response {
                    id,
                    ok: true,
                    ram_bytes: Some(ram_bytes),
                    ..Response::default()
                },
                Err(err) => Response::failed(id, err),
            }
        }
        Request::Embed { id, texts } => {
            if !backend.is_loaded() {
                return Response::failed(id, "embedding worker has no loaded model");
            }
            match backend.embed_batch(&texts) {
                Ok(vectors) => Response {
                    id,
                    ok: true,
                    vectors: Some(vectors),
                    ..Response::default()
                },
                Err(err) => Response::failed(id, err),
            }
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
