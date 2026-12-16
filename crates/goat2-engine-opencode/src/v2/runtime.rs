//! Server startup and the single OpenCode 2 event stream.
//!
//! Port of `apps/engine-helper/src/engines/opencode2/runtime.ts`: `launchOwned` (:63-176) through the
//! shared launcher [crate::runtime::server::launch_owned_until], and `startOpenCode2Runtime`
//! (:178-396). One server per runtime: an owned `opencode serve` on loopback (a fresh
//! `OPENCODE_PASSWORD`, an inherited `OPENCODE_SERVER_PASSWORD` removed, `OPENCODE_CONFIG_CONTENT`
//! only when skill folders are added, the announcement must name the exact loopback port) or a
//! configured external one GOAT never starts or stops. Startup is bounded (15 s by default) and
//! every failure, timeout or cancellation awaits [Server::close] before it returns. The server's
//! own `GET /api/info` version must classify as 2.x and equal the text it reported; then exactly one
//! `GET /api/event` subscription must answer `200 text/event-stream` before the runtime exists.
//!
//! The stream is drained continuously ([crate::runtime::sse::SseStream::pump]) and fails after 45 s
//! without bytes (keep-alives count). A new subscription is legal only after the preceding stream
//! failed, never while one is open and never after the consumer stopped it. The server's own exit is
//! reported once through [Failure]; [Closer] closes from any task.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use goat2_engine_api::agent_memory_limit::MemoryLimit;
use serde_json::Value;
use tokio::{sync::watch, task::JoinHandle, time::Instant};

use crate::{
    runtime::{
        http::{Http, Request},
        server::{self, ExternalHandle, OwnedLaunch, SharedServer},
        sse::{PumpedEvents, SseEvent},
    },
    seam::ExternalServer,
};

use super::{config_content, sdk_call};

/// The default startup bound (`startupTimeoutMs ?? 15_000`).
pub(super) const STARTUP: Duration = Duration::from_secs(15);
/// The stream's silence bound (runtime.ts:322-326).
pub(super) const SILENCE: Duration = Duration::from_secs(45);

/// Every startup failure but the server's own exit (runtime.ts:392-394).
pub(super) const START_FAILED: &str =
    "OpenCode 2 runtime could not start or verify its event subscription";
/// The owned server exited on its own (runtime.ts:209).
pub(super) const EXITED: &str = "OpenCode 2 server exited unexpectedly";
pub(super) const CLOSED: &str = "OpenCode 2 runtime is closed";
pub(super) const ACTIVE: &str = "OpenCode 2 event stream is already active or closing";
pub(super) const STOPPED: &str = "OpenCode 2 event stream was stopped by its consumer";
pub(super) const NOT_ACCEPTED: &str = "OpenCode 2 event subscription could not be accepted";
pub(super) const STREAM_FAILED: &str = "OpenCode 2 event stream failed";
pub(super) const STREAM_ENDED: &str = "OpenCode 2 event stream ended unexpectedly";
/// Rust only: [Runtime::next] after the stream ended without a reconnect.
pub(super) const NOT_ACTIVE: &str = "OpenCode 2 event stream is not active";

/// What one runtime starts.
pub(super) struct Options {
    pub cwd: PathBuf,
    pub launch: Option<crate::select::Cli>,
    pub external: Option<ExternalServer>,
    pub skill_dirs: Vec<String>,
    /// A session's server joins the session's memory scope; probes and text generation do not.
    pub session: bool,
}

/// The core version selector's answer: (is 2.x, the version text it recognized).
pub(super) type Classify = fn(&str) -> Option<(bool, String)>;

/// [crate::select::classify_cli] as a [Classify] (the helper's `classifyOpenCodeCliVersion`).
pub(super) fn classify(version: &str) -> Option<(bool, String)> {
    crate::select::classify_cli(version).map(|found| {
        (
            found.generation == crate::select::Generation::V2,
            found.version,
        )
    })
}

/// A cancellation token: `true` cancels; a dropped sender never does.
pub(super) type Cancel = watch::Receiver<bool>;

/// Resolves once `cancel` turns true (never without a token).
pub(super) async fn cancelled(cancel: Option<Cancel>) {
    if let Some(mut cancel) = cancel
        && cancel.wait_for(|stop| *stop).await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

/// What a [Launcher] is asked to start. `Debug` never prints the password.
#[cfg(test)]
pub(super) struct LaunchRequest {
    pub cwd: PathBuf,
    pub launch: Option<goat2_engine_api::LaunchSpec>,
    pub password: String,
}

#[cfg(test)]
impl std::fmt::Debug for LaunchRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchRequest")
            .field("launch", &self.launch)
            .finish_non_exhaustive()
    }
}

/// The helper's fake-module seam (`OpenCode2FakeModule.startFakeServer`, runtime.ts:21-31): start a
/// server instead of `opencode serve` (tests only). Startup awaits its answer, then applies the
/// startup bound: a server that arrives after the deadline or a cancel is closed before startup
/// returns.
#[cfg(test)]
pub(super) type Launcher = Arc<
    dyn Fn(
            LaunchRequest,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<SharedServer, String>> + Send>,
        > + Send
        + Sync,
>;

/// How one startup is bounded.
pub(super) struct Startup {
    pub timeout: Duration,
    pub cancel: Option<Cancel>,
    /// Test seam; None starts `opencode serve`.
    #[cfg(test)]
    pub launcher: Option<Launcher>,
}

impl Default for Startup {
    fn default() -> Self {
        Self {
            timeout: STARTUP,
            cancel: None,
            #[cfg(test)]
            launcher: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Life {
    Running,
    /// The owned server exited on its own.
    Exited,
    Closed,
}

/// The server's lifetime, shared by the runtime, its [Closer]s and the exit watcher.
struct Inner {
    server: SharedServer,
    life: Arc<watch::Sender<Life>>,
    closed: AtomicBool,
    closing: tokio::sync::Mutex<bool>,
    watcher: std::sync::Mutex<Option<JoinHandle<()>>>,
}

impl Inner {
    fn life(&self) -> Life {
        *self.life.borrow()
    }

    fn stop_watcher(&self) {
        if let Some(task) = self
            .watcher
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
    }

    /// runtime.ts:213-221: one close for every caller; later callers wait for the first.
    async fn close(&self) {
        let mut done = self.closing.lock().await;
        if *done {
            return;
        }
        self.closed.store(true, Ordering::SeqCst);
        self.life.send_if_modified(|life| {
            let running = *life == Life::Running;
            if running {
                *life = Life::Closed;
            }
            running
        });
        self.stop_watcher();
        self.server.close().await;
        *done = true;
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop_watcher();
    }
}

/// The runtime's failure channel (runtime.ts:40-41 `failure`): the server's own exit, or nothing
/// once the runtime closed.
#[derive(Clone)]
pub(super) struct Failure(watch::Receiver<Life>);

impl Failure {
    /// Resolves with [EXITED] on the server's own exit, or None on close.
    pub(super) async fn wait(&self) -> Option<&'static str> {
        let mut life = self.0.clone();
        match life.wait_for(|life| *life != Life::Running).await {
            Ok(life) => (*life == Life::Exited).then_some(EXITED),
            Err(_) => None,
        }
    }
}

/// Closes the runtime from any task (runtime.ts `close`): pending reads and reconnects end.
#[derive(Clone)]
pub(super) struct Closer(Arc<Inner>);

impl Closer {
    pub(super) async fn close(&self) {
        self.0.close().await;
    }
}

/// One started runtime.
pub(super) struct Runtime {
    pub server: SharedServer,
    pub http: Http,
    pub version: String,
    inner: Arc<Inner>,
    #[cfg_attr(not(test), allow(dead_code))]
    startup_timeout: Duration,
    stream: Option<PumpedEvents>,
    /// A stream was opened at least once.
    opened: bool,
    /// The last stream failed (not stopped by its consumer), so a new one may open.
    reconnect_allowed: bool,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("version", &self.version)
            .field("external", &self.server.is_external())
            .field("streaming", &self.stream.is_some())
            .finish_non_exhaustive()
    }
}

/// [connect_with] with the default 15-second bound.
pub(super) async fn connect(options: Options, classify: Classify) -> Result<Runtime, String> {
    connect_with(options, classify, Startup::default()).await
}

/// Start (or connect to) the server, verify its version and accept the event subscription, all
/// within `startup.timeout` (runtime.ts:178-396). Errors are [EXITED] or [START_FAILED]; the
/// server is closed before either returns.
pub(super) async fn connect_with(
    options: Options,
    classify: Classify,
    startup: Startup,
) -> Result<Runtime, String> {
    let deadline = Instant::now() + startup.timeout;
    let stop = {
        let cancel = startup.cancel.clone();
        move || {
            let cancel = cancel.clone();
            async move {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => {}
                    _ = cancelled(cancel) => {}
                }
            }
        }
    };
    let server: SharedServer = match options.external {
        Some(external) => {
            let url = external.url.trim().to_owned();
            if Http::new(&url, None).is_err() {
                return Err(START_FAILED.into());
            }
            Arc::new(ExternalHandle::new(url, external.password))
        }
        None => {
            #[cfg(test)]
            let launched = match &startup.launcher {
                Some(launcher) => Some(
                    launcher(LaunchRequest {
                        cwd: options.cwd.clone(),
                        launch: options.launch.as_ref().map(|cli| cli.spec.clone()),
                        password: server::random_password(),
                    })
                    .await
                    .map_err(|_| START_FAILED.to_owned())?,
                ),
                None => None,
            };
            #[cfg(not(test))]
            let launched: Option<SharedServer> = None;
            match launched {
                Some(server) => server,
                None => {
                    let launch = owned_launch(&options, deadline);
                    let server =
                        server::launch_owned_until(launch, stop())
                            .await
                            .map_err(|error| match error {
                                server::LaunchError::Node(cause) => {
                                    format!("{START_FAILED}\n{cause}")
                                }
                                _ => START_FAILED.to_owned(),
                            })?;
                    Arc::new(server)
                }
            }
        }
    };
    match attach(&server, classify, stop()).await {
        Ok((http, version, stream)) => {
            Ok(Runtime::new(server, http, version, stream, startup.timeout))
        }
        Err(error) => {
            server.close().await;
            Err(error.into())
        }
    }
}

/// runtime.ts:70-83: the owned server's environment.
fn owned_launch(options: &Options, deadline: Instant) -> OwnedLaunch {
    let mut env_set = Vec::new();
    if options.skill_dirs.iter().any(|dir| !dir.trim().is_empty()) {
        let base = options
            .launch
            .as_ref()
            .and_then(|launch| launch.spec.env.get("OPENCODE_CONFIG_CONTENT"))
            .cloned()
            .or_else(|| std::env::var("OPENCODE_CONFIG_CONTENT").ok())
            .unwrap_or_else(|| "{}".into());
        env_set.push((
            "OPENCODE_CONFIG_CONTENT".to_owned(),
            config_content::resolve(&base, &options.skill_dirs),
        ));
    }
    OwnedLaunch {
        cwd: options.cwd.clone(),
        launch: options.launch.clone(),
        env_remove: vec!["OPENCODE_SERVER_PASSWORD".into()],
        env_set,
        password: None,
        password_env: "OPENCODE_PASSWORD",
        strict_announcement: true,
        startup_timeout: deadline.saturating_duration_since(Instant::now()),
        memory_limit: if options.session {
            MemoryLimit::Own
        } else {
            MemoryLimit::None
        },
    }
}

/// runtime.ts:247-389: verify the version and accept the first subscription, racing the server's
/// exit (which wins) and the startup bound.
async fn attach(
    server: &SharedServer,
    classify: Classify,
    stop: impl std::future::Future<Output = ()>,
) -> Result<(Http, String, PumpedEvents), &'static str> {
    let work = async {
        let http = Http::new(server.url(), Some(server.password())).map_err(|_| START_FAILED)?;
        let info = sdk_call::call(&http, Request::get("/api/info"), sdk_call::INFO)
            .await
            .map_err(|_| START_FAILED)?;
        let version = info
            .get("version")
            .and_then(Value::as_str)
            .ok_or(START_FAILED)?;
        if !classify(version).is_some_and(|(is_v2, found)| is_v2 && found == version) {
            return Err(START_FAILED);
        }
        let stream = http
            .sse_strict(Request::get("/api/event"))
            .await
            .map_err(|_| START_FAILED)?;
        Ok((http, version.to_owned(), stream.pump(Some(SILENCE))))
    };
    tokio::select! {
        biased;
        _ = server.exited() => Err(EXITED),
        _ = stop => Err(START_FAILED),
        result = work => result,
    }
}

impl Runtime {
    fn new(
        server: SharedServer,
        http: Http,
        version: String,
        stream: PumpedEvents,
        startup_timeout: Duration,
    ) -> Self {
        let (life, _) = watch::channel(Life::Running);
        let life = Arc::new(life);
        let watcher = {
            let server = server.clone();
            let life = life.clone();
            tokio::spawn(async move {
                server.exited().await;
                life.send_if_modified(|state| {
                    let running = *state == Life::Running;
                    if running {
                        *state = Life::Exited;
                    }
                    running
                });
            })
        };
        let inner = Arc::new(Inner {
            server: server.clone(),
            life,
            closed: AtomicBool::new(false),
            closing: tokio::sync::Mutex::new(false),
            watcher: std::sync::Mutex::new(Some(watcher)),
        });
        Self {
            server,
            http,
            version,
            inner,
            startup_timeout,
            stream: Some(stream),
            opened: true,
            reconnect_allowed: false,
        }
    }

    /// Credentials to scrub from host output: the password and its Basic token.
    pub(super) fn redaction_secrets(&self) -> Vec<String> {
        self.server.redaction_secrets()
    }

    /// The owned server's process group; None for an external server.
    pub(super) fn process_group_id(&self) -> Option<i32> {
        self.server.process_group_id()
    }

    /// The failure channel.
    pub(super) fn failure(&self) -> Failure {
        Failure(self.inner.life.subscribe())
    }

    /// A handle that closes this runtime from another task.
    pub(super) fn closer(&self) -> Closer {
        Closer(self.inner.clone())
    }

    /// Whether a stream is open.
    #[cfg(test)]
    pub(super) fn streaming(&self) -> bool {
        self.stream.is_some()
    }

    /// runtime.ts:284-293 `fetchServer`: an authenticated request to the server (redirects are
    /// refused), whatever its status.
    #[cfg(test)]
    pub(super) async fn fetch_server(
        &self,
        request: Request,
    ) -> Result<crate::runtime::http::Reply, crate::runtime::http::HttpError> {
        self.http.send(request).await
    }

    fn end_stream(&mut self, recoverable: bool) {
        self.stream = None;
        self.reconnect_allowed = recoverable;
    }

    /// The consumer stops reading (runtime.ts:383-385): the stream closes and no replacement may
    /// open afterwards.
    #[cfg(test)]
    pub(super) fn stop_events(&mut self) {
        if self.stream.take().is_some() {
            self.reconnect_allowed = false;
        }
    }

    /// The next event and its JSON (runtime.ts:343-356 plus the SDK's SSE parser: data that is not
    /// JSON fails the stream, an event without data is skipped). Errors: [EXITED] after the
    /// server's own exit, [STREAM_FAILED] (including 45 s of silence), [STREAM_ENDED], [CLOSED].
    pub(super) async fn next_parsed(&mut self) -> Result<(SseEvent, Value), String> {
        loop {
            if self.inner.life() == Life::Exited {
                self.end_stream(true);
                return Err(EXITED.into());
            }
            if self.inner.closed.load(Ordering::SeqCst) {
                self.stream = None;
                return Err(CLOSED.into());
            }
            let Some(stream) = self.stream.as_mut() else {
                return Err(NOT_ACTIVE.into());
            };
            let mut life = self.inner.life.subscribe();
            let next = tokio::select! {
                biased;
                _ = life.wait_for(|life| *life != Life::Running) => None,
                next = stream.next() => Some(next),
            };
            let Some(next) = next else {
                continue;
            };
            let failed = match next {
                Some(Ok(event)) => {
                    if self.inner.life() == Life::Exited {
                        continue;
                    }
                    if event.data.is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<Value>(&event.data) {
                        Ok(value) => return Ok((event, value)),
                        Err(_) => STREAM_FAILED,
                    }
                }
                Some(Err(_)) => STREAM_FAILED,
                None => STREAM_ENDED,
            };
            self.end_stream(true);
            if self.inner.life() == Life::Exited {
                return Err(EXITED.into());
            }
            return Err(failed.into());
        }
    }

    /// [Runtime::next_parsed] without the parsed value.
    #[cfg(test)]
    pub(super) async fn next(&mut self) -> Result<SseEvent, String> {
        self.next_parsed().await.map(|(event, _)| event)
    }

    /// [Runtime::next_parsed] without the raw event.
    pub(super) async fn next_value(&mut self) -> Result<Value, String> {
        self.next_parsed().await.map(|(_, value)| value)
    }

    /// [Runtime::reconnect_with] bounded by the startup timeout.
    #[cfg(test)]
    pub(super) async fn reconnect(&mut self) -> Result<(), String> {
        self.reconnect_with(self.startup_timeout, None).await
    }

    /// runtime.ts:300-370 `openStream` after the first: a new subscription only after the preceding
    /// stream failed, accepted within `timeout`. A refused or timed-out attempt leaves the server
    /// running and permits a later one.
    pub(super) async fn reconnect_with(
        &mut self,
        timeout: Duration,
        cancel: Option<Cancel>,
    ) -> Result<(), String> {
        if self.inner.life() == Life::Exited {
            return Err(EXITED.into());
        }
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(CLOSED.into());
        }
        if self.stream.is_some() {
            return Err(ACTIVE.into());
        }
        if self.opened && !self.reconnect_allowed {
            return Err(STOPPED.into());
        }
        self.opened = true;
        self.reconnect_allowed = false;
        struct ReconnectGuard<'a> {
            flag: &'a mut bool,
            disarmed: bool,
        }
        impl Drop for ReconnectGuard<'_> {
            fn drop(&mut self) {
                if !self.disarmed {
                    *self.flag = true;
                }
            }
        }
        let mut guard = ReconnectGuard {
            flag: &mut self.reconnect_allowed,
            disarmed: false,
        };
        let mut life = self.inner.life.subscribe();
        let attempt = tokio::select! {
            biased;
            _ = life.wait_for(|life| *life != Life::Running) => None,
            _ = tokio::time::sleep(timeout) => None,
            _ = cancelled(cancel) => None,
            result = self.http.sse_strict(Request::get("/api/event")) => result.ok(),
        };
        match attempt {
            Some(stream) if self.inner.life() == Life::Running => {
                guard.disarmed = true;
                drop(guard);
                self.stream = Some(stream.pump(Some(SILENCE)));
                Ok(())
            }
            _ => {
                drop(guard);
                Err(if self.inner.life() == Life::Exited {
                    EXITED
                } else {
                    NOT_ACCEPTED
                }
                .into())
            }
        }
    }

    /// Close the stream and the server (an external one is left running). Idempotent.
    pub(super) async fn close(&mut self) {
        self.stream = None;
        self.inner.close().await;
    }
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
