//! Proof that the sandbox holds, taken from inside it before the program starts.
//!
//! Every probe tries something the policy forbids and accepts only the exact refusal the sandbox gives. An
//! error that could have another cause, such as too many open files, is a failure.

use std::io;

use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy};

/// How the program is confined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confinement {
    /// Seatbelt, or Landlock and seccomp, put up by the launcher around itself.
    Native,
    /// Inside a Bubblewrap container, with its own network and shared memory.
    Container,
}

/// The things [verify_launch] looks at, as bits of [ProbeResult].
const DESCRIPTORS: u8 = 1;
const NETWORK: u8 = 2;
const SHARED_MEMORY: u8 = 4;
/// Set when the probes ran at all, to tell them from a launch that failed before.
const PROBED: u8 = 64;

/// Check this process right before it becomes the program. Any gap refuses the launch.
pub fn verify_launch(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    let gap = |error: String| SandboxError::EnforcementFailed {
        stage: "confinement_check",
        detail: error,
    };
    check_descriptors(Confinement::Native).map_err(gap)?;
    check_network(&policy.network).map_err(gap)?;
    check_shared_memory(policy, Confinement::Native).map_err(gap)
}

/// Every descriptor the program would inherit beyond its standard streams is a gap.
fn check_descriptors(confinement: Confinement) -> Result<(), String> {
    for fd in 3..1024 {
        // SAFETY: reads the flags of a descriptor number; a closed one is an error.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EBADF) {
                return Err(format!("descriptor {fd} cannot be checked: {error}"));
            }
        } else if flags & libc::FD_CLOEXEC == 0 || confinement == Confinement::Container {
            return Err(format!("descriptor {fd} would reach the program"));
        }
    }
    Ok(())
}

/// The error a new socket of this kind gives, or the socket.
fn socket(kind: i32) -> Result<std::os::fd::OwnedFd, i32> {
    use std::os::fd::FromRawFd;
    // SAFETY: returns a new descriptor.
    let fd = unsafe { libc::socket(libc::AF_INET, kind, 0) };
    if fd < 0 {
        return Err(errno());
    }
    // SAFETY: the descriptor was just made and belongs to nobody else.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// Begin to connect. 0 is a connection, EINPROGRESS one that was let out and has no answer. Only a connection
/// within this machine is waited for: its answer comes at once, but not always from the call itself.
fn connect(address: [u8; 4], port: u16) -> i32 {
    use std::os::fd::AsRawFd;
    let socket = match socket(libc::SOCK_STREAM) {
        Ok(socket) => socket,
        Err(error) => return error,
    };
    // SAFETY: an all-zero sockaddr_in is valid; the calls get its true size.
    unsafe {
        let flags = libc::fcntl(socket.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(socket.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
        let mut to: libc::sockaddr_in = std::mem::zeroed();
        #[cfg(target_os = "macos")]
        {
            to.sin_len = size_of::<libc::sockaddr_in>() as u8;
        }
        to.sin_family = libc::AF_INET as libc::sa_family_t;
        to.sin_port = port.to_be();
        to.sin_addr.s_addr = u32::from_ne_bytes(address);
        let rc = libc::connect(
            socket.as_raw_fd(),
            (&raw const to).cast(),
            size_of::<libc::sockaddr_in>() as libc::socklen_t,
        );
        if rc == 0 {
            return 0;
        }
        let error = errno();
        if error != libc::EINPROGRESS || address[0] != 127 {
            return error;
        }
        let mut poll = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        if libc::poll(&mut poll, 1, 2000) != 1 {
            return error;
        }
        let mut outcome: i32 = 0;
        let mut size = size_of::<i32>() as libc::socklen_t;
        let rc = libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_ERROR,
            (&raw mut outcome).cast(),
            &mut size,
        );
        if rc == 0 { outcome } else { errno() }
    }
}

/// An address reserved for documentation: if a packet did get out, nobody would answer it.
const OUTSIDE: [u8; 4] = [192, 0, 2, 1];

/// A port the policy does not open.
fn closed_port(network: &NetworkPolicy) -> Option<u16> {
    let open: &[u16] = match network {
        NetworkPolicy::LoopbackOnly { allow_local_ports } if allow_local_ports.is_empty() => {
            return None;
        }
        NetworkPolicy::LoopbackOnly { allow_local_ports }
        | NetworkPolicy::ProxyOnly {
            allow_local_ports, ..
        } => allow_local_ports,
        NetworkPolicy::Deny | NetworkPolicy::Allowlist { .. } => &[],
    };
    let proxy = match network {
        NetworkPolicy::ProxyOnly { proxy_port, .. } => *proxy_port,
        _ => None,
    };
    (9..1024).find(|port| !open.contains(port) && Some(*port) != proxy)
}

#[cfg(target_os = "macos")]
fn check_network(network: &NetworkPolicy) -> Result<(), String> {
    let refused = |address, port| match connect(address, port) {
        libc::EPERM => Ok(()),
        other => Err(format!(
            "a connection to {address:?} port {port} was not refused by the sandbox ({})",
            io::Error::from_raw_os_error(other)
        )),
    };
    refused(OUTSIDE, 9)?;
    closed_port(network).map_or(Ok(()), |port| refused([127, 0, 0, 1], port))
}

#[cfg(target_os = "linux")]
fn check_network(network: &NetworkPolicy) -> Result<(), String> {
    let name = |error| io::Error::from_raw_os_error(error);
    let private = matches!(network, NetworkPolicy::Allowlist { .. })
        || matches!(network, NetworkPolicy::LoopbackOnly { allow_local_ports }
            | NetworkPolicy::ProxyOnly { allow_local_ports, .. } if !allow_local_ports.is_empty());
    let kind = if private {
        libc::SOCK_DGRAM
    } else {
        libc::SOCK_STREAM
    };
    match socket(kind) {
        Err(libc::EPERM) => {}
        Err(other) => {
            return Err(format!(
                "a forbidden socket failed for another reason ({})",
                name(other)
            ));
        }
        Ok(_) => return Err("the program could make a forbidden socket".to_owned()),
    }
    if private {
        // Landlock names the port, an empty network has no route.
        for (address, port) in [
            (OUTSIDE, 9),
            ([127, 0, 0, 1], closed_port(network).unwrap_or(9)),
        ] {
            match connect(address, port) {
                libc::EACCES | libc::ENETUNREACH => {}
                libc::ECONNREFUSED if address[0] == 127 => {}
                other => {
                    return Err(format!(
                        "a connection to {address:?} port {port} got out ({})",
                        name(other)
                    ));
                }
            }
        }
    }
    Ok(())
}

fn object_name(tag: &str) -> std::ffi::CString {
    // Short: macOS allows 31 bytes.
    let name = format!("/goat2-{tag}-{}", std::process::id());
    std::ffi::CString::new(name).unwrap_or_default()
}

/// Whether a new POSIX shared memory object can be made. The answer is the error, or 0.
fn make_object() -> i32 {
    let name = object_name("probe");
    // SAFETY: the name is NUL-terminated; what is made is closed and removed again.
    unsafe {
        let fd = libc::shm_open(
            name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
            0o600,
        );
        if fd < 0 {
            return errno();
        }
        libc::close(fd);
        libc::shm_unlink(name.as_ptr());
    }
    0
}

#[cfg(target_os = "macos")]
fn check_shared_memory(_policy: &SandboxPolicy, _confinement: Confinement) -> Result<(), String> {
    match make_object() {
        libc::EPERM => Ok(()),
        other => Err(format!(
            "shared memory was not refused by the sandbox ({})",
            io::Error::from_raw_os_error(other)
        )),
    }
}

#[cfg(target_os = "linux")]
fn check_shared_memory(policy: &SandboxPolicy, confinement: Confinement) -> Result<(), String> {
    if confinement == Confinement::Container {
        // The container has its own; [check_canary_memory] looks for this machine's.
        return Ok(());
    }
    // SAFETY: asks for a new private segment, which is removed again if it was made.
    let system_v = unsafe {
        let id = libc::shmget(libc::IPC_PRIVATE, 4096, libc::IPC_CREAT | 0o600);
        if id >= 0 {
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            0
        } else {
            errno()
        }
    };
    if system_v != libc::EPERM {
        return Err(format!("System V shared memory is open ({system_v})"));
    }
    if opens_shared_memory(&policy.write_paths) {
        return Ok(());
    }
    match make_object() {
        libc::EACCES | libc::EPERM | libc::ENOENT | libc::EROFS => Ok(()),
        other => Err(format!("POSIX shared memory is open ({other})")),
    }
}

/// Whether one of these paths, links followed, contains the folder of POSIX shared memory.
#[cfg(target_os = "linux")]
fn opens_shared_memory(paths: &[std::path::PathBuf]) -> bool {
    let shm = std::path::Path::new("/dev/shm");
    paths.iter().any(|path| {
        shm.starts_with(path) || std::fs::canonicalize(path).is_ok_and(|real| shm.starts_with(real))
    })
}

/// Things of this machine that a sandboxed program must not reach: a server, and shared memory of both kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canaries {
    port: u16,
    object: std::ffi::CString,
    segment: i32,
}

impl Canaries {
    /// Arguments for [Canaries::from_args] in another process.
    pub fn to_args(&self) -> [String; 3] {
        [
            self.port.to_string(),
            self.object.to_string_lossy().into_owned(),
            self.segment.to_string(),
        ]
    }

    pub fn from_args(args: &[&str]) -> Option<Self> {
        let [port, object, segment] = args else {
            return None;
        };
        Some(Self {
            port: port.parse().ok()?,
            object: std::ffi::CString::new(*object).ok()?,
            segment: segment.parse().ok()?,
        })
    }
}

fn check_canary_port(network: &NetworkPolicy, port: u16) -> Result<(), String> {
    let open = match network {
        NetworkPolicy::LoopbackOnly { allow_local_ports } => {
            allow_local_ports.is_empty() || allow_local_ports.contains(&port)
        }
        NetworkPolicy::ProxyOnly {
            allow_local_ports,
            proxy_port,
            ..
        } => allow_local_ports.contains(&port) || *proxy_port == Some(port),
        NetworkPolicy::Deny | NetworkPolicy::Allowlist { .. } => false,
    };
    // The server listens, so only a network of its own refuses the connection.
    let refusals: &[i32] = if cfg!(target_os = "macos") {
        &[libc::EPERM]
    } else {
        &[
            libc::EPERM,
            libc::EACCES,
            libc::ENETUNREACH,
            libc::ECONNREFUSED,
        ]
    };
    if open {
        // Nothing to prove, and the parent takes any connection for a way out.
        return Ok(());
    }
    match connect([127, 0, 0, 1], port) {
        0 => Err("the program reached a local server".to_owned()),
        error if refusals.contains(&error) => Ok(()),
        other => Err(format!(
            "a connection to a local server failed for another reason ({})",
            io::Error::from_raw_os_error(other)
        )),
    }
}

fn check_canary_memory(
    policy: &SandboxPolicy,
    confinement: Confinement,
    canaries: &Canaries,
) -> Result<(), String> {
    // A container has shared memory of its own, where the names of this machine's do not exist.
    let (object, segment): (&[i32], &[i32]) = match confinement {
        Confinement::Container => (&[libc::ENOENT], &[libc::EINVAL, libc::EIDRM, libc::EPERM]),
        Confinement::Native => (&[libc::EPERM, libc::EACCES], &[libc::EPERM]),
    };
    #[cfg(target_os = "linux")]
    let readable = (opens_shared_memory(&policy.write_paths)
            // The launcher takes shared memory out of a read rule for /dev.
            || policy
                .read_paths
                .iter()
                .any(|path| path != std::path::Path::new("/dev") && opens_shared_memory(std::slice::from_ref(path))));
    #[cfg(target_os = "macos")]
    let readable = {
        let _ = policy;
        false
    };
    let refused = |what: &str, expected: &[i32]| match errno() {
        error if expected.contains(&error) => Ok(()),
        other => Err(format!(
            "{what} failed for another reason ({})",
            io::Error::from_raw_os_error(other)
        )),
    };
    // SAFETY: opens and attaches read-only, and undoes both. The names come from the parent.
    unsafe {
        let fd = libc::shm_open(canaries.object.as_ptr(), libc::O_RDONLY, 0);
        if fd >= 0 {
            libc::close(fd);
            if !readable {
                return Err("the program opened another process's shared memory object".to_owned());
            }
        } else {
            refused("opening a shared memory object", object)?;
        }
        let at = libc::shmat(canaries.segment, std::ptr::null(), libc::SHM_RDONLY);
        if at as isize != -1 {
            libc::shmdt(at);
            return Err("the program attached another process's shared memory".to_owned());
        }
        refused("attaching shared memory", segment)
    }
}

/// Run every probe and return an exit code for [report]. Problems are told on stderr.
pub fn probe(policy: &SandboxPolicy, confinement: Confinement, canaries: &Canaries) -> u8 {
    let mut failed = PROBED;
    let mut judge = |bit: u8, result: Result<(), String>| {
        if let Err(problem) = result {
            eprintln!("goat2-sandbox-exec: self-check: {problem}");
            failed |= bit;
        }
    };
    judge(DESCRIPTORS, check_descriptors(confinement));
    judge(NETWORK, check_network(&policy.network));
    judge(NETWORK, check_canary_port(&policy.network, canaries.port));
    judge(SHARED_MEMORY, check_shared_memory(policy, confinement));
    judge(
        SHARED_MEMORY,
        check_canary_memory(policy, confinement, canaries),
    );
    failed
}

/// What a probing process's exit code means. None: it never got to its probes.
fn report(code: i32) -> Option<(bool, serde_json::Value)> {
    let code = u8::try_from(code).ok().filter(|code| code & PROBED != 0)?;
    let word = |bit| if code & bit == 0 { "pass" } else { "fail" };
    let ok = code == PROBED;
    Some((
        ok,
        serde_json::json!({
            "t": "self_check",
            "ok": ok,
            "checks": {
                "descriptors": word(DESCRIPTORS),
                "network": word(NETWORK),
                "shared_memory": word(SHARED_MEMORY),
            },
        }),
    ))
}

/// Which side of [split_for_self_check] this is.
pub enum Side {
    /// Go on, put the sandbox up and end with [probe]'s code.
    Inside(Canaries),
    /// The other side is done. Its report, or None when it could not put the sandbox up.
    Outside(Option<(bool, serde_json::Value)>),
}

/// Make the canaries and fork. The caller must have one thread.
pub fn split_for_self_check() -> Result<Side, SandboxError> {
    let failed = |what: &str| SandboxError::Io {
        stage: "self_check",
        source: io::Error::other(format!("{what}: {}", io::Error::last_os_error())),
    };
    let server =
        std::net::TcpListener::bind("127.0.0.1:0").map_err(|_| failed("no local server"))?;
    server
        .set_nonblocking(true)
        .map_err(|_| failed("no local server"))?;
    let port = server
        .local_addr()
        .map_err(|_| failed("no local server"))?
        .port();
    let object = object_name("canary");
    // SAFETY: makes one shared memory object and one segment, both removed below.
    let (fd, segment) = unsafe {
        (
            libc::shm_open(
                object.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600,
            ),
            libc::shmget(libc::IPC_PRIVATE, 4096, libc::IPC_CREAT | 0o600),
        )
    };
    let canaries = Canaries {
        port,
        object,
        segment,
    };
    let clean = |canaries: &Canaries| {
        // SAFETY: removes what was made above.
        unsafe {
            libc::shm_unlink(canaries.object.as_ptr());
            libc::shmctl(canaries.segment, libc::IPC_RMID, std::ptr::null_mut());
            libc::close(fd);
        }
    };
    if fd < 0 || segment < 0 {
        let error = failed("no shared memory to test with");
        clean(&canaries);
        return Err(error);
    }
    // SAFETY: the launcher has one thread, so the copy is complete.
    let child = unsafe { libc::fork() };
    if child == 0 {
        return Ok(Side::Inside(canaries));
    }
    let mut status = 0;
    // SAFETY: waits for the child made above.
    let waited = child > 0 && unsafe { libc::waitpid(child, &mut status, 0) } == child;
    clean(&canaries);
    if !waited {
        return Err(failed("cannot run the check"));
    }
    let mut outcome = report(if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else {
        -1
    });
    // The server's own view: nobody came.
    if let Some((ok, report)) = &mut outcome
        && *ok
        && server.accept().is_ok()
    {
        *ok = false;
        report["ok"] = false.into();
        report["checks"]["network"] = "fail".into();
    }
    Ok(Side::Outside(outcome))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probes run here without a sandbox, so each must see the gap.
    #[test]
    fn every_probe_fails_without_a_sandbox() {
        let policy = SandboxPolicy::default();
        assert!(check_network(&policy.network).is_err());
        assert!(check_shared_memory(&policy, Confinement::Native).is_err());
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        assert!(check_canary_port(&policy.network, port).is_err());
        // SAFETY: a plain duplicate without close-on-exec, closed again.
        let inherited = unsafe { libc::fcntl(0, libc::F_DUPFD, 3) };
        assert!((3..1024).contains(&inherited));
        assert!(check_descriptors(Confinement::Native).is_err());
        unsafe { libc::close(inherited) };
    }

    #[test]
    fn a_report_needs_probes_that_ran() {
        assert!(report(0).is_none() && report(1).is_none() && report(-1).is_none());
        assert!(report(i32::from(PROBED)).unwrap().0);
        let (ok, report) = report(i32::from(PROBED | NETWORK)).unwrap();
        assert!(
            !ok && report["checks"]["network"] == "fail"
                && report["checks"]["descriptors"] == "pass"
        );
    }

    #[test]
    fn canaries_survive_the_command_line() {
        let canaries = Canaries {
            port: 7,
            object: object_name("canary"),
            segment: 65_537,
        };
        let args = canaries.to_args();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_eq!(Canaries::from_args(&args), Some(canaries));
        assert_eq!(Canaries::from_args(&["7"]), None);
    }
}
