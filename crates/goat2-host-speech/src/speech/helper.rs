//! Per-session supervisor for the packaged speech helper.
use super::{
    ActiveAccelerator, SpeechAcceleration, SpeechBackend, SpeechBackendError, SpeechService,
    SpeechSessionConfig,
};
use async_trait::async_trait;
use base64::Engine;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    sync::Mutex as AsyncMutex,
};

fn max_audio(rate: u32) -> usize {
    rate as usize * 2 * 60 * 5
}
const MAX_REPLY: u64 = 1024 * 1024;
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
type Slot = Arc<AsyncMutex<Option<Session>>>;

pub struct HelperSpeechBackend {
    service: Weak<SpeechService>,
    node: PathBuf,
    entry: PathBuf,
    run_as_node: bool,
    request_timeout: Duration,
    sessions: Mutex<HashMap<String, Slot>>,
    procs: Arc<HelperProcs>,
}

/// Every live engine process, reachable without the session's lock (a session stuck in a
/// request holds it), so shutdown can end them all.
#[derive(Default)]
struct HelperProcs {
    next: std::sync::atomic::AtomicU64,
    live: Mutex<HashMap<u64, HelperProc>>,
}

struct HelperProc {
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    /// The engine's pid, which leads its Unix process group; Windows ends the job instead.
    #[cfg(unix)]
    pid: Option<u32>,
    /// Records the engine's process group in host.json while it lives: on EOF the engine finishes
    /// its queued requests first, so a stuck one would keep it alive after a SIGKILLed host (A9).
    _group: Option<goat2_engine_api::owned_groups::OwnedGroup>,
}

impl HelperProc {
    /// Ends the engine and everything it started: the Windows job, or the Unix process group.
    /// Called with the registry lock held, while the owning [Session] (which reaps the leader
    /// only when it drops, after leaving the registry) keeps the group id ours.
    fn kill(&self) {
        self.tree.close();
        #[cfg(unix)]
        if let Some(pgid) = self.pid.and_then(|pid| libc::pid_t::try_from(pid).ok())
            && pgid > 1
        {
            // SAFETY: signals only the group led by our unreaped child (see above).
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
}

impl HelperProcs {
    fn register(self: &Arc<Self>, proc: HelperProc) -> Registration {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.live
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, proc);
        Registration {
            procs: self.clone(),
            id,
        }
    }

    fn kill_all(&self) -> usize {
        let live = self.live.lock().unwrap_or_else(|p| p.into_inner());
        for proc in live.values() {
            proc.kill();
        }
        live.len()
    }
}

/// A session's entry in [HelperProcs]. It is the first field of [Session], so it drops before the
/// child: the group is ended while its leader is still unreaped, then the child is killed and
/// reaped (kill_on_drop).
struct Registration {
    procs: Arc<HelperProcs>,
    id: u64,
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut live = self.procs.live.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(proc) = live.remove(&self.id) {
            proc.kill();
        }
    }
}

struct Session {
    _registration: Registration,
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    streaming: bool,
    audio: Vec<u8>,
}

fn failed(message: &str) -> SpeechBackendError {
    SpeechBackendError::Failed(message.to_owned())
}

impl HelperSpeechBackend {
    pub fn new(
        service: &Arc<SpeechService>,
        node: PathBuf,
        entry: PathBuf,
        run_as_node: bool,
    ) -> Self {
        Self {
            service: Arc::downgrade(service),
            node,
            entry,
            run_as_node,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            sessions: Mutex::new(HashMap::new()),
            procs: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    fn slot(&self, id: &str) -> Slot {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(id.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(None)))
            .clone()
    }

    fn remove_slot_if_same(&self, id: &str, slot: &Slot) {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if sessions
            .get(id)
            .is_some_and(|existing| Arc::ptr_eq(existing, slot))
        {
            sessions.remove(id);
        }
    }

    async fn start(
        &self,
        config: &SpeechSessionConfig,
        allow_streaming: bool,
    ) -> Result<Session, SpeechBackendError> {
        if !(8_000..=48_000).contains(&config.sample_rate_hz) {
            return Err(failed("Speech sample rate must be between 8 and 48 kHz."));
        }
        let service = self
            .service
            .upgrade()
            .ok_or_else(|| failed("Speech service stopped."))?;
        let settings = service.settings();
        let model = service
            .model(&settings.model_id)
            .ok_or_else(|| failed("No voice model is downloaded yet."))?;
        if !service.model_installed(&model) {
            return Err(failed("No voice model is downloaded yet."));
        }
        let path = std::fs::canonicalize(service.models().models_dir().join(&model.filename))
            .map_err(|_| failed("No voice model is downloaded yet."))?;
        let preference = if settings.acceleration == SpeechAcceleration::Cpu {
            "cpu"
        } else {
            "auto"
        };
        let attempt = self.load(&path, preference).await;
        let (mut session, supports_streaming) = match attempt {
            Ok(value) => value,
            Err(_) if preference == "auto" => self.load(&path, "cpu").await?,
            Err(error) => return Err(error),
        };
        session.streaming = allow_streaming && model.supports_streaming && supports_streaming;
        if session.streaming {
            let mut request = json!({"kind":"begin"});
            if let Some(language) = language(config) {
                request["language"] = json!(language);
            }
            session.request(request, self.request_timeout).await?;
        }
        Ok(session)
    }

    async fn load(
        &self,
        path: &std::path::Path,
        acceleration: &str,
    ) -> Result<(Session, bool), SpeechBackendError> {
        let mut command = std::process::Command::new(&self.node);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        command
            .arg(&self.entry)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        goat2_engine_api::process::scrub_host_runtime_env(&mut command);
        if self.run_as_node {
            command.env("ELECTRON_RUN_AS_NODE", "1");
        }
        let mut command = tokio::process::Command::from(command);
        // Its own process group (Unix) or job (Windows): ending the engine ends the native
        // transcriber processes it starts too.
        #[cfg(unix)]
        command.process_group(0);
        let (mut child, tree) =
            goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |command| {
                goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            })
            .map_err(|_| failed("Could not start speech engine."))?;
        let (group, not_recorded) = match goat2_engine_api::owned_groups::register_child(&child) {
            Ok(group) => (group, None),
            Err(e) => (None, Some(e)),
        };
        let registration = self.procs.register(HelperProc {
            tree,
            #[cfg(unix)]
            pid: child.id(),
            _group: group,
        });
        if let Some(e) = not_recorded {
            // Unrecorded, it would outlive a SIGKILLed host (A9): end its group now (dropping the
            // registration kills it; the child is reaped on drop).
            tracing::warn!(error = %e, "speech engine stopped: process group not recorded");
            drop(registration);
            return Err(failed("Could not start speech engine."));
        }
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| failed("Speech engine input unavailable."))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| failed("Speech engine output unavailable."))?;
        let mut session = Session {
            _registration: registration,
            _child: child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
            streaming: false,
            audio: Vec::new(),
        };
        let reply = session
            .request(
                json!({"kind":"load", "path":path, "acceleration":acceleration}),
                Duration::from_secs(15),
            )
            .await?;
        let streaming = reply
            .get("supportsStreaming")
            .and_then(Value::as_bool)
            .ok_or_else(|| failed("Invalid speech engine response."))?;
        Ok((session, streaming))
    }
}

fn language(config: &SpeechSessionConfig) -> Option<&str> {
    config
        .locale
        .as_deref()
        .and_then(|s| s.split('-').next())
        .filter(|s| !s.is_empty())
}

impl Session {
    async fn request(
        &mut self,
        mut request: Value,
        timeout: Duration,
    ) -> Result<Value, SpeechBackendError> {
        let id = self.next_id;
        self.next_id += 1;
        request["id"] = json!(id);
        let mut bytes =
            serde_json::to_vec(&request).map_err(|_| failed("Could not encode speech request."))?;
        bytes.push(b'\n');
        tokio::time::timeout(timeout, async {
            self.stdin
                .write_all(&bytes)
                .await
                .map_err(|_| failed("Speech engine input failed."))?;
            self.stdin
                .flush()
                .await
                .map_err(|_| failed("Speech engine input failed."))?;
            let mut line = Vec::new();
            let n = (&mut self.stdout)
                .take(MAX_REPLY + 1)
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| failed("Speech engine output failed."))?;
            if n == 0 || n as u64 > MAX_REPLY || line.last() != Some(&b'\n') {
                return Err(failed("Invalid speech engine response."));
            }
            let reply: Value = serde_json::from_slice(&line)
                .map_err(|_| failed("Invalid speech engine response."))?;
            if reply.get("id").and_then(Value::as_u64) != Some(id)
                || reply.get("ok").and_then(Value::as_bool) != Some(true)
            {
                return Err(failed("Speech engine request failed."));
            }
            Ok(reply)
        })
        .await
        .map_err(|_| failed("Speech engine timed out."))?
    }
}

#[async_trait]
impl SpeechBackend for HelperSpeechBackend {
    fn requires_installed_model(&self) -> bool {
        true
    }

    fn kill_all_sessions(&self) {
        let killed = self.procs.kill_all();
        if killed > 0 {
            tracing::warn!(
                killed,
                "ended speech engines that outlived the shutdown drain"
            );
        }
    }

    fn supports_direct_oneshot(&self) -> bool {
        true
    }

    async fn transcribe_oneshot(
        &self,
        config: &SpeechSessionConfig,
        pcm16: &[u8],
    ) -> Result<String, SpeechBackendError> {
        if pcm16.len() > max_audio(config.sample_rate_hz) {
            return Err(failed("Speech audio exceeds five minutes."));
        }
        let mut session = self.start(config, false).await?;
        let mut request = json!({"kind":"transcribe", "sampleRateHz":config.sample_rate_hz, "pcm16":base64::engine::general_purpose::STANDARD.encode(pcm16)});
        if let Some(language) = language(config) {
            request["language"] = json!(language);
        }
        let reply = session.request(request, self.request_timeout).await?;
        reply
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| failed("Invalid speech engine response."))
    }
    async fn transcribe_chunk(
        &self,
        id: &str,
        config: &SpeechSessionConfig,
        pcm16: &[u8],
        _accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        let slot = self.slot(id);
        let mut guard = slot.lock().await;
        // Take ownership out of the slot before any fallible/cancellable work so any error,
        // timeout, or future cancellation drops the Session (killing the wedged/desynced child
        // via `kill_on_drop(true)`) instead of retaining a broken process for subsequent requests.
        let mut session = match guard.take() {
            Some(session) => session,
            None => match self.start(config, true).await {
                Ok(session) => session,
                Err(err) => {
                    self.remove_slot_if_same(id, &slot);
                    return Err(err);
                }
            },
        };
        if !session.streaming {
            if session.audio.len().saturating_add(pcm16.len()) > max_audio(config.sample_rate_hz) {
                drop(session);
                self.remove_slot_if_same(id, &slot);
                return Err(failed("Speech audio exceeds five minutes."));
            }
            session.audio.extend_from_slice(pcm16);
            *guard = Some(session);
            return Ok(None);
        }
        let reply = match session
            .request(
                json!({"kind":"feed", "sampleRateHz":config.sample_rate_hz, "pcm16":base64::engine::general_purpose::STANDARD.encode(pcm16)}),
                self.request_timeout,
            )
            .await
        {
            Ok(reply) => reply,
            Err(err) => {
                drop(session);
                self.remove_slot_if_same(id, &slot);
                return Err(err);
            }
        };
        let preview = match reply.get("preview") {
            Some(Value::Null) => Ok(None),
            Some(preview) => {
                let Some(committed) = preview.get("committed").and_then(Value::as_str) else {
                    drop(session);
                    self.remove_slot_if_same(id, &slot);
                    return Err(failed("Invalid speech engine preview."));
                };
                let Some(tentative) = preview.get("tentative").and_then(Value::as_str) else {
                    drop(session);
                    self.remove_slot_if_same(id, &slot);
                    return Err(failed("Invalid speech engine preview."));
                };
                Ok(Some(format!("{committed}{tentative}").trim().to_owned()))
            }
            None => {
                drop(session);
                self.remove_slot_if_same(id, &slot);
                return Err(failed("Invalid speech engine preview."));
            }
        };
        *guard = Some(session);
        preview
    }

    async fn finish_session(
        &self,
        id: &str,
        config: &SpeechSessionConfig,
        _total_bytes: u64,
        _accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        let slot = self
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id)
            .unwrap_or_else(|| Arc::new(AsyncMutex::new(None)));
        let mut guard = slot.lock().await;
        let mut session = match guard.take() {
            Some(session) => session,
            None => self.start(config, true).await?,
        };
        let request = if session.streaming {
            json!({"kind":"finish"})
        } else {
            let mut request = json!({"kind":"transcribe", "sampleRateHz":config.sample_rate_hz, "pcm16":base64::engine::general_purpose::STANDARD.encode(&session.audio)});
            if let Some(language) = language(config) {
                request["language"] = json!(language);
            }
            request
        };
        let reply = session.request(request, self.request_timeout).await?;
        reply
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| failed("Invalid speech engine response."))
    }

    async fn cancel_session(&self, id: &str) {
        let slot = self
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        if let Some(slot) = slot {
            *slot.lock().await = None;
        }
    }
}
