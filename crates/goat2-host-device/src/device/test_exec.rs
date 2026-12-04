//! Running an executable a test has just written.
//!
//! On Linux `execve` fails with ETXTBSY ("Text file busy") while any process holds the file open
//! for writing. A child that another test thread forked while this test held the write handle
//! keeps a copy of it until the child execs, even after this test closed its own, and an atomic
//! rename does not help because the renamed file is the same inode. No in-process lock covers
//! every spawner (std, tokio, other crates), so tests wait, bounded, for the file to become
//! runnable. Every other error, and ETXTBSY past the deadline, fails the test.

use std::io;
use std::process::Output;
use std::time::{Duration, Instant};

use tokio::process::{Child, Command};

const RUNNABLE_WAIT: Duration = Duration::from_secs(10);
const RUNNABLE_POLL: Duration = Duration::from_millis(20);

fn is_text_busy(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::ExecutableFileBusy
}

/// `command.spawn()`, retried for up to 10 s while it fails with ETXTBSY.
pub(crate) async fn spawn_when_runnable(command: &mut Command) -> Child {
    let until = Instant::now() + RUNNABLE_WAIT;
    loop {
        match command.spawn() {
            Err(err) if is_text_busy(&err) && Instant::now() < until => {
                tokio::time::sleep(RUNNABLE_POLL).await;
            }
            done => return done.expect("spawn a freshly written executable"),
        }
    }
}

/// `command.output()`, retried for up to 10 s while its spawn fails with ETXTBSY.
pub(crate) async fn output_when_runnable(command: &mut Command) -> Output {
    let until = Instant::now() + RUNNABLE_WAIT;
    loop {
        match command.output().await {
            Err(err) if is_text_busy(&err) && Instant::now() < until => {
                tokio::time::sleep(RUNNABLE_POLL).await;
            }
            done => return done.expect("run a freshly written executable"),
        }
    }
}
