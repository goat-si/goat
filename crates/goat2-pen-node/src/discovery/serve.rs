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
use serde_json::Value as J;
use tokio::io::{AsyncRead, AsyncReadExt as _};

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

fn obj(v: Option<&J>) -> Vec<(&String, &J)> {
    v.and_then(J::as_object)
        .map(|m| m.iter().collect())
        .unwrap_or_default()
}

/// `portState` over `tailscale serve status --json` (`ipn.ServeConfig`).
pub(crate) fn port_state(c: &J, port: u16, target: &str) -> PortState {
    if c.is_null() {
        return PortState::Free;
    }
    let p = port.to_string();
    for (_, svc) in obj(c.get("Services")) {
        if obj(svc.get("TCP")).iter().any(|(k, _)| **k == p)
            || obj(svc.get("Web"))
                .iter()
                .any(|(k, _)| host_port_on(k, port))
        {
            return PortState::Taken;
        }
    }
    if obj(c.get("Foreground"))
        .iter()
        .any(|(_, fg)| port_state(fg, port, "") != PortState::Free)
        || obj(c.get("Web")).iter().any(|(k, _)| host_port_on(k, port))
        || obj(c.get("AllowFunnel"))
            .iter()
            .any(|(k, on)| on.as_bool() == Some(true) && host_port_on(k, port))
    {
        return PortState::Taken;
    }
    let Some(h) = c
        .get("TCP")
        .and_then(|t| t.get(&p))
        .filter(|h| !h.is_null())
    else {
        return PortState::Free;
    };
    let b = |k: &str| h.get(k).and_then(J::as_bool).unwrap_or(false);
    let s = |k: &str| h.get(k).and_then(J::as_str).unwrap_or("");
    let proxy = h.get("ProxyProtocol").and_then(J::as_i64).unwrap_or(0);
    if !target.is_empty()
        && !b("HTTPS")
        && !b("HTTP")
        && s("TCPForward") == target
        && s("TerminateTLS").is_empty()
        && proxy == 0
    {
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
    async fn tailscale(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        let call = match &self.opts.tailscale {
            Some(f) => f(args),
            None => Box::pin(run_tailscale(args)),
        };
        tokio::time::timeout(SERVE_COMMAND_TIMEOUT, call)
            .await
            .unwrap_or_else(|_| Err("signal: killed (timed out)".into()))
    }

    /// `serveStatus`.
    async fn serve_status(&self) -> Result<J, String> {
        let out = self.tailscale(&["serve", "status", "--json"]).await?;
        if out.iter().all(u8::is_ascii_whitespace) {
            return Ok(J::Null);
        }
        match serde_json::from_slice::<J>(&out) {
            Ok(v) if v.is_object() || v.is_null() => Ok(v),
            _ => Err("tailscale serve status printed something GOAT cannot read".into()),
        }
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
    async fn settle_serve_owned(&self, core: &Core, o: &ServeOwner) {
        if let Ok(cfg) = self.serve_status().await
            && port_state(&cfg, o.port, &o.target) != PortState::Goat
        {
            Self::forget_serve_owned(core, o);
        }
    }

    /// `dropServeOwned`: removes the route `o` names while Tailscale still holds exactly it, then forgets `o`.
    async fn drop_serve_owned(&self, core: &Core, o: &ServeOwner) {
        let cfg = match self.serve_status().await {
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
            if let Err(e) = self.tailscale(&["serve", &flag, "off"]).await {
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
    /// reject-new.
    async fn take_serve_route(&self, core: &Core, port: u16) -> Result<ServeRoute, String> {
        let target = format!("127.0.0.1:{port}");
        let this = ServeOwner {
            port,
            target: target.clone(),
        };
        for old in Self::serves_owned(core) {
            if old != this {
                self.drop_serve_owned(core, &old).await;
            }
        }
        let cfg = self
            .serve_status()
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
        let mut routes = Self::serves_owned(core);
        if !routes.contains(&this) {
            routes.push(this.clone());
            Self::write_serves_owned(core, &routes)
                .map_err(|e| format!("cannot record the tailscale serve route: {e}"))?;
        }
        let flag = format!("--tcp={port}");
        let to = format!("tcp://{target}");
        if let Err(e) = self.tailscale(&["serve", "--bg", &flag, &to]).await {
            self.settle_serve_owned(core, &this).await;
            return Err(err_serve_unavailable(&e));
        }
        let cfg = self
            .serve_status()
            .await
            .map_err(|e| err_serve_unavailable(&e))?;
        match port_state(&cfg, port, &target) {
            PortState::Goat => Ok(ServeRoute {
                port,
                target,
                owned: true,
            }),
            PortState::Taken => {
                Self::forget_serve_owned(core, &this);
                Err(err_serve_taken(port))
            }
            PortState::Free => {
                Self::forget_serve_owned(core, &this);
                Err(err_serve_unavailable(
                    "the route did not appear in tailscale serve status",
                ))
            }
        }
    }

    /// Removes a route this node added (the stop's background task and `releaseServeLocked`).
    pub(crate) async fn release_route(&self, core: &Core, route: ServeRoute) {
        if route.owned {
            let o = ServeOwner {
                port: route.port,
                target: route.target,
            };
            let _ =
                tokio::time::timeout(2 * SERVE_COMMAND_TIMEOUT, self.drop_serve_owned(core, &o))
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
    pub(crate) async fn drop_stale_serve(&self, core: &Core) {
        let owned = Self::serves_owned(core);
        if owned.is_empty() {
            return;
        }
        let all = async {
            for o in &owned {
                self.drop_serve_owned(core, o).await;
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
            if !self.open(core, run, &format!("127.0.0.1:{port}"), true) {
                return false;
            }
            changed = true;
        }
        let Some(backend) = self.backend().first().copied() else {
            return changed;
        };
        if route.is_none() {
            match self.take_serve_route(core, backend.port()).await {
                Ok(r) if run.is_cancelled() || self.lock().stopping => {
                    // The run ended (shutdown or fail-closed) while Tailscale was asked: nothing may front a
                    // listener that is gone, so the route this call added goes again.
                    self.release_route(core, r).await;
                    return true;
                }
                Ok(r) => {
                    core.log(&format!(
                        "direct: tailscale serve forwards TCP port {} to {}",
                        r.port, r.target
                    ));
                    let mut st = self.lock();
                    st.serve = Some(r);
                    st.serve_checked = Some((core.settings().now)());
                }
                Err(e) => {
                    core.log(&format!("direct: {e}"));
                    self.close_direct(core).await;
                    let mut st = self.lock();
                    st.fail(&e, "");
                    st.serve_checked = Some((core.settings().now)());
                    return true;
                }
            }
        }
        let mut st = self.lock();
        st.front = want.to_vec();
        st.tailnet = want.to_vec();
        if want.is_empty() {
            st.fail(ERR_NO_TAILNET, ERR_CODE_NO_TAILNET);
        } else {
            st.fail("", "");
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
        match self.serve_status().await {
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

    #[test]
    fn port_states_protect_what_goat_did_not_add() {
        let t = "127.0.0.1:47021";
        let cfg = |s: &str| serde_json::from_str::<J>(s).unwrap();
        assert_eq!(port_state(&J::Null, 47021, t), PortState::Free);
        assert_eq!(port_state(&cfg("{}"), 47021, t), PortState::Free);
        assert_eq!(
            port_state(
                &cfg(r#"{"TCP":{"47021":{"TCPForward":"127.0.0.1:47021"}}}"#),
                47021,
                t
            ),
            PortState::Goat
        );
        assert_eq!(
            port_state(
                &cfg(r#"{"TCP":{"47021":{"TCPForward":"127.0.0.1:47021","ProxyProtocol":1}}}"#),
                47021,
                t
            ),
            PortState::Taken
        );
        assert_eq!(
            port_state(&cfg(r#"{"TCP":{"47021":{"HTTPS":true}}}"#), 47021, t),
            PortState::Taken
        );
        assert_eq!(
            port_state(&cfg(r#"{"Web":{"host.ts.net:47021":{}}}"#), 47021, t),
            PortState::Taken
        );
        assert_eq!(
            port_state(
                &cfg(r#"{"AllowFunnel":{"host.ts.net:47021":true}}"#),
                47021,
                t
            ),
            PortState::Taken
        );
        assert_eq!(
            port_state(
                &cfg(r#"{"Foreground":{"x":{"TCP":{"47021":{}}}}}"#),
                47021,
                t
            ),
            PortState::Taken
        );
        assert_eq!(
            port_state(
                &cfg(r#"{"Services":{"svc:a":{"TCP":{"47021":{}}}}}"#),
                47021,
                t
            ),
            PortState::Taken
        );
        assert_eq!(
            port_state(&cfg(r#"{"TCP":{"443":{"HTTPS":true}}}"#), 47021, t),
            PortState::Free
        );
    }
}
