//! Adversarial proof for `goat2_engine_api::spawn_guard` (docs/backlog/P1.md, "macOS: new pipes and
//! socketpairs can leak into children spawned meanwhile"). macOS has no `pipe2` or `SOCK_CLOEXEC`, so
//! std makes a pipe or socketpair and sets close-on-exec in a second call; a child spawned on another
//! thread in between keeps that end for its life. This is its own test binary: every spawn and every
//! descriptor in it goes through the lock, and no other test spawns beside it.
//!
//! An inherited end is found from the other side: after its last known owner here closed it, a
//! nonblocking read of the near end sees end-of-file once every copy is closed and `EAGAIN` while one
//! is open. macOS can close a child's copies a few milliseconds after `posix_spawn` or `waitpid` has
//! returned (seen up to 100 ms under load), so an end that closes within [SETTLE] counts as closed late;
//! only one still open after it is held by a child for its life. Every child here lives three times
//! [SETTLE], so an inherited end cannot pass for a late close.
#![cfg(unix)]

use std::collections::VecDeque;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::{create_locked, spawn_locked, unix_stream_pair};

const SETTLE: Duration = Duration::from_secs(1);
const HOLDER_LIFE: &str = "3";
const HOLDER_SPAWNS: usize = 400;
const HOLDERS_ALIVE: usize = 96;

/// Kills and reaps every child still owned, also when the test panics.
struct Reaper(VecDeque<Child>);

impl Drop for Reaper {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Stops the racing threads when the test thread leaves, also by a panic.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Whether another process still holds the far end of `near` (closed here already).
fn far_end_open(near: BorrowedFd<'_>) -> bool {
    let fd = near.as_raw_fd();
    let mut byte = 0u8;
    // SAFETY: `fd` is open for the borrow; fcntl and a one-byte read into a local are sound.
    let (read, error) = unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        assert!(flags >= 0, "F_GETFL: {}", std::io::Error::last_os_error());
        assert!(
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) >= 0,
            "F_SETFL: {}",
            std::io::Error::last_os_error()
        );
        let read = libc::read(fd, (&mut byte as *mut u8).cast(), 1);
        (read, std::io::Error::last_os_error())
    };
    match read {
        0 => false,
        n if n < 0 && error.kind() == std::io::ErrorKind::WouldBlock => true,
        n => panic!("unexpected read result {n}: {error}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FarEnd {
    Closed,
    ClosedLate,
    HeldByAChild,
}

/// Closes `far` and checks `near` under the lock (no spawn is half done meanwhile), then waits up to
/// [SETTLE] for a late close. No process can take the far end after it closed here.
fn close_and_check(near: BorrowedFd<'_>, far: impl FnOnce()) -> FarEnd {
    if !spawn_locked(|| {
        far();
        far_end_open(near)
    }) {
        return FarEnd::Closed;
    }
    let deadline = Instant::now() + SETTLE;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        if !far_end_open(near) {
            return FarEnd::ClosedLate;
        }
    }
    FarEnd::HeldByAChild
}

#[derive(Default, Debug)]
struct Tally {
    checks: usize,
    late: usize,
    held: usize,
}

impl Tally {
    fn add(&mut self, far_end: FarEnd) {
        self.checks += 1;
        self.late += usize::from(far_end == FarEnd::ClosedLate);
        self.held += usize::from(far_end == FarEnd::HeldByAChild);
    }
}

fn spawn_quiet(program: &str, args: &[&str], stdout: Stdio) -> Child {
    spawn_locked(|| {
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(Stdio::null())
            .spawn()
    })
    .unwrap_or_else(|e| panic!("spawn {program}: {e}"))
}

/// A raw socketpair without close-on-exec, the state std leaves it in on macOS between its two calls.
fn raw_socketpair() -> (std::os::fd::OwnedFd, std::os::fd::OwnedFd) {
    use std::os::fd::FromRawFd;
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: socketpair writes two new descriptors into `fds`; each is owned once below.
    unsafe {
        assert_eq!(
            libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()),
            0,
            "socketpair: {}",
            std::io::Error::last_os_error()
        );
        (
            std::os::fd::OwnedFd::from_raw_fd(fds[0]),
            std::os::fd::OwnedFd::from_raw_fd(fds[1]),
        )
    }
}

fn set_cloexec(fd: BorrowedFd<'_>) {
    // SAFETY: `fd` is open for the borrow.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFD);
        assert!(flags >= 0, "F_GETFD: {}", std::io::Error::last_os_error());
        assert!(
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC) >= 0,
            "F_SETFD: {}",
            std::io::Error::last_os_error()
        );
    }
}

/// Holds the creation window open on purpose: a spawn asked for meanwhile must not run until the
/// descriptors are close-on-exec, and must run once they are.
#[test]
fn a_spawn_waits_while_a_descriptor_is_not_yet_close_on_exec() {
    use std::sync::mpsc;

    let (opened_tx, opened_rx) = mpsc::channel::<()>();
    let (attempting_tx, attempting_rx) = mpsc::channel::<()>();
    let (spawned_tx, spawned_rx) = mpsc::channel::<()>();
    let creator = std::thread::spawn(move || {
        create_locked(|| {
            let (near, far) = raw_socketpair();
            opened_tx.send(()).expect("signal open window");
            attempting_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("inconclusive: the spawner never reached its spawn");
            // A spawn that is not held back finishes in milliseconds.
            let spawned_inside_window = spawned_rx.recv_timeout(Duration::from_secs(2)).is_ok();
            set_cloexec(near.as_fd());
            set_cloexec(far.as_fd());
            (spawned_inside_window, near, far, spawned_rx)
        })
    });
    opened_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("creator opened its window");
    let spawner = std::thread::spawn(move || {
        attempting_tx.send(()).expect("signal attempt");
        let holder = Reaper(VecDeque::from([spawn_quiet(
            "sleep",
            &["5"],
            Stdio::null(),
        )]));
        let _ = spawned_tx.send(());
        holder
    });
    let (spawned_inside_window, near, far, spawned_rx) = creator.join().expect("creator thread");
    if !spawned_inside_window {
        spawned_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the spawn never ran after the window closed");
    }
    let holder = spawner.join().expect("spawner thread");
    let far_end = close_and_check(near.as_fd(), || drop(far));
    drop(holder);
    assert!(
        !spawned_inside_window,
        "a spawn ran while a socketpair was not yet close-on-exec"
    );
    assert_ne!(
        far_end,
        FarEnd::HeldByAChild,
        "the child kept the socketpair's far end"
    );
}

/// Three threads race: one makes socketpairs and pipes and checks their far ends; one spawns shells
/// with a piped stdout that say "ready", close their stdout and sleep, and checks that pipe (spawn
/// against spawn); the test thread keeps [HOLDERS_ALIVE] `sleep` children alive as holders.
#[test]
fn guarded_descriptors_never_reach_a_child_spawned_meanwhile() {
    let stop = Arc::new(AtomicBool::new(false));
    let _stop_guard = StopOnDrop(stop.clone());

    let creator = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut tally = Tally::default();
            while !stop.load(Ordering::SeqCst) {
                let far_end = if tally.checks % 2 == 0 {
                    let (near, far) = unix_stream_pair().expect("socketpair");
                    close_and_check(near.as_fd(), || drop(far))
                } else {
                    let (reader, writer) = create_locked(std::io::pipe).expect("pipe");
                    close_and_check(reader.as_fd(), || drop(writer))
                };
                tally.add(far_end);
            }
            tally
        })
    };

    let piped = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut tally = Tally::default();
            let mut alive = Reaper(VecDeque::new());
            while !stop.load(Ordering::SeqCst) {
                if alive.0.len() == HOLDERS_ALIVE
                    && let Some(mut oldest) = alive.0.pop_front()
                {
                    oldest.wait().expect("reap shell");
                }
                let script = format!("echo ready; exec >&-; exec sleep {HOLDER_LIFE}");
                let mut child = spawn_quiet("/bin/sh", &["-c", &script], Stdio::piped());
                let mut stdout = child.stdout.take().expect("piped stdout");
                alive.0.push_back(child);
                let mut ready = [0u8; 6];
                std::io::Read::read_exact(&mut stdout, &mut ready).expect("shell said ready");
                assert_eq!(&ready, b"ready\n");
                // The shell closes its own copy next; any other copy belongs to a child that inherited it.
                tally.add(close_and_check(stdout.as_fd(), || ()));
            }
            tally
        })
    };

    let mut holders = Reaper(VecDeque::new());
    for _ in 0..HOLDER_SPAWNS {
        if holders.0.len() == HOLDERS_ALIVE
            && let Some(mut oldest) = holders.0.pop_front()
        {
            oldest.wait().expect("reap sleep");
        }
        holders
            .0
            .push_back(spawn_quiet("sleep", &[HOLDER_LIFE], Stdio::null()));
    }
    stop.store(true, Ordering::SeqCst);
    let creator = creator.join().expect("creator thread");
    let piped = piped.join().expect("piped spawner thread");
    drop(holders);

    eprintln!(
        "spawn_guard stress: {HOLDER_SPAWNS} holders; creator {creator:?}; piped spawns {piped:?}"
    );
    assert!(
        creator.checks >= 100,
        "creator ran only {} checks",
        creator.checks
    );
    assert!(
        piped.checks >= 20,
        "piped spawner ran only {} checks",
        piped.checks
    );
    assert_eq!(
        (creator.held, piped.held),
        (0, 0),
        "children kept descriptors made or piped on another thread"
    );
}
