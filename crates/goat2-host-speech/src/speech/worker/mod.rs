//! The speech worker: `goat2-host --speech-worker <engine dir>`, the process
//! [super::helper::HelperSpeechBackend] starts per live session or one-shot transcription. It replaces the Node
//! speech helper (which ran under the Electron binary in Node mode) with the host binary itself, calling the
//! bundled native engine through its C interface ([native]). Same protocol as before (crate PROTOCOL.md): one
//! JSON request per stdin line, one reply per stdout line, one request at a time; stderr is a log only.
//!
//! The engine runs in this separate process, never in the host: a native crash or a GPU driver fault ends one
//! dictation, and the host retries a failed accelerated load once on the CPU in a fresh process.
pub mod native;
pub mod pcm;
#[cfg(test)]
mod tests;

use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};

/// `goat2-host` argument that runs this worker.
pub const WORKER_FLAG: &str = "--speech-worker";
/// The longest request line: 300 s of 48 kHz PCM16 in base64, plus the JSON around it.
pub const MAX_LINE_BYTES: usize = (48_000 * 2 * 300usize).div_ceil(3) * 4 + 64 * 1024;
/// The worker's thread stack: GPU backend setup inside the engine needs more than a default thread gets.
const WORKER_STACK_BYTES: usize = 16 * 1024 * 1024;
/// JavaScript's Number.MAX_SAFE_INTEGER: request ids are safe integers, as the Node helper required.
const MAX_SAFE_ID: i64 = (1 << 53) - 1;
const KINDS: [&str; 6] = ["probe", "load", "begin", "feed", "finish", "transcribe"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineErrorKind {
    /// The model refused the audio as longer than it accepts.
    InputTooLong,
    /// The model stopped at its output limit.
    OutputTruncated,
    Other,
}

#[derive(Debug, Clone)]
pub struct EngineError {
    pub message: String,
    pub kind: EngineErrorKind,
}

impl EngineError {
    pub fn other(message: String) -> Self {
        Self {
            message,
            kind: EngineErrorKind::Other,
        }
    }
}

pub struct LoadedModel {
    pub backend: String,
    pub supports_streaming: bool,
    /// The longest audio the model takes in one run, or 0 for no limit.
    pub max_audio_ms: i64,
}

pub struct FeedUpdate {
    pub committed_changed: bool,
    pub tentative_changed: bool,
    pub revision: i32,
}

#[derive(Clone)]
pub struct StreamText {
    pub full: String,
    pub committed: String,
    pub tentative: String,
}

/// The engine operations the protocol needs; [native::NativeEngine] in production, a fake in tests.
pub trait Native {
    /// The engine version; loads the library without a model.
    fn version(&mut self) -> Result<String, EngineError>;
    /// Loads the model with "auto" or "cpu" acceleration.
    fn load(&mut self, path: &str, acceleration: &str) -> Result<LoadedModel, EngineError>;
    /// Opens a session and begins a stream on it.
    fn begin(&mut self, language: Option<&str>) -> Result<(), EngineError>;
    fn feed(&mut self, pcm: &[f32]) -> Result<FeedUpdate, EngineError>;
    fn stream_text(&mut self) -> Result<StreamText, EngineError>;
    /// Finalizes the stream, returns its full text, resets it and frees its session.
    fn finish(&mut self) -> Result<String, EngineError>;
    /// Transcribes one window in a session of its own.
    fn run(&mut self, pcm: &[f32], language: Option<&str>) -> Result<String, EngineError>;
    fn holds_model(&self) -> bool;
    /// Frees any stream session and the model.
    fn release(&mut self);
}

pub struct Worker<N: Native> {
    native: N,
    model: Option<LoadedModel>,
    streaming: bool,
}

type Reply = Result<Map<String, Value>, String>;

impl<N: Native> Worker<N> {
    pub fn new(native: N) -> Self {
        Self {
            native,
            model: None,
            streaming: false,
        }
    }

    /// Answers one request line with one reply line (without its LF).
    pub fn handle_line(&mut self, line: &[u8]) -> String {
        let reply = match parse_request(line) {
            Ok((id, request)) => {
                let result = self.run(&request);
                let mut reply = Map::new();
                reply.insert("id".into(), json!(id));
                match result {
                    Ok(fields) => {
                        reply.insert("ok".into(), json!(true));
                        reply.extend(fields);
                    }
                    Err(error) => {
                        reply.insert("ok".into(), json!(false));
                        reply.insert("error".into(), json!(error));
                    }
                }
                Value::Object(reply)
            }
            Err(id) => json!({"id": id, "ok": false, "error": "Invalid speech request."}),
        };
        serialize_reply(&reply)
    }

    /// Serves requests until input ends, then frees the engine. Returns whether a model was loaded, so the
    /// caller ends the process without running library teardown.
    pub fn serve<R: BufRead, W: Write>(
        &mut self,
        mut input: R,
        out: &mut W,
    ) -> std::io::Result<bool> {
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = std::io::Read::take(&mut input, MAX_LINE_BYTES as u64 + 1)
                .read_until(b'\n', &mut line)?;
            if read == 0 {
                break;
            }
            let reply = if line.last() != Some(&b'\n') && line.len() > MAX_LINE_BYTES {
                input.skip_until(b'\n')?;
                serialize_reply(
                    &json!({"id": null, "ok": false, "error": "Invalid speech request."}),
                )
            } else {
                let text = line.trim_ascii_end();
                if text.trim_ascii().is_empty() {
                    continue;
                }
                self.handle_line(text)
            };
            out.write_all(reply.as_bytes())?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
        let held = self.native.holds_model();
        self.native.release();
        self.model = None;
        self.streaming = false;
        Ok(held)
    }

    fn run(&mut self, request: &Map<String, Value>) -> Reply {
        let kind = request
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "probe" => {
                let version = self.native.version().map_err(|e| e.message)?;
                Ok(fields(
                    json!({"engine": "transcribe-cpp", "version": version}),
                ))
            }
            "load" => self.load(request),
            "begin" => {
                if self.model.is_none() {
                    return Err("No speech model is loaded.".into());
                }
                if self.streaming {
                    return Err("A speech stream is already running.".into());
                }
                self.native
                    .begin(language(request))
                    .map_err(|e| e.message)?;
                self.streaming = true;
                Ok(Map::new())
            }
            "feed" => self.feed(request),
            "finish" => {
                if !self.streaming {
                    return Err("No speech stream is running.".into());
                }
                let text = self.native.finish().map_err(|e| e.message)?;
                self.streaming = false;
                if pcm::utf16_len(&text) > pcm::MAX_TEXT_UNITS {
                    return Err("Speech response is too large.".into());
                }
                Ok(fields(json!({"text": text})))
            }
            "transcribe" => {
                let max_audio_ms = self
                    .model
                    .as_ref()
                    .ok_or("No speech model is loaded.")?
                    .max_audio_ms;
                let pcm = audio(
                    request,
                    pcm::TRANSCRIBE_SECONDS,
                    "Invalid speech audio length.",
                )?;
                if pcm.len() > pcm::MAX_TRANSCRIBE_SAMPLES {
                    return Err("Invalid speech audio length.".into());
                }
                let text =
                    pcm::transcribe(&mut self.native, max_audio_ms, &pcm, language(request))?;
                Ok(fields(json!({"text": text})))
            }
            _ => Err("Unknown speech request.".into()),
        }
    }

    fn load(&mut self, request: &Map<String, Value>) -> Reply {
        if self.model.is_some() {
            return Err("A speech model is already loaded.".into());
        }
        let path = request
            .get("path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty() && !path.contains('\0'))
            .ok_or("A model path is required.")?;
        let acceleration = request
            .get("acceleration")
            .and_then(Value::as_str)
            .filter(|value| matches!(*value, "auto" | "cpu"))
            .ok_or("Unknown acceleration.")?;
        let model = self
            .native
            .load(path, acceleration)
            .map_err(|e| e.message)?;
        let reply = fields(
            json!({"backend": model.backend, "supportsStreaming": model.supports_streaming}),
        );
        self.model = Some(model);
        Ok(reply)
    }

    fn feed(&mut self, request: &Map<String, Value>) -> Reply {
        if !self.streaming {
            return Err("No speech stream is running.".into());
        }
        let pcm = audio(request, pcm::FEED_SECONDS, "Invalid speech chunk length.")?;
        if pcm.len() > pcm::MAX_FEED_SAMPLES {
            return Err("Invalid speech chunk length.".into());
        }
        let update = self.native.feed(&pcm).map_err(|e| e.message)?;
        let preview = if update.committed_changed || update.tentative_changed {
            let text = self.native.stream_text().map_err(|e| e.message)?;
            json!({"committed": text.committed, "tentative": text.tentative})
        } else {
            Value::Null
        };
        Ok(fields(
            json!({"revision": update.revision, "preview": preview}),
        ))
    }
}

fn fields(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn language(request: &Map<String, Value>) -> Option<&str> {
    request
        .get("language")
        .and_then(Value::as_str)
        .filter(|language| !language.is_empty() && !language.contains('\0'))
}

/// The request's audio, refused by size before it is decoded.
fn audio(
    request: &Map<String, Value>,
    max_seconds: u64,
    too_long: &'static str,
) -> Result<Vec<f32>, String> {
    let base64 = request
        .get("pcm16")
        .and_then(Value::as_str)
        .ok_or("Invalid speech audio length.")?;
    let rate = request
        .get("sampleRateHz")
        .and_then(integer)
        .and_then(|rate| u32::try_from(rate).ok())
        .ok_or("Unsupported sample rate.")?;
    Ok(pcm::bounded_pcm(base64, rate, max_seconds, too_long)?)
}

/// A JSON number that is a safe integer (1 and 1.0 both count, as in JavaScript).
fn integer(value: &Value) -> Option<i64> {
    let number = value.as_number()?;
    let id = match number.as_i64() {
        Some(id) => id,
        None => {
            let float = number.as_f64()?;
            if float.fract() != 0.0 || float.abs() > MAX_SAFE_ID as f64 {
                return None;
            }
            float as i64
        }
    };
    (id.abs() <= MAX_SAFE_ID).then_some(id)
}

/// The request object and its id, or the id (when there is one) of a request that is not valid.
fn parse_request(line: &[u8]) -> Result<(i64, Map<String, Value>), Option<i64>> {
    let Ok(Value::Object(request)) = serde_json::from_slice::<Value>(line) else {
        return Err(None);
    };
    let id = request.get("id").and_then(integer).ok_or(None)?;
    match request.get("kind").and_then(Value::as_str) {
        Some(kind) if KINDS.contains(&kind) => Ok((id, request)),
        _ => Err(Some(id)),
    }
}

/// One stdout line; a reply longer than [pcm::MAX_REPLY_BYTES] becomes an error reply for its id.
pub fn serialize_reply(reply: &Value) -> String {
    let line = serde_json::to_string(reply).unwrap_or_default();
    if !line.is_empty() && line.len() <= pcm::MAX_REPLY_BYTES {
        return line;
    }
    let id = reply.get("id").cloned().unwrap_or(Value::Null);
    format!(r#"{{"id":{id},"ok":false,"error":"Speech response is too large."}}"#)
}

/// Runs the worker when this process was started as `goat2-host --speech-worker ...` and returns its exit code.
pub fn maybe_run_from_args() -> Option<i32> {
    let mut argv = std::env::args_os().skip(1);
    (argv.next().as_deref() == Some(std::ffi::OsStr::new(WORKER_FLAG))).then(|| run_from_args(argv))
}

/// `goat2-host --speech-worker <engine dir>`: serves stdin until it closes. Returns the exit code.
pub fn run_from_args(mut args: impl Iterator<Item = std::ffi::OsString>) -> i32 {
    let (Some(dir), None) = (args.next(), args.next()) else {
        eprintln!("usage: goat2-host {WORKER_FLAG} <speech engine directory>");
        return 2;
    };
    let worker = std::thread::Builder::new()
        .name("speech-worker".into())
        .stack_size(WORKER_STACK_BYTES)
        .spawn(move || {
            let mut worker = Worker::new(native::NativeEngine::new(dir.into()));
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            worker.serve(std::io::stdin().lock(), &mut out)
        });
    match worker.map(|handle| handle.join()) {
        Ok(Ok(Ok(held))) => {
            if held {
                // The engine is freed; skip the C++ static destructors of the GPU backends, which can abort a
                // process that ran a model (GOAT 1 native.ts:120-121 killed itself for the same reason).
                // SAFETY: stdout was flushed after every reply and no other thread holds state that must outlive this.
                unsafe { libc::_exit(0) }
            }
            0
        }
        _ => 1,
    }
}
