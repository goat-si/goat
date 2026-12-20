//! Listener identity for the desktop the driver will use. Never scan other displays.
//! A listener proves reachability only. The driver decides X authorization and portal grants.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinuxDisplayError {
    /// Typed preflight blocking code (`no_display`, `display_unavailable`,
    /// `xdg_runtime_dir_invalid`).
    pub(crate) code: &'static str,
    /// Specific diagnostic cause (`no_display`, `xdg_runtime_dir_invalid`,
    /// `wayland_socket_unreachable`, `x11_socket_unreachable`, `invalid_display_syntax`).
    pub(crate) cause: &'static str,
    /// Human-readable detail preserving the underlying display/socket error.
    pub(crate) detail: String,
}

impl std::fmt::Display for LinuxDisplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} [{}]", self.detail, self.cause)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinuxDisplay {
    path: PathBuf,
    x11: bool,
    pid: libc::pid_t,
    file: Option<(u64, u64, i64, i64)>,
}

impl LinuxDisplay {
    fn probe(path: &Path, x11: bool) -> Option<Self> {
        // Xlib may connect to the Linux abstract namespace even without a filesystem entry.
        let pid = if x11 {
            listener_pid(path, true).or_else(|| listener_pid(path, false))?
        } else {
            listener_pid(path, false)?
        };
        let file = std::fs::metadata(path)
            .ok()
            .map(|m| (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()));
        Some(Self {
            path: path.to_owned(),
            x11,
            pid,
            file,
        })
    }

    pub(crate) fn still_current(&self) -> bool {
        Self::probe(&self.path, self.x11).as_ref() == Some(self)
    }
}

// AF_UNIX connect can otherwise block indefinitely on a full listen queue. Send no data.
fn listener_pid(path: &Path, abstract_name: bool) -> Option<libc::pid_t> {
    let bytes = path.as_os_str().as_encoded_bytes();
    // SAFETY: sockaddr_un is plain integers and a byte array. The trailing NUL for a
    // pathname or leading NUL for an abstract name is included in the checked length.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return None;
    }
    addr.sun_family = libc::AF_UNIX as _;
    for (out, &byte) in addr.sun_path[usize::from(abstract_name)..]
        .iter_mut()
        .zip(bytes)
    {
        *out = byte as libc::c_char;
    }
    let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1;
    // SAFETY: socket takes no pointers. On success transfer its sole ownership immediately.
    let raw = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if raw < 0 {
        return None;
    }
    // SAFETY: raw is the new descriptor returned above.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: len fits in addr and the descriptor is live for both calls.
    let connected = unsafe { libc::connect(fd.as_raw_fd(), (&raw const addr).cast(), len as _) };
    if connected != 0 {
        return None;
    }
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: peer is a writable ucred and size describes exactly that buffer.
    let result = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut size,
        )
    };
    (result == 0).then_some(peer.pid)
}

pub(super) fn native_wayland(env: &[(String, String)]) -> bool {
    value(env, "WAYLAND_DISPLAY").is_some()
        && (value(env, "DISPLAY").is_none()
            || value(env, "CUA_DRIVER_RS_ENABLE_WAYLAND")
                .is_some_and(|v| v != "0" && !v.eq_ignore_ascii_case("false")))
}

fn value<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

pub(crate) fn local_display(
    env: &[(String, String)],
) -> Result<Option<LinuxDisplay>, LinuxDisplayError> {
    let (path, x11, unreachable_cause, display_label) = if native_wayland(env) {
        let Some(name) = value(env, "WAYLAND_DISPLAY") else {
            return Err(LinuxDisplayError {
                code: "no_display",
                cause: "no_display",
                detail: "WAYLAND_DISPLAY is unset.".into(),
            });
        };
        let path = Path::new(name);
        let path = if path.is_absolute() {
            path.to_owned()
        } else {
            let Some(rt) = value(env, "XDG_RUNTIME_DIR") else {
                return Err(LinuxDisplayError {
                    code: "xdg_runtime_dir_invalid",
                    cause: "xdg_runtime_dir_invalid",
                    detail: format!(
                        "XDG_RUNTIME_DIR is unset while resolving relative WAYLAND_DISPLAY={name}."
                    ),
                });
            };
            Path::new(rt).join(path)
        };
        (
            path,
            false,
            "wayland_socket_unreachable",
            format!("WAYLAND_DISPLAY={name}"),
        )
    } else if let Some(display) = value(env, "DISPLAY") {
        let Some(local) = display
            .strip_prefix(':')
            .or_else(|| display.strip_prefix("unix:"))
        else {
            // SSH forwarding and remote X servers need the driver's connection result.
            return Ok(None);
        };
        let (number, screen) = local.split_once('.').unwrap_or((local, "0"));
        let decimal = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
        if !decimal(number) || !decimal(screen) {
            return Err(LinuxDisplayError {
                code: "display_unavailable",
                cause: "invalid_display_syntax",
                detail: format!("DISPLAY ({display}) has invalid local X11 display syntax."),
            });
        }
        let number = number.parse::<u32>().map_err(|_| LinuxDisplayError {
            code: "display_unavailable",
            cause: "invalid_display_syntax",
            detail: format!("DISPLAY ({display}) display number overflows u32."),
        })?;
        (
            PathBuf::from(format!("/tmp/.X11-unix/X{number}")),
            true,
            "x11_socket_unreachable",
            format!("DISPLAY={display}"),
        )
    } else if value(env, "SWAYSOCK").is_some()
        || value(env, "HYPRLAND_INSTANCE_SIGNATURE").is_some()
        || value(env, "NIRI_SOCKET").is_some()
        || value(env, "UMBRIEL_SOCKET").is_some()
    {
        // Preserve compositor-specific routes started from a TTY.
        return Ok(None);
    } else {
        return Err(LinuxDisplayError {
            code: "no_display",
            cause: "no_display",
            detail: "Neither WAYLAND_DISPLAY nor DISPLAY is set.".into(),
        });
    };
    LinuxDisplay::probe(&path, x11)
        .map(Some)
        .ok_or_else(|| LinuxDisplayError {
            code: "display_unavailable",
            cause: unreachable_cause,
            detail: format!(
                "Linux display socket {} ({display_label}) is unreachable or refused the connection.",
                path.display()
            ),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};

    fn stop_listener(server: UnixListener) {
        // A parallel test may have forked but not yet exec'd, temporarily sharing
        // this descriptor. Stop accepting on the socket itself before dropping it.
        // SAFETY: server owns a live Unix listener for the duration of shutdown.
        assert_eq!(
            unsafe { libc::shutdown(server.as_raw_fd(), libc::SHUT_RDWR) },
            0
        );
    }

    #[test]
    fn linux_display_checks_the_selected_backend_only() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("wayland-1");
        let mut env = vec![
            (
                "XDG_RUNTIME_DIR".into(),
                dir.path().to_string_lossy().into_owned(),
            ),
            ("WAYLAND_DISPLAY".into(), "wayland-1".into()),
        ];
        assert!(local_display(&env).is_err());
        let server = UnixListener::bind(&socket).unwrap();
        let current = local_display(&env).unwrap().unwrap();
        assert!(current.still_current());
        env[1].1 = socket.to_string_lossy().into_owned();
        assert!(local_display(&env).unwrap().as_ref() == Some(&current));
        stop_listener(server);
        assert!(!current.still_current());
        // Default XWayland relies on X. A deliberate native opt-in uses the named compositor.
        env.push(("DISPLAY".into(), "localhost:10.0".into()));
        assert!(local_display(&env).unwrap().is_none());
        env.push(("CUA_DRIVER_RS_ENABLE_WAYLAND".into(), "1".into()));
        assert!(local_display(&env).is_err());
        env.last_mut().unwrap().1 = "false".into();
        assert!(local_display(&env).unwrap().is_none());
    }

    #[test]
    fn linux_display_x11_abstract_socket_and_screen_suffix() {
        let number = 100_000_000 + std::process::id();
        let name = format!("/tmp/.X11-unix/X{number}");
        let addr = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        let server = UnixListener::bind_addr(&addr).unwrap();
        let env = |display: String| [("DISPLAY".into(), display)];
        for display in [format!(":{number}.0"), format!("unix:{number}")] {
            assert!(
                local_display(&env(display))
                    .unwrap()
                    .unwrap()
                    .still_current()
            );
        }
        stop_listener(server);
        for display in [format!(":{number}"), ":bad".into(), ":1.bad".into()] {
            assert!(local_display(&env(display)).is_err());
        }
    }

    #[test]
    fn linux_display_preserves_umbriel_socket_compositor_route() {
        let env = vec![(
            "UMBRIEL_SOCKET".into(),
            "/run/user/1000/umbriel.sock".into(),
        )];
        assert_eq!(local_display(&env), Ok(None));
    }
}
