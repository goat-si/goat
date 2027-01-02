//! Host side of the out-of-process Bekko embedder.
//!
//! [`HelperBekkoInferenceBackend`] implements [`BekkoInferenceBackend`] by driving a worker process
//! ([`super::embed_worker`], normally `goat2-host --memory-embed-worker`: the same binary, so installers
//! ship nothing new). The worker starts only when the model manager loads the model, serves every
//! embedding while it stays warm, and is stopped and reaped when the manager unloads it (idle, disable,
//! shutdown). All ONNX Runtime memory lives in the worker, so it returns to the OS when the worker exits.
//!
//! Every exchange is bounded: the worker must say hello within [`HelperConfig::startup_timeout`] before
//! any request deadline starts, and each request (its pipe write included, done on a writer thread) must
//! be answered by its deadline or the worker is killed. Failures surface as `Err`, which the callers
//! already turn into the Exact + FTS5 lanes. Repeated failures back off exponentially
//! ([`HelperBekkoInferenceBackend::can_retry_load`]) so a broken model or runtime never respawns in a loop.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError, mpsc};
use std::time::{Duration, Instant};

use goat2_memory::MemoryError;
use goat2_memory::semantic::BekkoInferenceBackend;

use super::embed_worker::{self, Hello, Request, Response};
use super::model_manager::BekkoModelManager;

/// `0`/`false`/`off`/`no` keeps the ONNX session inside the host process (the old behaviour).
pub const HELPER_ENV: &str = "GOAT2_MEMORY_EMBED_HELPER";
/// Optional override for the host-side idle auto-unload delay (seconds) before stopping the worker.
pub const IDLE_UNLOAD_ENV: &str = "GOAT2_MEMORY_EMBED_IDLE_SECS";
/// Idle time after the last embedding before the manager unloads the model, which stops the worker.
pub const HELPER_IDLE_UNLOAD: Duration = Duration::from_secs(60);
/// Sentinel error message emitted when a worker exits cleanly due to its RSS/age recycle ceiling
/// (never a crash or timeout).
pub(super) const RECYCLED_MESSAGE: &str = "embedding helper recycled cleanly";

/// Added to the host's nice value for the worker, so embedding never competes with agent turns.
#[cfg(unix)]
const WORKER_NICE: i32 = 10;

/// How to start a worker process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

static WORKER_COMMAND: OnceLock<WorkerCommand> = OnceLock::new();

/// Registers the worker command for this process (first call wins). Without one, memory keeps the
/// in-process ONNX backend; tests and tools that never register one are unchanged.
pub fn install_worker_command(command: WorkerCommand) -> bool {
    WORKER_COMMAND.set(command).is_ok()
}

/// Registers `<current exe> --memory-embed-worker`; `goat2-host` calls this before it serves.
pub fn install_self_exec_worker() -> bool {
    match std::env::current_exe() {
        Ok(program) => install_worker_command(WorkerCommand {
            program,
            args: vec![embed_worker::WORKER_FLAG.into()],
        }),
        Err(err) => {
            tracing::warn!(error = %err, "memory embedding helper unavailable: no current executable path");
            false
        }
    }
}

/// The registered worker command, if any.
pub fn installed_worker_command() -> Option<&'static WorkerCommand> {
    WORKER_COMMAND.get()
}

/// Whether [`HELPER_ENV`] allows the helper (anything but an explicit off value).
pub fn helper_allowed(value: Option<&str>) -> bool {
    !matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off" | "no")
    )
}

/// Resolves the host-side idle auto-unload delay from [`IDLE_UNLOAD_ENV`] or [`HELPER_IDLE_UNLOAD`].
pub fn helper_idle_unload_from_env(value: Option<&str>) -> Duration {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .map_or(HELPER_IDLE_UNLOAD, Duration::from_secs)
}

/// The model manager `MemoryService::open` uses: the helper backend with [`HELPER_IDLE_UNLOAD`]
/// (or [`IDLE_UNLOAD_ENV`]) when a worker command is registered and [`HELPER_ENV`] allows it,
/// otherwise the in-process ONNX backend.
pub fn host_model_manager(data_dir: PathBuf) -> Arc<BekkoModelManager> {
    let env = std::env::var(HELPER_ENV).ok();
    match installed_worker_command() {
        Some(command) if helper_allowed(env.as_deref()) => {
            let idle_env = std::env::var(IDLE_UNLOAD_ENV).ok();
            let idle_unload = helper_idle_unload_from_env(idle_env.as_deref());
            let mm = BekkoModelManager::with_idle_unload(data_dir, true, idle_unload);
            let mut config = HelperConfig::new(command.clone());
            config.worker_idle_exit = idle_unload.saturating_mul(2);
            mm.set_inference_backend(Arc::new(HelperBekkoInferenceBackend::new(config)));
            mm
        }
        _ => {
            let mm = BekkoModelManager::new(data_dir, true);
            if let Some(backend) = goat2_memory::semantic::default_onnx_backend() {
                mm.set_inference_backend(backend);
            }
            mm
        }
    }
}

/// Limits of one helper backend.
#[derive(Debug, Clone)]
pub struct HelperConfig {
    pub command: WorkerCommand,
    /// Extra environment for the worker (after the host runtime variables are removed).
    pub extra_env: Vec<(OsString, OsString)>,
    /// Time for a fresh worker to write its hello line.
    pub startup_timeout: Duration,
    /// Time for loading the model and tokenizer.
    pub load_timeout: Duration,
    /// Embedding deadline: this plus [`Self::per_text_timeout`] for each text.
    pub request_base_timeout: Duration,
    pub per_text_timeout: Duration,
    /// The worker's own idle exit, a safety net behind the manager's unload.
    pub worker_idle_exit: Duration,
    /// Time a worker gets to exit after its stdin closes before it is killed.
    pub unload_grace: Duration,
    /// Cooldown after the second consecutive failure; it doubles with each further one up to
    /// [`Self::retry_max`]. The first failure retries at once.
    pub retry_base: Duration,
    pub retry_max: Duration,
}

impl HelperConfig {
    pub fn new(command: WorkerCommand) -> Self {
        Self {
            command,
            extra_env: Vec::new(),
            startup_timeout: Duration::from_secs(10),
            load_timeout: Duration::from_secs(120),
            request_base_timeout: Duration::from_secs(2),
            // Only detects a hung worker: it runs one thread at low priority on possibly slow machines.
            per_text_timeout: Duration::from_secs(2),
            worker_idle_exit: HELPER_IDLE_UNLOAD * 2,
            unload_grace: Duration::from_millis(250),
            retry_base: Duration::from_secs(30),
            retry_max: Duration::from_secs(3600),
        }
    }

    fn embed_timeout(&self, texts: usize) -> Duration {
        let n = u32::try_from(texts).unwrap_or(u32::MAX);
        self.request_base_timeout
            .saturating_add(self.per_text_timeout.saturating_mul(n))
    }

    fn cooldown(&self, failures: u32) -> Duration {
        if failures <= 1 {
            return Duration::ZERO;
        }
        let doublings = (failures - 2).min(20);
        self.retry_base
            .saturating_mul(1u32 << doublings)
            .min(self.retry_max)
    }
}

enum Event {
    Hello(Hello),
    Response(Response),
    Closed,
}

enum Failure {
    /// The worker exited, closed its pipes or broke the protocol.
    Died(String),
    TimedOut(Duration),
    /// The caller's deadline (a search budget) passed first; the worker may still answer, and its
    /// hard deadline still applies.
    Abandoned,
    /// The worker is still working on requests a search gave up on; a search does not queue.
    Busy,
    /// The worker exited cleanly on its own recycle/idle threshold (not a crash or failure).
    Recycled,
}

impl Failure {
    fn message(&self) -> String {
        match self {
            Self::Died(why) => why.clone(),
            Self::TimedOut(after) => format!("embedding helper did not answer within {after:?}"),
            Self::Abandoned => {
                "embedding helper did not answer within the search budget".to_owned()
            }
            Self::Busy => "embedding helper is still busy with an earlier request".to_owned(),
            Self::Recycled => RECYCLED_MESSAGE.to_owned(),
        }
    }

    /// Whether the worker must be killed (it is gone, hung or out of protocol).
    fn is_fatal(&self) -> bool {
        matches!(self, Self::Died(_) | Self::TimedOut(_))
    }
}

struct Worker {
    child: Child,
    to_stdin: Option<mpsc::Sender<Vec<u8>>>,
    events: mpsc::Receiver<Event>,
    next_id: u64,
    /// Requests a caller stopped waiting for, oldest first, with their hard deadlines.
    abandoned: VecDeque<(u64, Instant)>,
    /// True once any response from this worker carried `recycling: true`.
    recycling_seen: bool,
}

/// A worker is always killed and reaped when dropped, however it is dropped.
impl Drop for Worker {
    fn drop(&mut self) {
        reap(&mut self.child);
    }
}

impl Worker {
    fn spawn(config: &HelperConfig) -> Result<Self, String> {
        let mut cmd = Command::new(&config.command.program);
        cmd.args(&config.command.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        cmd.env(
            embed_worker::IDLE_EXIT_ENV,
            config.worker_idle_exit.as_secs().max(1).to_string(),
        );
        // macOS malloc keeps the large blocks a process frees dirty in a cache, so they stay in its
        // footprint: about 270 MB that ONNX Runtime frees after loading the model, and each run's
        // tensors without the CPU arena. The worker turns that cache off; with the arena it is as
        // fast (load footprint 469 -> 201 MB; docs/design/devlog/2026-12-08-bekko-worker-perf-opt.md).
        #[cfg(target_os = "macos")]
        cmd.env("MallocLargeCache", "0");
        // Linux glibc spawns up to 8 * cores malloc arenas across ONNX Runtime threads, pinning
        // freed memory across arenas. Cap the worker to 2 arenas so `malloc_trim(0)` reclaims pages.
        #[cfg(target_os = "linux")]
        cmd.env("MALLOC_ARENA_MAX", "2");
        for (key, value) in &config.extra_env {
            cmd.env(key, value);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
            cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }
        // Pipes are created under the spawn lock so no other child spawned meanwhile inherits them.
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map_err(|err| format!("could not start the embedding helper: {err}"))?;
        // Before the load request, so the inference threads start with it.
        #[cfg(unix)]
        if let Err(err) = goat2_engine_api::process::lower_spawned_priority(child.id(), WORKER_NICE)
        {
            tracing::warn!(error = %err, "could not lower the embedding helper's priority");
        }
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            reap(&mut child);
            return Err("embedding helper started without pipes".to_owned());
        };
        let (to_stdin, stdin_rx) = mpsc::channel::<Vec<u8>>();
        let writer = std::thread::Builder::new()
            .name("bekko-helper-stdin".to_owned())
            .spawn(move || {
                let mut stdin = stdin;
                for line in stdin_rx {
                    if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                        return;
                    }
                }
            });
        let (events_tx, events) = mpsc::channel::<Event>();
        let reader = writer.and_then(|_| {
            std::thread::Builder::new()
                .name("bekko-helper-stdout".to_owned())
                .spawn(move || read_events(BufReader::new(stdout), &events_tx))
        });
        if let Err(err) = reader {
            reap(&mut child);
            return Err(format!(
                "could not start the embedding helper threads: {err}"
            ));
        }
        Ok(Self {
            child,
            to_stdin: Some(to_stdin),
            events,
            next_id: 1,
            abandoned: VecDeque::new(),
            recycling_seen: false,
        })
    }

    fn wait_hello(&self, timeout: Duration) -> Result<(), Failure> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.recv_until(deadline, timeout)? {
                Event::Hello(hello)
                    if hello.hello == embed_worker::HELLO_NAME
                        && hello.protocol == embed_worker::PROTOCOL_VERSION =>
                {
                    return Ok(());
                }
                Event::Hello(hello) => {
                    return Err(Failure::Died(format!(
                        "embedding helper speaks protocol {} of {:?}, expected {}",
                        hello.protocol,
                        hello.hello,
                        embed_worker::PROTOCOL_VERSION
                    )));
                }
                Event::Response(_) => {}
                Event::Closed => {
                    return Err(Failure::Died(
                        "embedding helper exited before it was ready".to_owned(),
                    ));
                }
            }
        }
    }

    /// Drains all buffered responses, settling abandoned requests and latching `recycling_seen`.
    /// Returns `true` if stdout/event stream has closed.
    fn drain_events(&mut self) -> bool {
        loop {
            match self.events.try_recv() {
                Ok(Event::Response(response)) => {
                    self.settle(response.id);
                    if response.recycling {
                        self.recycling_seen = true;
                    }
                }
                Ok(Event::Hello(_)) => {}
                Ok(Event::Closed) | Err(mpsc::TryRecvError::Disconnected) => return true,
                Err(mpsc::TryRecvError::Empty) => return false,
            }
        }
    }

    /// Waits up to `timeout` for the stdout reader thread to flush buffered responses and emit
    /// `Event::Closed` after the child process has already exited.
    fn drain_events_until_closed(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(remaining) {
                Ok(Event::Response(response)) => {
                    self.settle(response.id);
                    if response.recycling {
                        self.recycling_seen = true;
                    }
                }
                Ok(Event::Hello(_)) => {}
                Ok(Event::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => return true,
                Err(mpsc::RecvTimeoutError::Timeout) => return false,
            }
        }
    }

    /// True when the worker exited cleanly (either signalled `recycling: true` or exited with
    /// status 0) and left no unanswered abandoned requests.
    fn is_clean_exit(&mut self) -> bool {
        if self.recycling_seen {
            return true;
        }
        if !self.abandoned.is_empty() {
            return false;
        }
        // Stdout EOF arrives before the kernel finishes tearing down a 300-500 MiB ONNX address
        // space and marks the process waitable. Wait up to 250ms before classifying as a crash.
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                _ => return false,
            }
        }
    }

    /// Formats the child's exit code or Unix signal when available for failure diagnostics.
    fn exit_status_detail(&mut self) -> String {
        match self.child.try_wait() {
            Ok(Some(status)) => describe_exit_status(status),
            Ok(None) => "still exiting".to_owned(),
            Err(err) => format!("wait error: {err}"),
        }
    }

    /// Takes the responses already in, then fails if the worker closed/recycled or an abandoned
    /// request outlived its hard deadline.
    fn settle_ready(&mut self) -> Result<(), Failure> {
        let closed = self.drain_events();
        if closed {
            return if self.is_clean_exit() {
                Err(Failure::Recycled)
            } else {
                let detail = self.exit_status_detail();
                Err(Failure::Died(format!("embedding helper exited ({detail})")))
            };
        }
        if self.recycling_seen {
            return Err(Failure::Recycled);
        }
        match self.abandoned.front() {
            Some((_, hard)) if Instant::now() >= *hard => Err(Failure::Died(
                "embedding helper never answered a request a search gave up on".to_owned(),
            )),
            _ => Ok(()),
        }
    }

    /// Responses come in request order: one for `id` settles every abandoned request up to it.
    fn settle(&mut self, id: u64) {
        while self.abandoned.front().is_some_and(|(a, _)| *a <= id) {
            self.abandoned.pop_front();
        }
    }

    /// Sends one request and waits for its response until `timeout` (then the worker counts as hung)
    /// or the caller's `soft` deadline (then the request is abandoned and the worker kept). The
    /// deadlines cover the pipe write as well, because the write happens on the writer thread.
    fn request(
        &mut self,
        make: impl FnOnce(u64) -> Request,
        timeout: Duration,
        soft: Option<Instant>,
    ) -> Result<Response, Failure> {
        self.settle_ready()?;
        if soft.is_some() && !self.abandoned.is_empty() {
            return Err(Failure::Busy);
        }
        let hard = Instant::now() + timeout;
        let id = self.next_id;
        self.next_id += 1;
        let mut line = serde_json::to_vec(&make(id))
            .map_err(|err| Failure::Died(format!("could not encode embedding request: {err}")))?;
        line.push(b'\n');
        let sent = self
            .to_stdin
            .as_ref()
            .is_some_and(|tx| tx.send(line).is_ok());
        if !sent {
            return Err(Failure::Died("embedding helper stdin is closed".to_owned()));
        }
        loop {
            let kill_at = self
                .abandoned
                .front()
                .map_or(hard, |(_, earlier)| (*earlier).min(hard));
            let give_up = soft.map_or(kill_at, |soft| soft.min(kill_at));
            let remaining = give_up.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(remaining) {
                Ok(Event::Response(response)) => {
                    self.settle(response.id);
                    if response.recycling {
                        self.recycling_seen = true;
                    }
                    if response.id == id {
                        return Ok(response);
                    }
                    // An earlier abandoned request triggered a clean worker recycle: the worker
                    // will exit before reading `id`, so surface clean recycle immediately.
                    if self.recycling_seen {
                        return Err(Failure::Recycled);
                    }
                }
                Ok(Event::Hello(_)) => {}
                Ok(Event::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if self.is_clean_exit() {
                        return Err(Failure::Recycled);
                    }
                    let detail = self.exit_status_detail();
                    return Err(Failure::Died(format!(
                        "embedding helper exited during a request ({detail})"
                    )));
                }
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= kill_at => {
                    return Err(Failure::TimedOut(timeout));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.abandoned.push_back((id, hard));
                    return Err(Failure::Abandoned);
                }
            }
        }
    }

    fn recv_until(&self, deadline: Instant, timeout: Duration) -> Result<Event, Failure> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match self.events.recv_timeout(remaining) {
            Ok(event) => Ok(event),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(Failure::TimedOut(timeout)),
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(Event::Closed),
        }
    }

    fn has_exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Closes stdin (the worker exits on end of input), waits up to `grace`, then kills (on drop);
    /// always reaps.
    fn stop(mut self, grace: Duration) {
        drop(self.to_stdin.take());
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Kills and reaps now.
    fn kill(self) {
        drop(self);
    }

    /// [`Self::stop`] on its own thread, so an async caller (the idle reaper) never sleeps; when the
    /// thread cannot start, the dropped closure still kills and reaps the worker.
    fn stop_in_background(self, grace: Duration) {
        let _ = std::thread::Builder::new()
            .name("bekko-helper-stop".to_owned())
            .spawn(move || self.stop(grace));
    }
}

fn describe_exit_status(status: std::process::ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("code={code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(sig) = status.signal() {
            return format!("signal={sig}");
        }
    }
    status.to_string()
}

fn reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Forwards hello and response lines; anything else a library prints to stdout is skipped.
fn read_events(mut stdout: impl std::io::BufRead, events: &mpsc::Sender<Event>) {
    loop {
        let event = match embed_worker::read_bounded_line(&mut stdout) {
            Ok(Some(line)) => {
                if let Ok(response) = serde_json::from_slice::<Response>(&line) {
                    Event::Response(response)
                } else if let Ok(hello) = serde_json::from_slice::<Hello>(&line) {
                    Event::Hello(hello)
                } else {
                    continue;
                }
            }
            Ok(None) | Err(_) => Event::Closed,
        };
        let closed = matches!(event, Event::Closed);
        if events.send(event).is_err() || closed {
            return;
        }
    }
}

#[derive(Default)]
struct State {
    worker: Option<Worker>,
    loaded: bool,
    failures: u32,
    retry_at: Option<Instant>,
    spawns: u64,
}

/// [`BekkoInferenceBackend`] whose ONNX session runs in a worker process (module docs).
pub struct HelperBekkoInferenceBackend {
    config: HelperConfig,
    state: Mutex<State>,
}

impl HelperBekkoInferenceBackend {
    pub fn new(config: HelperConfig) -> Self {
        Self {
            config,
            state: Mutex::new(State::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Process id of the running worker, if one runs.
    pub fn worker_pid(&self) -> Option<u32> {
        self.lock().worker.as_ref().map(|w| w.child.id())
    }

    /// How many workers this backend has started.
    pub fn spawn_count(&self) -> u64 {
        self.lock().spawns
    }

    /// Consecutive failures since the last successful embedding.
    pub fn consecutive_failures(&self) -> u32 {
        self.lock().failures
    }

    fn record_failure(&self, st: &mut State, what: &str, why: &str) {
        st.loaded = false;
        st.failures = st.failures.saturating_add(1);
        let cooldown = self.config.cooldown(st.failures);
        st.retry_at = (!cooldown.is_zero()).then(|| Instant::now() + cooldown);
        tracing::warn!(
            what,
            error = why,
            failures = st.failures,
            cooldown_secs = cooldown.as_secs(),
            "memory embedding helper failed; recall uses Exact+FTS5 until it recovers"
        );
    }

    /// Kills the worker without telling the backend, as a crash would (tests only).
    #[cfg(test)]
    pub(crate) fn kill_worker_for_test(&self) {
        if let Some(worker) = self.lock().worker.as_mut() {
            reap(&mut worker.child);
        }
    }
}

fn unavailable(message: impl Into<String>) -> MemoryError {
    MemoryError::IndexUnavailable(message.into())
}

impl BekkoInferenceBackend for HelperBekkoInferenceBackend {
    fn execution_provider(&self) -> Option<&str> {
        Some("CPU")
    }

    fn load(&self, model_path: &Path, tokenizer_path: &Path) -> Result<u64, MemoryError> {
        let mut st = self.lock();
        if let Some(at) = st.retry_at
            && Instant::now() < at
        {
            return Err(unavailable(format!(
                "embedding helper is cooling down after {} failures; using Exact+FTS5 fallback",
                st.failures
            )));
        }
        st.loaded = false;
        if let Some(old) = st.worker.take() {
            old.stop(self.config.unload_grace);
        }
        let mut worker = match Worker::spawn(&self.config) {
            Ok(worker) => worker,
            Err(why) => {
                self.record_failure(&mut st, "spawn", &why);
                return Err(unavailable(why));
            }
        };
        st.spawns += 1;
        // The worker proves it started before any request deadline is armed.
        if let Err(failure) = worker.wait_hello(self.config.startup_timeout) {
            worker.kill();
            let why = failure.message();
            self.record_failure(&mut st, "start", &why);
            return Err(unavailable(why));
        }
        // Re-apply nice after Hello (post-exec, before Load spawns ONNX Runtime threads) so
        // Linux per-thread priority is guaranteed on the worker's main thread and inference pool.
        #[cfg(unix)]
        if let Err(err) =
            goat2_engine_api::process::lower_spawned_priority(worker.child.id(), WORKER_NICE)
        {
            tracing::warn!(error = %err, "could not lower the embedding helper's priority after hello");
        }
        let model = model_path.to_path_buf();
        let tokenizer = tokenizer_path.to_path_buf();
        let response = worker.request(
            |id| Request::Load {
                id,
                model,
                tokenizer,
            },
            self.config.load_timeout,
            None,
        );
        match response {
            Ok(response) if response.ok => {
                st.worker = Some(worker);
                st.loaded = true;
                Ok(response.ram_bytes.unwrap_or(0))
            }
            Ok(response) => {
                worker.stop(self.config.unload_grace);
                let why = response
                    .error
                    .unwrap_or_else(|| "embedding helper could not load the model".to_owned());
                self.record_failure(&mut st, "load", &why);
                Err(unavailable(why))
            }
            Err(Failure::Recycled) => {
                worker.stop(self.config.unload_grace);
                Err(unavailable(Failure::Recycled.message()))
            }
            Err(failure) => {
                worker.kill();
                let why = failure.message();
                self.record_failure(&mut st, "load", &why);
                Err(unavailable(why))
            }
        }
    }

    fn unload(&self) {
        let worker = {
            let mut st = self.lock();
            st.loaded = false;
            st.worker.take()
        };
        if let Some(worker) = worker {
            worker.stop_in_background(self.config.unload_grace);
        }
    }

    fn is_loaded(&self) -> bool {
        let mut st = self.lock();
        if !st.loaded {
            return false;
        }
        enum Check {
            Alive,
            CleanExit,
            Failed(String),
        }
        let check = match st.worker.as_mut() {
            None => Check::Failed("embedding helper is not running".to_owned()),
            Some(worker) => {
                // Always drain buffered responses first so abandoned requests settle and
                // `recycling_seen` latches before checking process exit.
                let closed = worker.drain_events();
                if closed || worker.recycling_seen || worker.has_exited() {
                    if !closed {
                        // The process may exit before the stdout reader thread drains the OS pipe;
                        // wait briefly so final responses settle and `recycling_seen` latches.
                        let _ = worker.drain_events_until_closed(Duration::from_millis(50));
                    }
                    if worker.is_clean_exit() {
                        Check::CleanExit
                    } else {
                        let detail = worker.exit_status_detail();
                        Check::Failed(format!("embedding helper exited unexpectedly ({detail})"))
                    }
                } else {
                    match worker.settle_ready() {
                        Ok(()) => Check::Alive,
                        Err(Failure::Recycled) => Check::CleanExit,
                        Err(err) => Check::Failed(err.message()),
                    }
                }
            }
        };
        match check {
            Check::Alive => true,
            Check::CleanExit => {
                st.loaded = false;
                if let Some(worker) = st.worker.take() {
                    worker.stop_in_background(self.config.unload_grace);
                }
                false
            }
            Check::Failed(why) => {
                if let Some(worker) = st.worker.take() {
                    worker.kill();
                }
                self.record_failure(&mut st, "exit", &why);
                false
            }
        }
    }

    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        let mut st = self.lock();
        let timeout = self.config.embed_timeout(texts.len());
        let loaded = st.loaded;
        // A search passes its budget (goat2_memory::semantic::with_embed_deadline).
        let soft = goat2_memory::semantic::embed_deadline();
        let result = match st.worker.as_mut() {
            Some(worker) if loaded => {
                let texts = texts.to_vec();
                worker.request(|id| Request::Embed { id, texts }, timeout, soft)
            }
            _ => return Err(unavailable("embedding helper is not running")),
        };
        match result {
            Ok(response) if response.ok => {
                st.failures = 0;
                st.retry_at = None;
                if response.recycling {
                    st.loaded = false;
                    if let Some(worker) = st.worker.take() {
                        worker.stop_in_background(self.config.unload_grace);
                    }
                }
                Ok(response.vectors.unwrap_or_default())
            }
            // The worker is alive and refused this batch (say, a tokenizer error): not a crash.
            Ok(response) => {
                if response.recycling {
                    st.loaded = false;
                    if let Some(worker) = st.worker.take() {
                        worker.stop_in_background(self.config.unload_grace);
                    }
                }
                Err(unavailable(response.error.unwrap_or_else(|| {
                    "embedding helper refused the batch".to_owned()
                })))
            }
            Err(Failure::Recycled) => {
                st.loaded = false;
                if let Some(worker) = st.worker.take() {
                    worker.stop_in_background(self.config.unload_grace);
                }
                Err(unavailable(Failure::Recycled.message()))
            }
            Err(failure) if !failure.is_fatal() => Err(unavailable(failure.message())),
            Err(failure) => {
                if let Some(worker) = st.worker.take() {
                    worker.kill();
                }
                let why = failure.message();
                self.record_failure(&mut st, "embed", &why);
                Err(unavailable(why))
            }
        }
    }

    fn can_retry_load(&self) -> bool {
        let st = match self.state.try_lock() {
            Ok(st) => st,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return false,
        };
        !st.loaded && st.retry_at.is_none_or(|at| Instant::now() >= at)
    }
}

impl Drop for HelperBekkoInferenceBackend {
    fn drop(&mut self) {
        let st = self.state.get_mut().unwrap_or_else(|p| p.into_inner());
        if let Some(worker) = st.worker.take() {
            worker.kill();
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod rearm_tests {
    use super::*;

    #[test]
    fn can_retry_load_allows_rearm_with_zero_failures() {
        let backend = HelperBekkoInferenceBackend::new(HelperConfig::new(WorkerCommand {
            program: PathBuf::from("unused"),
            args: Vec::new(),
        }));
        assert_eq!(backend.consecutive_failures(), 0);
        assert!(backend.can_retry_load());
    }
}
