//! The launcher's network helper: a process outside the sandbox that serves the egress proxy and forwards named
//! loopback ports.
//!
//! The launcher becomes the program with "exec", so nothing of it stays behind to serve a proxy. Before it puts
//! the sandbox up it therefore forks this helper, twice, so that the program never finds a child it did not
//! start (a program that waits for all its children would hang). The launcher has one thread, so the forked copy
//! may go on without exec. The helper:
//! - closes every descriptor but its own and points 0-2 at /dev/null: the host waits for the end of the
//!   program's output and of the launcher's status pipe,
//! - stays in the program's process group, so a signal to the group ends it too,
//! - leaves when the program exits, after at most [DRAIN] for connections that are still open.
//!
//! Without the helper the program has no network. Losing it can only close things.

mod watch;

#[cfg(target_os = "linux")]
pub(crate) mod linux_net;

use std::collections::BTreeMap;
use std::io;
use std::net::TcpListener;
use std::os::fd::RawFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::egress_fence::MANAGED_EGRESS_PROXY_KEYS;
use crate::egress_proxy::{EgressRules, ProxyServer, ProxyToken};
use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy};
use watch::ExitWatch;

const STAGE: &str = "network_helper";
/// How long the launcher waits for the helper before it refuses the launch.
const READY: Duration = Duration::from_secs(10);
const DRAIN: Duration = Duration::from_secs(1);

pub(crate) fn failed(detail: impl std::fmt::Display) -> SandboxError {
    SandboxError::EnforcementFailed {
        stage: STAGE,
        detail: detail.to_string(),
    }
}

/// The proxy's half of an allowlist launch.
struct Egress {
    server: Arc<ProxyServer>,
    token: ProxyToken,
}

impl Egress {
    fn for_policy(network: &NetworkPolicy) -> Result<Option<Self>, SandboxError> {
        if !matches!(network, NetworkPolicy::Allowlist { .. }) {
            return Ok(None);
        }
        let token = ProxyToken::random()?;
        let server = ProxyServer::new(EgressRules::from_policy(network)?, token.clone());
        Ok(Some(Self { server, token }))
    }

    /// Point every proxy variable of the program at the proxy.
    fn set_environment(&self, port: u16, environment: &mut BTreeMap<String, String>) {
        for key in MANAGED_EGRESS_PROXY_KEYS {
            environment.insert((*key).to_owned(), self.token.url(port));
        }
    }
}

/// Start the helper where "policy" needs one, and return the policy the operating system has to enforce.
/// Call it with the program's final environment, before resource limits and before the sandbox.
#[cfg(target_os = "macos")]
pub fn start(
    policy: &SandboxPolicy,
    environment: &mut BTreeMap<String, String>,
) -> Result<SandboxPolicy, SandboxError> {
    use std::os::fd::AsRawFd;

    let Some(egress) = Egress::for_policy(&policy.network)? else {
        return Ok(policy.clone());
    };
    let listeners = crate::egress_proxy::bind_loopback_pair().map_err(failed)?;
    let port = listeners
        .first()
        .ok_or_else(|| failed("no loopback listener"))?
        .local_addr()
        .map_err(failed)?
        .port();
    let watch = ExitWatch::prepare().map_err(failed)?;
    let keep: Vec<RawFd> = listeners.iter().map(AsRawFd::as_raw_fd).collect();
    let server = Arc::clone(&egress.server);
    fork_detached(&keep, || {
        // Registered before the first answer, so the launcher only goes on once its exit is watched.
        let watch = watch.arm()?;
        serve_proxy(&server, listeners)?;
        watch.wait();
        server.revoke();
        drain(&|| server.active());
        Ok(())
    })?;
    // The launcher's copies of the listeners closed with the closure: a dead helper refuses, not hangs.
    wait_until_served(port)?;
    egress.set_environment(port, environment);
    policy.with_egress_proxy(port)
}

/// Ask the proxy something it answers without a lookup.
#[cfg(target_os = "macos")]
fn wait_until_served(port: u16) -> Result<(), SandboxError> {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};

    let ask = || -> io::Result<Vec<u8>> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, READY)?;
        stream.set_read_timeout(Some(READY))?;
        stream.write_all(b"CONNECT ready.invalid:1 HTTP/1.1\r\n\r\n")?;
        let mut answer = vec![0; 12];
        stream.read_exact(&mut answer)?;
        Ok(answer)
    };
    match ask() {
        Ok(answer) if answer == b"HTTP/1.1 407" => Ok(()),
        Ok(_) => Err(failed("something else answers on the proxy's port")),
        Err(error) => Err(failed(format!("the proxy did not start: {error}"))),
    }
}

/// See the macOS version. The launcher itself moves into a private network namespace here, which has only a
/// loopback interface, and hands the listeners it opens there to the helper.
#[cfg(target_os = "linux")]
pub fn start(
    policy: &SandboxPolicy,
    environment: &mut BTreeMap<String, String>,
) -> Result<SandboxPolicy, SandboxError> {
    if !crate::linux::needs_private_network(&policy.network) {
        return Ok(policy.clone());
    }
    let mut link = fork_linux(policy, environment, linux_net::Listeners::FromLauncher)?;
    linux_net::enter_private_network()?;
    let listeners = linux_net::bind_loopback(&linux_net::ports(&policy.network), false)?;
    linux_net::send_listeners(&link, &listeners)?;
    linux_net::wait_for_ready(&mut link)?;
    Ok(policy.clone())
}

/// Start the helper for a Bubblewrap launch. Bubblewrap makes the network namespace itself, so the helper
/// opens the listeners inside it and only then lets the program start.
#[cfg(target_os = "linux")]
pub fn start_for_bwrap(
    policy: &SandboxPolicy,
    environment: &mut BTreeMap<String, String>,
) -> Result<Option<linux_net::BwrapGate>, SandboxError> {
    if !crate::linux::bwrap::needs_gate(&policy.network) {
        return Ok(None);
    }
    let (gate, helper_side) = linux_net::bwrap_gate()?;
    fork_linux(
        policy,
        environment,
        linux_net::Listeners::InsideBwrap(helper_side),
    )?;
    Ok(Some(gate))
}

#[cfg(target_os = "linux")]
fn fork_linux(
    policy: &SandboxPolicy,
    environment: &mut BTreeMap<String, String>,
    source: linux_net::Listeners,
) -> Result<std::os::unix::net::UnixStream, SandboxError> {
    use std::io::Write;
    use std::os::fd::AsRawFd;

    let egress = Egress::for_policy(&policy.network)?;
    let ports = linux_net::ports(&policy.network);
    if let Some(egress) = &egress {
        egress.set_environment(linux_net::PROXY_PORT, environment);
    }
    let watch = ExitWatch::prepare().map_err(failed)?;
    let (launcher_end, mut helper_end) = linux_net::link()?;
    let mut keep = vec![helper_end.as_raw_fd()];
    keep.extend(watch.descriptor());
    keep.extend(source.descriptors());
    fork_detached(&keep, move || {
        let watch = watch.arm()?;
        let (listeners, release) = source.collect(&helper_end, &ports, &watch)?;
        // After the last look into /proc, which this makes unreadable for the user's other processes.
        // SAFETY: prctl with integer arguments only.
        unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
        let forwarder = linux_net::Forwarder::new();
        match &egress {
            Some(egress) => serve_proxy(&egress.server, listeners)?,
            None => forwarder.serve(listeners)?,
        }
        match release {
            Some(gate) => gate.open()?,
            None => helper_end.write_all(b"1")?,
        }
        drop(helper_end);
        watch.wait();
        if let Some(egress) = &egress {
            egress.server.revoke();
        }
        drain(&|| forwarder.active() + egress.as_ref().map_or(0, |egress| egress.server.active()));
        Ok(())
    })?;
    Ok(launcher_end)
}

fn serve_proxy(server: &Arc<ProxyServer>, listeners: Vec<TcpListener>) -> io::Result<()> {
    for listener in listeners {
        let server = Arc::clone(server);
        std::thread::Builder::new().spawn(move || server.serve(&listener))?;
    }
    Ok(())
}

fn drain(active: &dyn Fn() -> usize) {
    let until = Instant::now() + DRAIN;
    // A connection the program made last may still wait to be accepted.
    std::thread::sleep(Duration::from_millis(20));
    while active() > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Run "body" in a process that is no child of this one. "keep" are the descriptors it needs. Its result is
/// only an exit code nobody reads: whoever needs it to be ready has to ask it.
fn fork_detached(
    keep: &[RawFd],
    body: impl FnOnce() -> Result<(), Box<dyn std::error::Error>>,
) -> Result<(), SandboxError> {
    // SAFETY: the launcher has one thread, so the copy is complete and may use everything.
    let first = unsafe { libc::fork() };
    if first < 0 {
        return Err(failed(format!(
            "cannot fork: {}",
            io::Error::last_os_error()
        )));
    }
    if first == 0 {
        // SAFETY: as above. The process in between ends at once and leaves the second to init.
        match unsafe { libc::fork() } {
            0 => {
                let done = settle(keep).map_err(Into::into).and_then(|()| body());
                // SAFETY: ends this process without running the launcher's exit handlers.
                unsafe { libc::_exit(i32::from(done.is_err())) }
            }
            // SAFETY: as above.
            second => unsafe { libc::_exit(i32::from(second < 0)) },
        }
    }
    let mut status = 0;
    loop {
        // SAFETY: waits for the child made above.
        if unsafe { libc::waitpid(first, &mut status, 0) } == first {
            break;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(failed(format!("waiting for the fork: {error}")));
        }
    }
    if status == 0 {
        Ok(())
    } else {
        Err(failed("cannot fork a second time"))
    }
}

/// Let go of everything that belongs to the launcher.
fn settle(keep: &[RawFd]) -> Result<(), SandboxError> {
    crate::limits::close_fds_except(keep)?;
    // SAFETY: plain calls on constant strings and descriptors of this process.
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
        if null < 0 || (0..3).any(|fd| libc::dup2(null, fd) < 0) {
            return Err(failed("cannot detach from the program's output"));
        }
        libc::close(null);
        // Neither a dump of this process nor a folder it stands in may outlive the launch.
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        libc::chdir(c"/".as_ptr());
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        let mut files = none;
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut files) == 0 && files.rlim_cur < 1024 {
            files.rlim_cur = files.rlim_max.min(1024);
            libc::setrlimit(libc::RLIMIT_NOFILE, &files);
        }
    }
    Ok(())
}
