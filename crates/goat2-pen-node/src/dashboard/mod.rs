//! The local management page (Phase 2b): the `dashboard` and `dashboard-stop` ops and the HTTP server, serving Go's
//! assets in `pen/internal/daemon/dashboard/` by `include_str!`; the host keys this node publishes and the
//! `known_hosts` it writes; and the ssh config `ssh-config` writes and the daemon keeps current.
//!
//! [`DashboardLane`] attaches all of it ([`crate::runtime::Lane`]). The integrator adds one line to `goat2-pen-cli`'s
//! `up` verb after the membership lane:
//! `daemon.install(&DashboardLane::new(DashboardOptions::from_env(channel)?.presence(...)))`, the presence hook being
//! `MembershipLane::node()`'s `refresh_presence` (and later P2-G's pending book through [`DashboardOptions::pending`]).
//!
//! - Op `dashboard` starts the server once (`127.0.0.1` only; see `server`) and mints a fresh one-time token
//!   ([`session`]); it answers `{"url","file","expiresAt"}`. Op `dashboard-stop` closes the server and every session and
//!   answers `{"stopped":bool}`. Both run only on a verified connection of a node that has not failed closed (P2-A's
//!   gates).
//! - The running server is registered with the admission gate ([`Core::admit`]): the D7a fail-closed state and the
//!   daemon's stop close it at once, and no new one opens afterwards (`the daemon is stopping`). The lane's task closes
//!   it again on stop and waits until its port and every connection are gone.
//! - The task checks the host keys at start and every hour and signs a `hostkeys` record when they or the ssh login
//!   differ from the view's ([`hostkeys`]); on every new view it rewrites `known_hosts` and, once it exists, the ssh
//!   config ([`sshconfig`]).
//!
//! Ports: `pen/internal/daemon/dashboard.go`, `dashboard/index.html`, `dashboard/app.js`, `dashboard/style.css`,
//! `hostkeys.go`, `hostkeys_unix.go`, `hostkeys_windows.go`, the `dashboard` and `dashboard-stop` cases of `control.go`,
//! the dashboard and host keys parts of `daemon.go` (`HostKeyGlob`, `KnownHosts`, `SSHUser`, `HostKeysEvery`,
//! `OnView`, `openDashboard`, `stopDashboard`), and `pen/internal/cli/sshconfig*.go`.
//!
//! Owner: lane P2-I (dashboard, Phase 2b). `lib.rs` and `Cargo.toml` belong to the P2-A integrator.
//!
//! [`Core::admit`]: crate::runtime::Core::admit

pub mod api;
pub mod assets;
mod deadline_io;
pub mod gopath;
pub mod hostkeys;
pub mod loopback;
pub(crate) mod server;
pub mod session;
pub mod sshconfig;
pub mod state;
pub mod verbs;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::{error_line, go_quote};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record::{RecordFields, TYPE_HOST_KEYS, valid_user};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::dirs::env_name;
use tokio::sync::broadcast::error::RecvError;

use self::server::{Hooks, Server};
use crate::control::{OpCall, OpFuture, OpHandler};
use crate::runtime::{Core, Event, Install, Lane, Live, LiveKey, SOCKET_FILE};

pub use self::session::{DASHBOARD_FILE, DashboardReply, TOKEN_TTL};
pub use self::sshconfig::SshEnv;
pub use self::state::{APPROVE_QUESTION, DashPending, DashState};

/// The ops this lane serves.
pub const OPS: [&str; 2] = ["dashboard", "dashboard-stop"];
/// `dashIdleTimeout`: a kept-alive connection that sends nothing is closed, freeing its slot.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(5);
/// `HostKeysEvery`.
pub const HOST_KEYS_EVERY: Duration = Duration::from_secs(60 * 60);

/// P2-G's pending requests, pruned, as the page lists them.
pub type PendingFn = Arc<dyn Fn() -> Vec<DashPending> + Send + Sync>;
/// Starts a presence sync with every member (P2-B's `Membership::refresh_presence`).
pub type PresenceFn = Arc<dyn Fn() + Send + Sync>;

/// The lane's settings (the dashboard and host keys fields of Go's `Options`).
#[derive(Clone)]
pub struct DashboardOptions {
    /// `HostKeyGlob`: the sshd public keys; "" for the default, `none` signs no host key records.
    pub host_key_glob: String,
    /// `SSHUser`: the login published in hostkeys records; "" for this process's login name, `none` for none.
    pub ssh_user: String,
    /// `KnownHosts`: the file written from the view; `None` writes none.
    pub known_hosts: Option<PathBuf>,
    /// `HostKeysEvery`.
    pub host_keys_every: Duration,
    /// `OnView`: the ssh config kept current on every view; `None` keeps none.
    pub ssh_config: Option<SshEnv>,
    /// `DashboardTokenTTL`.
    pub token_ttl: Duration,
    /// `dashIdleTimeout`.
    pub idle_timeout: Duration,
    pub pending: Option<PendingFn>,
    pub presence: Option<PresenceFn>,
}

impl DashboardOptions {
    /// Nothing outside the home: no host key records, no `known_hosts`, no ssh config (tests and embedders).
    pub fn new() -> Self {
        DashboardOptions {
            host_key_glob: "none".into(),
            ssh_user: "none".into(),
            known_hosts: None,
            host_keys_every: HOST_KEYS_EVERY,
            ssh_config: None,
            token_ttl: TOKEN_TTL,
            idle_timeout: IDLE_TIMEOUT,
            pending: None,
            presence: None,
        }
    }

    /// `goat2-pen up`'s settings (`daemonOptions`): `GOAT2_PEN_HOSTKEYS`, `GOAT2_PEN_SSH_USER` and `GOAT2_PEN_SSH_DIR`
    /// (whose `known_hosts` replaces `~/.ssh/goat2-pen/known_hosts`; the folder is taken as the OS gives it, so a
    /// name that is not UTF-8 is never mistaken for an unset one).
    ///
    /// The ssh config refresh (Go's `OnView`) stays off here: `goat2-pen-rust pipe` opens no sessions until lane P2-D's
    /// opener is wired (`goat2-pen-cli/src/verbs/pipe.rs` `session_opener`), and a refresh would point an installed
    /// config, Go's included, at it. The integrator turns it on with [`DashboardOptions::ssh_config`] in the change
    /// that wires the opener.
    pub fn from_env(ch: ChannelTag) -> Result<Self, String> {
        let var = |k: &str| std::env::var(env_name(ch, k)).unwrap_or_default();
        let known_hosts = match std::env::var_os(env_name(ch, "SSH_DIR")).filter(|d| !d.is_empty())
        {
            Some(d) => PathBuf::from(d).join("known_hosts"),
            None => hostkeys::default_known_hosts(ch).ok_or("$HOME is not defined")?,
        };
        Ok(DashboardOptions {
            host_key_glob: var("HOSTKEYS"),
            ssh_user: var("SSH_USER"),
            known_hosts: Some(known_hosts),
            ..DashboardOptions::new()
        })
    }

    /// Keeps the ssh config at `env` current on every view (Go's `OnView` `refreshSSHConfig`).
    #[must_use]
    pub fn ssh_config(mut self, env: SshEnv) -> Self {
        self.ssh_config = Some(env);
        self
    }

    /// Sets the presence hook.
    #[must_use]
    pub fn presence(mut self, f: PresenceFn) -> Self {
        self.presence = Some(f);
        self
    }

    /// Sets the pending book.
    #[must_use]
    pub fn pending(mut self, f: PendingFn) -> Self {
        self.pending = Some(f);
        self
    }
}

/// The running server and its admission key.
struct Running {
    srv: Arc<Server>,
    live: Option<LiveKey>,
}

#[derive(Default)]
struct Slot {
    running: Option<Running>,
    /// Closed servers whose listener or connections may still be open; [`Dash::stop`] waits for them.
    closing: Vec<Arc<Server>>,
    /// Set once the daemon stops or fails closed: no dashboard opens again (`dashClosed`).
    closed: bool,
}

struct Dash {
    opts: DashboardOptions,
    ssh_user: OnceLock<String>,
    id: OnceLock<Arc<PenIdentity>>,
    slot: Mutex<Slot>,
    /// Serializes `known_hosts` writers; each reads the view under it, so the last write is the newest view.
    known_hosts: Mutex<()>,
    problem: Mutex<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Dash {
    fn glob(&self) -> String {
        match self.opts.host_key_glob.as_str() {
            "" => hostkeys::default_host_key_glob(),
            g => g.to_owned(),
        }
    }

    /// `openDashboard`: starts the server once and mints a fresh token.
    fn open(self: &Arc<Self>, core: &Arc<Core>) -> Result<DashboardReply, String> {
        let mut slot = lock(&self.slot);
        if slot.closed {
            return Err("the daemon is stopping".into());
        }
        if slot.running.is_none() {
            let hooks = Hooks {
                pending: self.opts.pending.clone(),
                presence: self.opts.presence.clone(),
            };
            let srv = Server::start(
                Arc::clone(core),
                hooks,
                self.opts.token_ttl,
                self.opts.idle_timeout,
            )
            .map_err(|e| format!("listen tcp 127.0.0.1:0: {}", gopath::cause(&e)))?;
            let (weak, c) = (Arc::downgrade(self), Arc::clone(core));
            let live = Live {
                keep: Box::new(|_| true),
                close: Box::new(move |_| {
                    if let Some(d) = weak.upgrade() {
                        d.take(&c, true);
                    }
                }),
            };
            match core.admit(live) {
                Ok(k) => slot.running = Some(Running { srv, live: Some(k) }),
                Err(e) => {
                    srv.close();
                    slot.closing.push(srv);
                    return Err(e.to_string());
                }
            }
        }
        match &slot.running {
            Some(r) => r.srv.mint(),
            None => Err("the daemon is stopping".into()),
        }
    }

    /// `stopDashboard`'s synchronous part, in one critical section with `open` (as Go holds `dashMu`): the running
    /// server stops accepting, every session and its token end and the redirect file goes before anyone can open a
    /// new dashboard, and the server is kept in `closing` until its port and connections are gone. Whether one ran.
    fn take(&self, core: &Core, closing: bool) -> bool {
        let mut slot = lock(&self.slot);
        if closing {
            slot.closed = true;
        }
        let Some(r) = slot.running.take() else {
            let _ = std::fs::remove_file(core.home().path(DASHBOARD_FILE));
            return false;
        };
        r.srv.close();
        slot.closing.push(Arc::clone(&r.srv));
        drop(slot);
        if let Some(k) = r.live {
            core.release(k);
        }
        true
    }

    /// `stopDashboard`: whether a dashboard was running; returns once the port and connections of every closed
    /// server (this call's, an earlier stop's, or one the admission gate closed) are gone.
    async fn stop(&self, core: &Core, closing: bool) -> bool {
        let stopped = self.take(core, closing);
        self.drain().await;
        stopped
    }

    /// Waits until every closed server's port and connections are gone.
    async fn drain(&self) {
        let waiting = lock(&self.slot).closing.clone();
        for srv in &waiting {
            srv.join().await;
        }
        lock(&self.slot).closing.retain(|s| !s.is_done());
    }

    /// `noteHostKeys`: keeps the problem for `ls` and logs it when it changes.
    fn note_host_keys(&self, core: &Core, msg: &str) {
        let changed = {
            let mut p = lock(&self.problem);
            let changed = *p != msg;
            msg.clone_into(&mut p);
            changed
        };
        core.update_ls_extras(|x| msg.clone_into(&mut x.host_keys_error));
        if changed && !msg.is_empty() {
            core.log(&format!("hostkeys: {msg}"));
        }
    }

    /// `checkHostKeys`: signs a hostkeys record when the local keys or the login differ from the latest one, then
    /// pushes it to every member (op `push`, P2-B's).
    fn check_host_keys(&self, core: &Arc<Core>) {
        let (keys, problem) = hostkeys::read_host_keys(&self.glob(), core.channel());
        self.note_host_keys(core, &problem);
        let user = self.ssh_user.get().cloned().unwrap_or_default();
        let v = core.view();
        let Some(me) = v.members.get(&core.keys().sign_pub) else {
            return;
        };
        if me.host_keys.as_deref().unwrap_or(&[]) == keys.as_slice() && me.user == user {
            return;
        }
        let Some(id) = self.id.get().cloned() else {
            return;
        };
        let at = core.now_ms();
        let fields = RecordFields {
            keys: Some(keys),
            user,
            ..RecordFields::default()
        };
        if let Err(e) = core.commit_mesh(|mf| {
            mf.set
                .append(&id, TYPE_HOST_KEYS, at, &fields)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }) {
            core.log(&format!("hostkeys: {e}"));
            return;
        }
        let sock = core.home().path(SOCKET_FILE);
        tokio::spawn(async move {
            let _ = loopback::call(sock, b"{\"op\":\"push\"}\n".to_vec()).await;
        });
    }

    /// `writeKnownHosts` and `OnView`.
    fn write_known_hosts(&self, core: &Core) {
        let _w = lock(&self.known_hosts);
        let v = core.view();
        if let Some(path) = &self.opts.known_hosts {
            let text = hostkeys::known_hosts_text(&v, core.channel());
            if let Err(e) = hostkeys::write_known_hosts(path, &text) {
                core.log(&format!(
                    "known_hosts: {}",
                    gopath::path_error("write", &path.to_string_lossy(), &e)
                ));
            }
        }
        if let Some(env) = &self.opts.ssh_config
            && let Err(e) = sshconfig::refresh(env, &v)
        {
            core.log(&format!("ssh config: {e}"));
        }
    }
}

/// The lane: ops `dashboard` and `dashboard-stop`, the host keys and `known_hosts` task.
pub struct DashboardLane {
    inner: Arc<Dash>,
}

impl DashboardLane {
    pub fn new(opts: DashboardOptions) -> Self {
        DashboardLane {
            inner: Arc::new(Dash {
                opts,
                ssh_user: OnceLock::new(),
                id: OnceLock::new(),
                slot: Mutex::new(Slot::default()),
                known_hosts: Mutex::new(()),
                problem: Mutex::new(String::new()),
            }),
        }
    }

    /// The port of the running dashboard, if one runs.
    pub fn port(&self) -> Option<u16> {
        lock(&self.inner.slot)
            .running
            .as_ref()
            .map(|r| r.srv.port())
    }

    /// The login published in hostkeys records (after install).
    pub fn ssh_user(&self) -> Option<String> {
        self.inner.ssh_user.get().cloned()
    }

    /// Waits until every closed dashboard's port and connections are gone (after `dashboard-stop`, the D7a
    /// fail-closed state or the daemon's stop).
    pub async fn closed(&self) {
        self.inner.drain().await;
    }
}

fn handler(dash: &Arc<Dash>) -> Arc<dyn OpHandler> {
    let dash = Arc::clone(dash);
    Arc::new(move |call: OpCall| -> OpFuture {
        let dash = Arc::clone(&dash);
        Box::pin(async move {
            let OpCall {
                core,
                request,
                mut conn,
                ..
            } = call;
            let line = if request.op == "dashboard" {
                match dash.open(&core) {
                    Ok(r) => encoder_line(&r),
                    Err(e) => error_line(&e),
                }
            } else {
                let stopped = dash.stop(&core, false).await;
                encoder_line(&serde_json::json!({ "stopped": stopped }))
            };
            let _ = conn.write(&line).await;
        })
    })
}

/// The lane's task: host keys now and every `host_keys_every`, `known_hosts` now and on every view, and on stop the
/// dashboard closed for good.
async fn run_task(dash: Arc<Dash>, core: Arc<Core>) {
    let mut stop = core.stop_signal();
    let mut events = core.bus().subscribe();
    let host_keys = dash.id.get().is_some();
    if host_keys {
        dash.check_host_keys(&core);
    }
    dash.write_known_hosts(&core);
    let mut tick = tokio::time::interval(dash.opts.host_keys_every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    loop {
        tokio::select! {
            _ = tick.tick(), if host_keys => dash.check_host_keys(&core),
            e = events.recv() => match e {
                Ok(Event::ViewChanged { .. }) | Err(RecvError::Lagged(_)) => dash.write_known_hosts(&core),
                Ok(_) => {}
                Err(RecvError::Closed) => break,
            },
            _ = stop.stopped() => break,
        }
    }
    dash.stop(&core, true).await;
}

impl Lane for DashboardLane {
    fn name(&self) -> &'static str {
        "dashboard"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let core = Arc::clone(at.core());
        let user = match self.inner.opts.ssh_user.as_str() {
            "" => hostkeys::login_user(),
            "none" => String::new(),
            u if valid_user(u) => u.to_owned(),
            u => return Err(format!("invalid ssh user {}", go_quote(u.as_bytes()))),
        };
        if self.inner.ssh_user.set(user).is_err() {
            return Err("dashboard: this lane is already installed".into());
        }
        if self.inner.opts.host_key_glob != "none" {
            let id = core
                .home()
                .load_identity()
                .map_err(|e| format!("dashboard: {e}"))?
                .ok_or("dashboard: no identity in this state directory")?;
            let _ = self.inner.id.set(Arc::new(id));
        }
        let h = handler(&self.inner);
        for op in OPS {
            at.op(op, Arc::clone(&h))?;
        }
        let dash = Arc::clone(&self.inner);
        at.task(Box::new(move |core, _stop| Box::pin(run_task(dash, core))));
        Ok(())
    }
}
