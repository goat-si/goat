//! Programs of level 2 GOAT apps on [SharedMcpStdioPool]: it starts a program with the first call, gives it the secrets
//! its owner bound and no variable of the host but a few of the system, and ends it with its whole process group once
//! nothing used it for the time its manifest names.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use goat2_host_ports::apps::secrets::Scrubs;
use goat2_host_ports::apps::sidecar::{
    Sidecar, SidecarError, SidecarRunner, SidecarSpec, Unpack, Which,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::goat_app_servers::outcome;
use crate::stdio_pool::{
    PooledStdioLease, SharedMcpStdioPool, StdioPoolConfig, StdioPoolError, StdioServerSpec,
    TrustPartition,
};

/// The MCP version offered in the handshake.
const PROTOCOL: &str = "2025-06-18";
/// A whole call, with the start of the program. The pool limits only the wait for an answer, and a program that reads
/// nothing any more holds a call before that.
const PATIENCE: Duration = Duration::from_secs(60);

/// The program of one bundle. The pool's idle time is one for the whole pool, so every app has its own.
struct Program {
    spec: SidecarSpec,
    /// Takes the secrets of the program out of what it answers.
    scrubs: Scrubs,
    pool: SharedMcpStdioPool,
    unpack: Unpack,
    start: Arc<Mutex<Start>>,
    stopped: AtomicBool,
}

/// One start at a time: a handshake belongs to the run of the program that made it.
#[derive(Default)]
struct Start {
    /// The folder of its files, once they are written.
    cwd: Option<PathBuf>,
    /// The run that finished the handshake.
    greeted: Option<u64>,
}

#[derive(Default)]
struct Programs {
    by_app: HashMap<String, Arc<Program>>,
    /// The host is ending.
    closed: bool,
}

#[derive(Default)]
pub struct GoatAppSidecars {
    programs: Mutex<Programs>,
}

fn failed(error: StdioPoolError) -> SidecarError {
    match error {
        StdioPoolError::RequestTimedOut { .. } => SidecarError::Timeout,
        error => SidecarError::Unavailable(error.to_string()),
    }
}

/// The `result` of the answer, or the program's error.
async fn request(
    lease: &PooledStdioLease,
    method: &str,
    params: Value,
) -> Result<Value, SidecarError> {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let answer = lease.forward_jsonrpc(message).await.map_err(failed)?;
    let outcome = outcome(answer).map_err(|why| SidecarError::Unavailable(why.into()))?;
    outcome.map_err(SidecarError::Refused)
}

impl Program {
    /// Writes the files and answers their folder. The write holds `start` itself: a caller that goes away does
    /// not end it, and nobody else may touch the folder before it is done.
    async fn write_files(
        &self,
        start: OwnedMutexGuard<Start>,
    ) -> Result<(OwnedMutexGuard<Start>, PathBuf), SidecarError> {
        let unpack = self.unpack.clone();
        let unpacked = tokio::task::spawn_blocking(move || {
            let cwd = unpack();
            (start, cwd)
        });
        let stopped = |_| SidecarError::Unavailable("its files were not written".into());
        let (mut start, cwd) = unpacked.await.map_err(stopped)?;
        let cwd = cwd?;
        start.cwd = Some(cwd.clone());
        Ok((start, cwd))
    }

    fn launch(&self, cwd: PathBuf) -> StdioServerSpec {
        let spec = &self.spec;
        let env = spec.env.iter();
        StdioServerSpec {
            server_name: spec.app_id.clone(),
            command: spec.command.clone(),
            args: spec.args.clone(),
            cwd,
            env: env
                .map(|(name, value)| (name.clone(), value.as_str().to_owned()))
                .collect(),
            env_secret_refs: Default::default(),
            secret_spawn_context: None,
            trust_partition: TrustPartition::new("goat-app", &spec.app_id, "none"),
            inherit_minimal_env: true,
        }
    }

    /// The running program after its handshake, and which run of it that is. One that ended starts again.
    async fn lease(&self) -> Result<(PooledStdioLease, u64), SidecarError> {
        let start = self.start.clone().lock_owned().await;
        if self.stopped.load(Ordering::Acquire) {
            return Err(SidecarError::Unavailable("it was stopped".into()));
        }
        let (mut start, cwd) = match start.cwd.clone() {
            Some(cwd) => (start, cwd),
            None => self.write_files(start).await?,
        };
        let lease = (self.pool.acquire(self.launch(cwd)).await).map_err(failed)?;
        let run = lease.generation();
        if start.greeted != Some(run) {
            let hello = json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": { "name": "goat", "version": goat2_host_kit::build_info::version() },
            });
            request(&lease, "initialize", hello).await?;
            let ready = lease.notify("notifications/initialized", json!({}));
            ready.await.map_err(failed)?;
            start.greeted = Some(run);
        }
        Ok((lease, run))
    }

    /// Ends the program, and returns once no start of it writes a file any more: the next program of the app
    /// uses the same folder. A handshake that hangs fails with the pool, so the wait is short.
    async fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.pool.shutdown().await;
        drop(self.start.lock().await);
    }

    async fn ask(&self, tool: &str, args: Value) -> Result<Value, SidecarError> {
        let (lease, run) = self.lease().await?;
        let answer = request(
            &lease,
            "tools/call",
            json!({ "name": tool, "arguments": args }),
        )
        .await;
        // The pool sends a call to a new run when this one ended first, and that run had no handshake.
        if lease.generation() != run {
            let why = "it started again while the call was on its way, and may have run it";
            return Err(SidecarError::Unavailable(why.into()));
        }
        answer
    }
}

#[async_trait]
impl Sidecar for Program {
    async fn call(&self, tool: &str, args: Value) -> Result<Value, SidecarError> {
        let asked = tokio::time::timeout(PATIENCE, self.ask(tool, args)).await;
        match asked.unwrap_or(Err(SidecarError::Timeout)) {
            Ok(result) => Ok(self.scrubs.json(result)),
            Err(SidecarError::Refused(why)) => Err(SidecarError::Refused(self.scrubs.text(&why))),
            Err(SidecarError::Unavailable(why)) => {
                Err(SidecarError::Unavailable(self.scrubs.text(&why)))
            }
            Err(SidecarError::Timeout) => Err(SidecarError::Timeout),
        }
    }
}

#[async_trait]
impl SidecarRunner for GoatAppSidecars {
    async fn open(
        &self,
        spec: SidecarSpec,
        unpack: Unpack,
    ) -> Result<Arc<dyn Sidecar>, SidecarError> {
        let mut programs = self.programs.lock().await;
        if programs.closed {
            return Err(SidecarError::Unavailable("GOAT is closing".into()));
        }
        let old = programs.by_app.get(&spec.app_id);
        if let Some(same) = old.filter(|old| old.spec == spec) {
            return Ok(same.clone());
        }
        if let Some(old) = old {
            old.stop().await;
        }
        let config = StdioPoolConfig {
            idle_ttl: spec.idle_timeout,
            request_timeout: PATIENCE,
            max_pooled_servers: 1,
            ..StdioPoolConfig::default()
        };
        let program = Arc::new(Program {
            pool: SharedMcpStdioPool::new(config).map_err(failed)?,
            scrubs: Scrubs::of(spec.env.values()),
            unpack,
            start: Arc::default(),
            stopped: AtomicBool::new(false),
            spec: spec.clone(),
        });
        programs.by_app.insert(spec.app_id, program.clone());
        Ok(program)
    }

    async fn stop(&self, app_id: &str) {
        let program = self.programs.lock().await.by_app.remove(app_id);
        if let Some(program) = program {
            program.stop().await;
        }
    }

    async fn stop_where(&self, ends: Which) {
        let mut programs = self.programs.lock().await;
        let ending = (programs.by_app).extract_if(|_, program| ends(&program.spec));
        let ending: Vec<_> = ending.collect();
        drop(programs);
        let stopping = ending.iter().map(|(_, program)| program.stop());
        futures_util::future::join_all(stopping).await;
    }

    async fn close(&self) {
        self.programs.lock().await.closed = true;
        self.stop_where(|_| true).await;
    }
}

#[cfg(all(test, unix))]
#[path = "goat_app_sidecars_tests.rs"]
mod tests;
