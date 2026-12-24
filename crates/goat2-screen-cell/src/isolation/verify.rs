//! Proof that the restrictions hold, taken by the cell itself before it says "ready".
//!
//! Each probe tries something a cell must never do and accepts only the exact refusal the sandbox gives. An
//! error that could have another cause, such as too many open files, counts as a gap.

use std::io;

/// Everything below. Run it after the restrictions, on macOS before RLIMIT_NOFILE: with no free descriptor every
/// socket fails, sandbox or not.
pub(super) fn all() -> io::Result<()> {
    descriptors()?;
    network()?;
    shared_memory()
}

fn gap(problem: impl std::fmt::Display) -> io::Error {
    io::Error::other(problem.to_string())
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// Whether a descriptor number is in use. poll is in the cell's system call list and fcntl is not.
#[cfg(target_os = "linux")]
fn is_open(fd: i32) -> io::Result<bool> {
    let mut poll = libc::pollfd {
        fd,
        events: 0,
        revents: 0,
    };
    // SAFETY: polls one entry that outlives the call, without waiting.
    if unsafe { libc::poll(&mut poll, 1, 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(poll.revents & libc::POLLNVAL == 0)
}

#[cfg(target_os = "macos")]
fn is_open(fd: i32) -> io::Result<bool> {
    // SAFETY: reads the flags of a descriptor number.
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0 {
        return Ok(true);
    }
    match errno() {
        libc::EBADF => Ok(false),
        other => Err(io::Error::from_raw_os_error(other)),
    }
}

/// Nothing but the standard streams.
pub(super) fn descriptors() -> io::Result<()> {
    for fd in 3..1024 {
        if is_open(fd)
            .map_err(|error| gap(format!("descriptor {fd} cannot be checked: {error}")))?
        {
            return Err(gap(format!("descriptor {fd} is open")));
        }
    }
    Ok(())
}

fn refused(what: &str, answer: i32) -> io::Result<()> {
    match answer {
        libc::EPERM => Ok(()),
        0 => Err(gap(format!("{what} works"))),
        other => Err(gap(format!(
            "{what} failed for another reason ({})",
            io::Error::from_raw_os_error(other)
        ))),
    }
}

/// The error of a call that returns a new descriptor, or 0 after closing it.
fn error_of(fd: i64) -> i32 {
    if fd < 0 {
        return errno();
    }
    // SAFETY: the probe just made it.
    unsafe { libc::close(fd as i32) };
    0
}

#[cfg(target_os = "linux")]
pub(super) fn network() -> io::Result<()> {
    for (what, family) in [
        ("an IPv4 socket", libc::AF_INET),
        ("an IPv6 socket", libc::AF_INET6),
        ("a Unix socket", libc::AF_UNIX),
    ] {
        // SAFETY: returns a new descriptor.
        let fd = unsafe { libc::socket(family, libc::SOCK_STREAM, 0) };
        refused(what, error_of(fd.into()))?;
    }
    Ok(())
}

/// Seatbelt lets a socket be made and refuses to use it.
#[cfg(target_os = "macos")]
pub(super) fn network() -> io::Result<()> {
    // 192.0.2.1 is reserved for documentation: if a packet did get out, nobody would answer it.
    for (what, address) in [
        ("a connection to this machine", [127, 0, 0, 1]),
        ("a connection to the network", [192, 0, 2, 1]),
    ] {
        refused(what, connect(address))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn connect(address: [u8; 4]) -> i32 {
    // SAFETY: an all-zero sockaddr_in is valid, connect gets its true size, and the socket is closed again.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
        if fd < 0 {
            return errno();
        }
        libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
        let mut to: libc::sockaddr_in = std::mem::zeroed();
        to.sin_len = size_of::<libc::sockaddr_in>() as u8;
        to.sin_family = libc::AF_INET as libc::sa_family_t;
        to.sin_port = 9u16.to_be();
        to.sin_addr.s_addr = u32::from_ne_bytes(address);
        let rc = libc::connect(
            fd,
            (&raw const to).cast(),
            size_of::<libc::sockaddr_in>() as libc::socklen_t,
        );
        let answer = if rc == 0 { 0 } else { errno() };
        libc::close(fd);
        answer
    }
}

#[cfg(target_os = "linux")]
pub(super) fn shared_memory() -> io::Result<()> {
    // SAFETY: asks for a private segment, which is removed again if it was made.
    let system_v = unsafe {
        let id = libc::shmget(libc::IPC_PRIVATE, 4096, libc::IPC_CREAT | 0o600);
        if id < 0 {
            errno()
        } else {
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            0
        }
    };
    refused("System V shared memory", system_v)?;
    refused("POSIX shared memory", make_object())?;
    // SAFETY: a NUL-terminated name; returns a new descriptor.
    let fd = unsafe { libc::syscall(libc::SYS_memfd_create, c"goat2-probe".as_ptr(), 0) };
    refused("anonymous shared memory", error_of(fd))
}

/// A new object only: opening a missing one gives the same error with and without the sandbox.
#[cfg(target_os = "macos")]
pub(super) fn shared_memory() -> io::Result<()> {
    refused("shared memory", make_object())
}

fn make_object() -> i32 {
    let Ok(name) = std::ffi::CString::new(format!("/goat2-cell-{}", std::process::id())) else {
        return libc::EINVAL;
    };
    // SAFETY: the name is NUL-terminated, and what is made is removed again.
    unsafe {
        let fd = libc::shm_open(
            name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
            0o600,
        );
        let answer = error_of(fd.into());
        if answer == 0 {
            libc::shm_unlink(name.as_ptr());
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    /// The test process has no sandbox, so every probe must see its gap.
    #[test]
    fn every_probe_fails_without_the_restrictions() {
        let file = std::fs::File::open("/dev/null").unwrap();
        let error = super::descriptors().unwrap_err().to_string();
        assert!(error.ends_with("is open"), "{error}");
        drop(file);
        assert!(super::network().is_err());
        assert!(super::shared_memory().is_err());
        assert!(super::all().is_err());
    }

    #[test]
    fn only_the_refusal_of_the_sandbox_counts() {
        assert!(super::refused("x", libc::EPERM).is_ok());
        for other in [
            0,
            libc::EMFILE,
            libc::EACCES,
            libc::ENOSYS,
            libc::ECONNREFUSED,
        ] {
            assert!(super::refused("x", other).is_err(), "{other}");
        }
    }
}
