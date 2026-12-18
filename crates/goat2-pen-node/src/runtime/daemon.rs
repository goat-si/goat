//! One running node: [`Daemon::new`] loads it from its home, lanes [`Daemon::install`] themselves, and
//! [`Daemon::run`] serves until op `stop`, op `impl.yield`, a leave or the shutdown future.
//!
//! Run order (Go's `Run`): refuse a start that would need relay uplinks P2-A cannot open; hold `daemon.lock`; bind
//! `control.sock` (private); fail closed on a pending sign-out before the first uplink; write `daemon.json`; cap the
//! log; set the direct board; run the zero-relay gate; serve the control socket; start the lanes' tasks and the
//! sign-out, reach and housekeeping loops; call `Ready`. On stop: halt the uplinks as `stopped`, close every
//! admitted handle, end the server and the tasks (bounded by the drain limit), remove `control.sock` and
//! `daemon.json`, release the lock.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/daemon.go:495-753` (`ErrNoIdentity`, `New`,
//! `Run`, `Stop`, `lockDaemon`, `writeDaemonJSON`).

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::strictjson::Value;
use goat2_pen_store::StoreError;
use goat2_pen_store::account_state::{Refusal, check_home, check_view};
use goat2_pen_store::mesh_file::{MESH_FILE, MeshFile};
use tokio::task::JoinSet;

use crate::control::listener::ControlListener;
use crate::control::registry::Registry;
use crate::control::status::{COMPACT_STATUS_MAX, compact_line};

use super::bus::StopReason;
use super::core::{Core, NodeKeys};
use super::failclosed::signout_loop;
use super::hub::CloseWhy;
use super::install::{Install, Lane, TaskStart};
use super::logcap::{LOG_FILE, MAX_LOG, cap_log};
use super::options::Options;
use super::reach::{SavedInvites, reach_loop};
use super::relays::halt;
use super::start::{ConfigError, check_config};

/// `ErrNoIdentity`.
pub const ERR_NO_IDENTITY: &str = "no identity in this state directory; run goat2-pen up";
/// The control socket's file name (`SocketPath`).
pub const SOCKET_FILE: &str = "control.sock";
/// The running daemon's record (`daemon.json`).
pub const DAEMON_JSON: &str = "daemon.json";

/// Why a daemon cannot start or stopped with an error.
#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    /// config.json cannot be used (a service start exits 0 on it).
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// D7a: the home holds state this daemon cannot honour.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Other(String),
}

fn other(e: impl std::fmt::Display) -> DaemonError {
    DaemonError::Other(e.to_string())
}

/// A node ready to run.
pub struct Daemon {
    core: Arc<Core>,
    registry: Registry,
    tasks: Vec<(&'static str, TaskStart)>,
    ready: Option<Box<dyn FnOnce() + Send>>,
    signout_every: Duration,
    reach_every: Duration,
    housekeeping_every: Duration,
}

impl std::fmt::Debug for Daemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Daemon")
            .field("core", &self.core)
            .finish_non_exhaustive()
    }
}

impl Daemon {
    /// `New`: the identity, config.json (`CheckConfig`), the mesh and the books must load. The D7a probe runs again
    /// here (it only reads), so an embedder that skipped [`super::preflight`] is refused too, and the mesh this daemon
    /// will serve is judged itself (mesh.json may have changed since the probe read it).
    pub fn new(mut opts: Options) -> Result<Daemon, DaemonError> {
        let home = opts.home.clone();
        if !opts.honour_accounts {
            check_home(home.dir(), home.channel())
                .map_err(|r| DaemonError::Refused(r.to_string()))?;
        }
        let id = home
            .load_identity()
            .map_err(other)?
            .ok_or_else(|| other(ERR_NO_IDENTITY))?;
        let cfg = home.load_config().map_err(other)?;
        check_config(&cfg)?;
        let mut mesh = MeshFile::load(&home)
            .map_err(|e| other(format!("mesh: {e}")))?
            .ok_or_else(|| other("mesh: no mesh here yet; run goat2-pen up"))?;
        if !opts.honour_accounts {
            check_view(&mesh.set.compute_view()).map_err(|r| {
                DaemonError::Refused(
                    Refusal {
                        file: MESH_FILE.into(),
                        reason: r.reason,
                    }
                    .to_string(),
                )
            })?;
        }
        mesh.set.self_key = id.sign_pub_b64();
        let offers = home.load_offers().map_err(other)?;
        home.load_pending().map_err(other)?;
        home.load_versions().map_err(other)?;
        let forgets = home.load_forgets().map_err(other)?;
        let keys = NodeKeys {
            node_id: id.node_id(),
            sign_pub: id.sign_pub_b64(),
            noise_pub: id.noise_pub_b64(),
            fingerprint: id.fingerprint(),
        };
        let core = Arc::new(Core::new(&opts, keys, cfg, mesh));
        core.ports
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .invites = Some(Arc::new(SavedInvites(offers)));
        // refusedList: the queue (duplicates kept) filtered by the refused set; ls names them from the view.
        core.update_ls_extras(|x| {
            x.unforgotten = forgets
                .list
                .iter()
                .filter(|f| forgets.refused.contains(f))
                .map(|f| goat2_pen_proto::control::reply::Unforgotten {
                    node_id: f.node_id.clone(),
                    name: String::new(),
                    login_url: f.login_url.clone(),
                })
                .collect();
        });
        Ok(Daemon {
            core,
            registry: Registry::default(),
            tasks: Vec::new(),
            ready: opts.ready.take(),
            signout_every: opts.signout_every,
            reach_every: opts.reach_every,
            housekeeping_every: opts.housekeeping_every,
        })
    }

    /// The core (lanes and tests reach the node through it).
    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }

    /// Attaches one lane (see [`super::install`]).
    pub fn install(&mut self, lane: &dyn Lane) -> Result<(), String> {
        let mut at = Install {
            core: &self.core,
            registry: &mut self.registry,
            tasks: &mut self.tasks,
            lane: lane.name(),
        };
        lane.install(&mut at)
    }

    /// Serves until the node is told to stop or `shutdown` resolves (SIGINT/SIGTERM in the CLI).
    pub async fn run(
        self,
        shutdown: impl Future<Output = ()> + Send,
    ) -> Result<StopReason, DaemonError> {
        let core = self.core;
        if core.settings().honour_accounts {
            // D7a is lifted only for a node whose account lane honours what it lifts.
            if core.ports().accounts.is_none() {
                return Err(other(
                    "this daemon honours account state only with the account lane installed",
                ));
            }
        } else {
            // D7a at the start boundary: the home may have changed since New.
            check_home(core.home().dir(), core.channel())
                .map_err(|r| DaemonError::Refused(r.to_string()))?;
        }
        if let Some(why) = core.uplinks_unsupported() {
            return Err(DaemonError::Other(why));
        }
        let compact = compact_line(&core).len();
        if compact >= COMPACT_STATUS_MAX {
            return Err(other(format!(
                "the compact status would take {compact} bytes (the switch contract allows under {COMPACT_STATUS_MAX})"
            )));
        }
        let _lock = core.home().try_lock_daemon().map_err(|e| match e {
            StoreError::Locked => other("a pen daemon is already running for this state directory"),
            e => other(e),
        })?;
        let sock = core.home().path(SOCKET_FILE);
        let listener =
            ControlListener::bind(&sock).map_err(|e| other(format!("control socket: {e}")))?;
        let bridges = listener.bridges();
        core.honour_signout_request().await;
        write_daemon_json(&core, core.now_ms());
        cap(&core);
        core.start_direct();
        core.start_uplinks();
        let limits = core.settings().limits.clone();
        let server = tokio::spawn(crate::control::server::serve(
            Arc::clone(&core),
            Arc::new(self.registry),
            listener,
        ));
        let mut tasks = JoinSet::new();
        for (_, start) in self.tasks {
            tasks.spawn(start(Arc::clone(&core), core.stop_signal()));
        }
        tasks.spawn(signout_loop(
            Arc::clone(&core),
            self.signout_every,
            core.stop_signal(),
        ));
        tasks.spawn(reach_loop(
            Arc::clone(&core),
            self.reach_every,
            core.stop_signal(),
        ));
        tasks.spawn(housekeeping(Arc::clone(&core), self.housekeeping_every));
        if let Some(ready) = self.ready {
            ready();
        }
        let mut stop = core.stop_signal();
        let reason = tokio::select! {
            r = stop.stopped() => r,
            () = shutdown => {
                core.stop(StopReason::Signal);
                StopReason::Signal
            }
        };
        core.stop_uplinks(halt::STOPPED);
        let lives = core.hub.lock().take_all();
        for l in lives {
            (l.close)(CloseWhy::Shutdown);
        }
        let mut handlers = server.await.unwrap_or_default();
        let drained = tokio::time::timeout(limits.drain, async {
            while handlers.join_next().await.is_some() {}
            while tasks.join_next().await.is_some() {}
        })
        .await;
        if drained.is_err() {
            handlers.shutdown().await;
            tasks.shutdown().await;
        }
        // what the last handlers wrote (the stop or impl.yield answer) reaches its socket before the process ends
        bridges.wait(limits.drain).await;
        let _ = core.home().remove(SOCKET_FILE);
        let _ = core.home().remove(DAEMON_JSON);
        Ok(reason)
    }
}

/// `writeDaemonJSON`: `{"pid","started","uplink"}`, 0600.
pub(crate) fn write_daemon_json(core: &Core, started_ms: i64) {
    let v = Value::Object(vec![
        ("pid".into(), Value::int(core.pid())),
        ("started".into(), Value::int(started_ms)),
        ("uplink".into(), Value::str(core.relays().uplink_state())),
    ]);
    if let Err(e) = core.home().write_json(DAEMON_JSON, &v, 0o600) {
        core.log(&format!("daemon.json: {e}"));
    }
}

fn cap(core: &Core) {
    if let Err(e) = cap_log(&core.home().path(LOG_FILE), MAX_LOG) {
        core.log(&format!("daemon.log: {e}"));
    }
}

/// The minute loop of `Run` for P2-A: cap the log and retry an unsaved mesh.
async fn housekeeping(core: Arc<Core>, every: Duration) {
    let mut stop = core.stop_signal();
    let mut t = tokio::time::interval(every);
    t.tick().await;
    loop {
        tokio::select! {
            _ = t.tick() => {
                cap(&core);
                core.retry_save();
            }
            _ = stop.stopped() => return,
        }
    }
}
