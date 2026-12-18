//! The Windows tailnet backend: Windows never listens beyond loopback (so Windows Defender Firewall never asks), so
//! in tailnet mode the node listens on 127.0.0.1 at the direct port and asks Tailscale to forward that TCP port on its
//! Tailscale addresses to it (`tailscale serve --bg --tcp=<port> tcp://127.0.0.1:<port>`).
//!
//! Protect existing, reject new: a route is added only to a port where Tailscale serves nothing; a route GOAT did not
//! add is never changed or removed; a port that carries anything else (another forward, HTTP or HTTPS, a Funnel, a
//! foreground serve, a Tailscale Service handler) gets nothing, the loopback listener closes and the reason is shown.
//! The route is named in `tailscale-serve.json` before it is added, so a run that stopped without removing it knows it
//! as its own next time; it is removed when the mode leaves tailnet and when the run ends, and only while Tailscale
//! still holds exactly that route. Every CLI child gets a scrubbed environment and no console window.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/serve.go` and `hidewindow_windows.go`.

use std::net::IpAddr;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::strictjson::{Fields, Value};
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::collections::HashMap;
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::sync::watch;

use super::direct::Direct;
use super::listener::{ERR_CODE_NO_TAILNET, ERR_NO_TAILNET, split_host_port};
use crate::runtime::Core;

/// The routes this node added (`serveOwnerFile`).
pub const SERVE_OWNER_FILE: &str = "tailscale-serve.json";
/// One CLI call's bound.
pub const SERVE_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the watcher reads the serve config again while a route fronts the node.
pub const SERVE_RECHECK: Duration = Duration::from_secs(60);
/// What one CLI call may print.
pub const SERVE_OUTPUT_CAP: usize = 1 << 20;

/// A route this node added (`serveOwner`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServeOwner {
    pub port: u16,
    pub target: String,
}

/// The route in front of the loopback backend; `owned` when this node added it (and so removes it again).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServeRoute {
    pub port: u16,
    pub target: String,
    pub owned: bool,
}

/// A route addition under way (between the record and the installation), so a stop can finish it.
#[derive(Debug)]
pub(crate) struct Adding {
    pub owner: ServeOwner,
    /// True once the call that adds it is over.
    pub done: watch::Receiver<bool>,
}

/// Marks the addition's call as over however it ends (returned, or dropped with an aborted handler).
struct DoneOnDrop(watch::Sender<bool>);

impl Drop for DoneOnDrop {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

/// What Tailscale serves on one port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PortState {
    Free,
    /// Exactly GOAT's route: a plain TCP forward to the loopback backend.
    Goat,
    /// Anything else, left as it is.
    Taken,
}

fn host_port_on(key: &str, port: u16) -> bool {
    split_host_port(key).is_some_and(|(_, p)| p == port.to_string())
}

/// One TCP port's handler (`ipn.TCPPortHandler`); every field Go reads, typed as Go decodes it.
#[derive(Debug, Default, Deserialize)]
struct TcpHandler {
    #[serde(rename = "HTTPS", default)]
    https: Option<bool>,
    #[serde(rename = "HTTP", default)]
    http: Option<bool>,
    #[serde(rename = "TCPForward", default)]
    tcp_forward: Option<String>,
    #[serde(rename = "TerminateTLS", default)]
    terminate_tls: Option<String>,
    #[serde(rename = "ProxyProtocol", default)]
    proxy_protocol: Option<i64>,
}

type Handlers = Option<HashMap<String, Option<TcpHandler>>>;
type WebHandlers = Option<HashMap<String, IgnoredAny>>;

/// One Tailscale Service's handlers (`ipn.ServiceConfig`).
#[derive(Debug, Default, Deserialize)]
struct ServiceConfig {
    #[serde(rename = "TCP", default)]
    tcp: Handlers,
    #[serde(rename = "Web", default)]
    web: WebHandlers,
}

/// The part of `tailscale serve status --json` (`ipn.ServeConfig`) that decides whether a port is free. A member of
/// the wrong type refuses the whole answer, as Go's typed decode does, so a malformed status never reads as free.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct ServeConfig {
    #[serde(rename = "TCP", default)]
    tcp: Handlers,
    #[serde(rename = "Web", default)]
    web: WebHandlers,
    #[serde(rename = "AllowFunnel", default)]
    allow_funnel: Option<HashMap<String, Option<bool>>>,
    #[serde(rename = "Foreground", default)]
    foreground: Option<HashMap<String, Option<ServeConfig>>>,
    #[serde(rename = "Services", default)]
    services: Option<HashMap<String, Option<ServiceConfig>>>,
}

fn web_on(web: &WebHandlers, port: u16) -> bool {
    web.iter().flatten().any(|(k, _)| host_port_on(k, port))
}

/// Whether every value Go decodes into a struct is an object (or null): serde would also take an array for a struct,
/// Go's decode refuses it.
fn shape_ok(v: &serde_json::Value) -> bool {
    use serde_json::Value as J;
    // A map whose values decode into a struct: every value an object (checked further by `deep`) or null. Any other
    // type for the map itself is left to the typed decode, which refuses it.
    fn structs(m: Option<&J>, deep: fn(&J) -> bool) -> bool {
        m.and_then(J::as_object)
            .is_none_or(|o| o.values().all(|x| x.is_null() || x.is_object() && deep(x)))
    }
    fn handler(_: &J) -> bool {
        true
    }
    fn service(s: &J) -> bool {
        structs(s.get("TCP"), handler)
    }
    match v {
        J::Null => true,
        J::Object(_) => {
            structs(v.get("TCP"), handler)
                && structs(v.get("Foreground"), shape_ok)
                && structs(v.get("Services"), service)
        }
        _ => false,
    }
}

/// Decodes `tailscale serve status --json` as Go's typed `json.Unmarshal` does; none for anything else.
pub(crate) fn parse_serve_status(out: &[u8]) -> Option<ServeConfig> {
    let v: serde_json::Value = serde_json::from_slice(out).ok()?;
    if !shape_ok(&v) {
        return None;
    }
    serde_json::from_value::<Option<ServeConfig>>(v)
        .ok()
        .map(Option::unwrap_or_default)
}

/// `portState`: free, exactly GOAT's forward to `target`, or taken by anything else.
pub(crate) fn port_state(c: &ServeConfig, port: u16, target: &str) -> PortState {
    let p = port.to_string();
    for svc in c.services.iter().flatten().filter_map(|(_, s)| s.as_ref()) {
        if svc.tcp.as_ref().is_some_and(|t| t.contains_key(&p)) || web_on(&svc.web, port) {
            return PortState::Taken;
        }
    }
    if c.foreground
        .iter()
        .flatten()
        .filter_map(|(_, fg)| fg.as_ref())
        .any(|fg| port_state(fg, port, "") != PortState::Free)
        || web_on(&c.web, port)
        || c.allow_funnel
            .iter()
            .flatten()
            .any(|(k, on)| *on == Some(true) && host_port_on(k, port))
    {
        return PortState::Taken;
    }
    let Some(h) = c
        .tcp
        .as_ref()
        .and_then(|t| t.get(&p))
        .and_then(Option::as_ref)
    else {
        return PortState::Free;
    };
    let goat = !target.is_empty()
        && !h.https.unwrap_or(false)
        && !h.http.unwrap_or(false)
        && h.tcp_forward.as_deref() == Some(target)
        && h.terminate_tls.as_deref().unwrap_or("").is_empty()
        && h.proxy_protocol.unwrap_or(0) == 0;
    if goat {
        PortState::Goat
    } else {
        PortState::Taken
    }
}

/// `errServeTaken`.
fn err_serve_taken(port: u16) -> String {
    format!(
        "tailscale serve already has a handler on TCP port {port} that GOAT did not set up; GOAT left it as it is and this machine uses its relays"
    )
}

/// `errServeUnavailable`.
fn err_serve_unavailable(e: &str) -> String {
    format!("tailscale serve is not available ({e}); this machine uses its relays")
}

/// `printable`: the first `n` printable characters.
fn printable(s: &str, n: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if out.len() >= n {
            break;
        }
        if c >= ' ' && c != '\u{7f}' {
            out.push(c);
        }
    }
    out
}

/// `tailscaleBinary`: on Windows its install folder first, then the search path.
fn tailscale_binary() -> std::path::PathBuf {
    if cfg!(windows)
        && let Some(pf) = std::env::var_os("ProgramFiles")
    {
        let p = std::path::Path::new(&pf)
            .join("Tailscale")
            .join("tailscale.exe");
        if p.exists() {
            return p;
        }
    }
    "tailscale".into()
}

async fn read_capped(r: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let Some(mut r) = r else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    // Keeps reading past the cap (and drops it), so the child never blocks on a full pipe.
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let room = SERVE_OUTPUT_CAP.saturating_sub(out.len());
        out.extend_from_slice(&buf[..n.min(room)]);
    }
    out
}

/// `runTailscale`: the CLI without a console window and with a scrubbed environment; a failure carries the first
/// line it printed on stderr.
async fn run_tailscale(args: Vec<String>) -> Result<Vec<u8>, String> {
    let mut std_cmd = std::process::Command::new(tailscale_binary());
    std_cmd.args(&args);
    goat2_engine_api::process::scrub_host_runtime_env(&mut std_cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        std_cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let mut cmd = tokio::process::Command::from(std_cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child =
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).map_err(|e| e.to_string())?;
    let (out, err) = tokio::join!(
        read_capped(child.stdout.take()),
        read_capped(child.stderr.take())
    );
    let status = child.wait().await.map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(out);
    }
    let text = String::from_utf8_lossy(&err);
    let line = text.trim().lines().next().unwrap_or("");
    if line.is_empty() {
        Err(status.to_string())
    } else {
        Err(format!("{status}: {}", printable(line, 200)))
    }
}

impl Direct {
    /// One CLI call, bounded; it ends early when `stop` (the run) ends. Removals pass none: they run after the stop.
    async fn tailscale(&self, args: &[&str], stop: Option<&Cancel>) -> Result<Vec<u8>, String> {
        let never = Cancel::new();
        let stop = stop.unwrap_or(&never);
        // No call starts once the run ended, and the end wins over a call that is ready in the same poll.
        if stop.is_cancelled() {
            return Err("the run ended".into());
        }
        let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        let call = match &self.opts.tailscale {
            Some(f) => f(args),
            None => Box::pin(run_tailscale(args)),
        };
        tokio::select! {
            biased;
            () = stop.cancelled() => Err("the run ended".into()),
            r = tokio::time::timeout(SERVE_COMMAND_TIMEOUT, call) => {
                r.unwrap_or_else(|_| Err("signal: killed (timed out)".into()))
            }
        }
    }

    /// `serveStatus`.
    async fn serve_status(&self, stop: Option<&Cancel>) -> Result<ServeConfig, String> {
        let out = self.tailscale(&["serve", "status", "--json"], stop).await?;
        if out.iter().all(u8::is_ascii_whitespace) {
            return Ok(ServeConfig::default());
        }
        parse_serve_status(&out)
            .ok_or_else(|| "tailscale serve status printed something GOAT cannot read".into())
    }

    /// `servesOwned`: the routes the file names (none when it is missing or does not read).
    pub(crate) fn serves_owned(core: &Core) -> Vec<ServeOwner> {
        let Ok(Some(v)) = core.home().read_json(SERVE_OWNER_FILE) else {
            return Vec::new();
        };
        let route = |r: &Value| -> Result<Option<ServeOwner>, goat2_pen_proto::strictjson::Error> {
            let f = Fields::of(r, &["port", "target"])?;
            let port = f.u64("port")?;
            let target = f.string("target")?;
            Ok(u16::try_from(port)
                .ok()
                .filter(|p| *p >= 1 && !target.is_empty())
                .map(|port| ServeOwner { port, target }))
        };
        Fields::of(&v, &["routes"])
            .and_then(|f| f.list("routes", route))
            .ok()
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect()
    }

    fn write_serves_owned(core: &Core, routes: &[ServeOwner]) -> Result<(), String> {
        if routes.is_empty() {
            return match core.home().remove(SERVE_OWNER_FILE) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        let list = routes
            .iter()
            .map(|o| {
                Value::Object(vec![
                    ("port".into(), Value::int(o.port)),
                    ("target".into(), Value::str(&o.target)),
                ])
            })
            .collect();
        let v = Value::Object(vec![("routes".into(), Value::Array(list))]);
        core.home()
            .write_json(SERVE_OWNER_FILE, &v, 0o600)
            .map_err(|e| e.to_string())
    }

    fn forget_serve_owned(core: &Core, o: &ServeOwner) {
        let kept: Vec<ServeOwner> = Self::serves_owned(core)
            .into_iter()
            .filter(|h| h != o)
            .collect();
        if let Err(e) = Self::write_serves_owned(core, &kept) {
            core.log(&format!("serve: {e}"));
        }
    }

    /// `settleServeOwned`: `o` stays named only while Tailscale holds exactly that route (or cannot be read).
    async fn settle_serve_owned(&self, core: &Core, o: &ServeOwner, stop: Option<&Cancel>) {
        if let Ok(cfg) = self.serve_status(stop).await
            && port_state(&cfg, o.port, &o.target) != PortState::Goat
        {
            Self::forget_serve_owned(core, o);
        }
    }

    /// `dropServeOwned`: removes the route `o` names while Tailscale still holds exactly it, then forgets `o`.
    async fn drop_serve_owned(&self, core: &Core, o: &ServeOwner, stop: Option<&Cancel>) {
        let cfg = match self.serve_status(stop).await {
            Ok(c) => c,
            Err(e) => {
                core.log(&format!(
                    "serve: cannot read tailscale serve status to remove port {}: {e}",
                    o.port
                ));
                return;
            }
        };
        if port_state(&cfg, o.port, &o.target) == PortState::Goat {
            let flag = format!("--tcp={}", o.port);
            if let Err(e) = self.tailscale(&["serve", &flag, "off"], None).await {
                core.log(&format!(
                    "serve: cannot remove the tailscale serve route on port {}: {e}",
                    o.port
                ));
                return;
            }
            core.log(&format!(
                "serve: removed the tailscale serve route on port {}",
                o.port
            ));
        }
        Self::forget_serve_owned(core, o);
    }

    /// `takeServeRoute`: GOAT's route in front of the loopback backend on `port`, under protect-existing,
    /// reject-new. The run's end is checked before every change; once a change is made the call finishes it.
    async fn take_serve_route(
        &self,
        core: &Core,
        run: &Cancel,
        port: u16,
    ) -> Result<ServeRoute, String> {
        let ended = || err_serve_unavailable("the run ended");
        let target = format!("127.0.0.1:{port}");
        let this = ServeOwner {
            port,
            target: target.clone(),
        };
        for old in Self::serves_owned(core) {
            if old != this {
                self.drop_serve_owned(core, &old, Some(run)).await;
            }
        }
        let cfg = self
            .serve_status(Some(run))
            .await
            .map_err(|e| err_serve_unavailable(&e))?;
        match port_state(&cfg, port, &target) {
            PortState::Goat => {
                let owned = Self::serves_owned(core).contains(&this);
                return Ok(ServeRoute {
                    port,
                    target,
                    owned,
                });
            }
            PortState::Taken => {
                Self::forget_serve_owned(core, &this);
                return Err(err_serve_taken(port));
            }
            PortState::Free => {}
        }
        if run.is_cancelled() || self.ended() {
            return Err(ended());
        }
        let mut routes = Self::serves_owned(core);
        if !routes.contains(&this) {
            routes.push(this.clone());
            Self::write_serves_owned(core, &routes)
                .map_err(|e| format!("cannot record the tailscale serve route: {e}"))?;
        }
        let flag = format!("--tcp={port}");
        let to = format!("tcp://{target}");
        // Reserved under `mu` with the stop's check: from here until the route is installed (`reconcile_served`) or
        // this call gives it up, a stop takes the transaction over and removes what it added, whatever becomes of
        // this call (cancelled, failed, or aborted with its control handler).
        let (done_tx, done) = watch::channel(false);
        {
            let mut st = self.lock();
            if st.stopping || run.is_cancelled() {
                drop(st);
                Self::forget_serve_owned(core, &this);
                return Err(ended());
            }
            st.adding = Some(Adding {
                owner: this.clone(),
                done,
            });
        }
        let _done = DoneOnDrop(done_tx);
        if let Err(e) = self
            .tailscale(&["serve", "--bg", &flag, &to], Some(run))
            .await
        {
            // Still reserved while it settles: a stop meanwhile ends this read and finishes the addition itself,
            // after this call is over, so one owner cleans up at a time.
            self.settle_serve_owned(core, &this, Some(run)).await;
            self.give_up_adding(&this);
            return Err(err_serve_unavailable(&e));
        }
        let cfg = match self.serve_status(Some(run)).await {
            Ok(c) => c,
            Err(e) => {
                // The route may be in place: it goes again when it is exactly GOAT's (the stop does it when it took
                // the transaction over); one Tailscale cannot be asked about stays named for the next start.
                // Still reserved while it compensates (see above).
                self.drop_serve_owned(core, &this, Some(run)).await;
                self.give_up_adding(&this);
                return Err(err_serve_unavailable(&e));
            }
        };
        match port_state(&cfg, port, &target) {
            // Still reserved: `reconcile_served` installs it under `mu` and ends the reservation.
            PortState::Goat => Ok(ServeRoute {
                port,
                target,
                owned: true,
            }),
            PortState::Taken => {
                self.give_up_adding(&this);
                Self::forget_serve_owned(core, &this);
                Err(err_serve_taken(port))
            }
            PortState::Free => {
                self.give_up_adding(&this);
                Self::forget_serve_owned(core, &this);
                Err(err_serve_unavailable(
                    "the route did not appear in tailscale serve status",
                ))
            }
        }
    }

    /// Ends this call's reservation when it is still its own; false when a stop took the transaction over.
    fn give_up_adding(&self, o: &ServeOwner) -> bool {
        let mut st = self.lock();
        if st.adding.as_ref().is_some_and(|a| &a.owner == o) {
            st.adding = None;
            return true;
        }
        false
    }

    /// The stop's sweep: every route `tailscale-serve.json` names goes while Tailscale holds exactly it (and is
    /// forgotten either way); one Tailscale cannot be asked about stays named for the next start.
    pub(crate) async fn drop_owned_routes(&self, core: &Core) {
        for o in Self::serves_owned(core) {
            self.drop_serve_owned(core, &o, None).await;
        }
    }

    /// The stop's side of an addition under way: waits until the call is over (its `--bg` returned, failed or was
    /// dropped), then removes the route when it is exactly GOAT's and forgets it (protect-existing).
    pub(crate) async fn finish_adding(&self, core: &Core, a: Adding) {
        let mut done = a.done;
        let _ = done.wait_for(|d| *d).await;
        self.drop_serve_owned(core, &a.owner, None).await;
    }

    /// Removes a route this node added (the stop's background task and `releaseServeLocked`).
    pub(crate) async fn release_route(&self, core: &Core, route: ServeRoute) {
        if route.owned {
            let o = ServeOwner {
                port: route.port,
                target: route.target,
            };
            let _ = tokio::time::timeout(
                2 * SERVE_COMMAND_TIMEOUT,
                self.drop_serve_owned(core, &o, None),
            )
            .await;
        }
    }

    /// `releaseServeLocked` (`op` held).
    pub(crate) async fn release_serve(&self, core: &Core) {
        let route = {
            let mut st = self.lock();
            st.front.clear();
            st.serve.take()
        };
        if let Some(r) = route {
            self.release_route(core, r).await;
        }
    }

    /// `dropStaleServe`: the routes an earlier run added and did not remove.
    pub(crate) async fn drop_stale_serve(&self, core: &Core, run: &Cancel) {
        let owned = Self::serves_owned(core);
        if owned.is_empty() {
            return;
        }
        let all = async {
            for o in &owned {
                self.drop_serve_owned(core, o, Some(run)).await;
            }
        };
        let _ = tokio::time::timeout(2 * SERVE_COMMAND_TIMEOUT, all).await;
    }

    /// `reconcileServedLocked` (`op` held): one loopback backend at the direct port behind GOAT's route on the
    /// Tailscale addresses; a refused or failed route closes the listener and reports why.
    pub(crate) async fn reconcile_served(
        self: &Arc<Self>,
        core: &Arc<Core>,
        run: &Cancel,
        port: &str,
        want: &[IpAddr],
    ) -> bool {
        let (running, route, before) = {
            let st = self.lock();
            (!st.listeners.is_empty(), st.serve.clone(), st.front.clone())
        };
        let mut changed = false;
        if !running {
            if run.is_cancelled() || !self.open(core, run, &format!("127.0.0.1:{port}"), true) {
                return false;
            }
            changed = true;
        }
        let Some(backend) = self.backend().first().copied() else {
            return changed;
        };
        let now = (core.settings().now)();
        let taken = match route {
            Some(_) => None,
            None => match self.take_serve_route(core, run, backend.port()).await {
                Ok(r) => Some(r),
                Err(e) => {
                    core.log(&format!("direct: {e}"));
                    self.close_direct(core).await;
                    let mut st = self.lock();
                    // A run that ended reports nothing: the stop already set the board.
                    if !run.is_cancelled() && !st.stopping {
                        st.fail(&e, "");
                    }
                    st.serve_checked = Some(now);
                    return true;
                }
            },
        };
        // Checked and installed under one lock with the stop, which takes the route it finds: a route that comes
        // back after the run ended (shutdown, fail-closed, a revoke of this node) is never installed, and goes again.
        let late = {
            let mut st = self.lock();
            if st.stopping || run.is_cancelled() {
                Some(taken)
            } else {
                if let Some(r) = taken {
                    core.log(&format!(
                        "direct: tailscale serve forwards TCP port {} to {}",
                        r.port, r.target
                    ));
                    st.adding = None;
                    st.serve = Some(r);
                    st.serve_checked = Some(now);
                }
                st.front = want.to_vec();
                st.tailnet = want.to_vec();
                if want.is_empty() {
                    st.fail(ERR_NO_TAILNET, ERR_CODE_NO_TAILNET);
                } else {
                    st.fail("", "");
                }
                None
            }
        };
        if late.is_some() {
            // The run ended before the route was installed: the stop owns every route this node named (a new
            // addition and a reused one alike) and removes it, so nothing is removed here twice.
            return true;
        }
        changed || before != want
    }

    /// `recheckServeLocked` (`op` held): a route someone removed or replaced since is dropped (never removed here)
    /// and the backend reconciled again.
    async fn recheck_serve(self: &Arc<Self>, core: &Arc<Core>, run: &Cancel) -> bool {
        let now = (core.settings().now)();
        let route = {
            let mut st = self.lock();
            let due = st.serve.is_some()
                && st
                    .serve_checked
                    .is_none_or(|c| now.duration_since(c).unwrap_or_default() >= SERVE_RECHECK);
            if !due {
                return false;
            }
            st.serve_checked = Some(now);
            st.serve.clone()
        };
        let Some(route) = route else {
            return false;
        };
        match self.serve_status(Some(run)).await {
            Ok(cfg) if port_state(&cfg, route.port, &route.target) != PortState::Goat => {}
            _ => return false,
        }
        core.log(&format!(
            "direct: the tailscale serve route on port {} changed outside GOAT",
            route.port
        ));
        if route.owned {
            Self::forget_serve_owned(
                core,
                &ServeOwner {
                    port: route.port,
                    target: route.target,
                },
            );
        }
        let settled = {
            let mut st = self.lock();
            st.serve = None;
            st.front.clear();
            st.tailnet.clone()
        };
        let port = route.port.to_string();
        self.reconcile_served(core, run, &port, &settled).await;
        true
    }

    /// `tailnetServeStep`: the watcher's serve pass on Windows; true when it ends the step.
    pub(crate) async fn tailnet_serve_step(
        self: &Arc<Self>,
        core: &Arc<Core>,
        stop: &Cancel,
    ) -> bool {
        let op = self.op.lock().await;
        let (run, stopping, mode) = self.run_state();
        let (route, checked) = {
            let st = self.lock();
            (st.serve.is_some(), st.serve_checked)
        };
        let Some(run) = run.filter(|_| {
            !stop.is_cancelled() && !stopping && mode == crate::runtime::direct::MODE_TAILNET
        }) else {
            return true;
        };
        if !route {
            let now = (core.settings().now)();
            return checked
                .is_some_and(|c| now.duration_since(c).unwrap_or_default() < SERVE_RECHECK);
        }
        let changed = self.recheck_serve(core, &run).await;
        if changed {
            self.kick_addrs(core, &run);
        }
        drop(op);
        if changed {
            self.report(core);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(s: &str) -> ServeConfig {
        parse_serve_status(s.as_bytes()).unwrap()
    }

    #[test]
    fn port_states_protect_what_goat_did_not_add() {
        let t = "127.0.0.1:47021";
        let st = |s: &str| port_state(&cfg(s), 47021, t);
        assert_eq!(st("null"), PortState::Free);
        assert_eq!(st("{}"), PortState::Free);
        assert_eq!(st(r#"{"TCP":{"47021":null}}"#), PortState::Free);
        assert_eq!(
            st(r#"{"TCP":{"47021":{"TCPForward":"127.0.0.1:47021","Extra":1}}}"#),
            PortState::Goat
        );
        assert_eq!(
            st(r#"{"TCP":{"47021":{"TCPForward":"127.0.0.1:47021","ProxyProtocol":1}}}"#),
            PortState::Taken
        );
        assert_eq!(st(r#"{"TCP":{"47021":{"HTTPS":true}}}"#), PortState::Taken);
        assert_eq!(st(r#"{"Web":{"host.ts.net:47021":{}}}"#), PortState::Taken);
        assert_eq!(
            st(r#"{"AllowFunnel":{"host.ts.net:47021":true}}"#),
            PortState::Taken
        );
        assert_eq!(
            st(r#"{"Foreground":{"x":{"TCP":{"47021":{}}}}}"#),
            PortState::Taken
        );
        assert_eq!(st(r#"{"Foreground":{"x":null}}"#), PortState::Free);
        assert_eq!(
            st(r#"{"Services":{"svc:a":{"TCP":{"47021":null}}}}"#),
            PortState::Taken
        );
        assert_eq!(st(r#"{"TCP":{"443":{"HTTPS":true}}}"#), PortState::Free);
    }

    #[test]
    fn a_malformed_status_is_refused_not_read_as_free() {
        for bad in [
            r#"{"TCP":{"47021":{"HTTPS":"yes"}}}"#,
            r#"{"TCP":[]}"#,
            r#"{"TCP":{"47021":[]}}"#,
            r#"{"Services":{"svc:a":{"TCP":{"47021":[]}}}}"#,
            r#"{"Foreground":{"x":[]}}"#,
            r#"{"AllowFunnel":{"h:47021":1}}"#,
            r#"[]"#,
        ] {
            assert!(parse_serve_status(bad.as_bytes()).is_none(), "{bad}");
        }
    }
}
