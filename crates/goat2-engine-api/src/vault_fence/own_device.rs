//! Whether the command that a task works for came from the person's own device.
//!
//! While the fence is on, a change of what an account runs or reads counts only when it did. Only the socket knows it, so
//! only the socket sets the mark, with [run_as_own_device]. The mark belongs to the task: what that task spawns does not
//! have it, and neither does another thread. Code that goes on elsewhere for the same command takes a [Sender] with it.

use std::future::Future;

tokio::task_local! {
    static OWN_DEVICE: ();
}

/// Run `command`, which came from the window of this computer or from a paired phone.
///
/// Only `goat2-host-ws/src/ws/connection.rs` may name this function. A test reads the code of all crates and fails for
/// another place.
pub async fn run_as_own_device<T>(command: impl Future<Output = T>) -> T {
    OWN_DEVICE.scope((), command).await
}

/// Whether this task works for such a command. False when nobody said so.
pub fn is_from_own_device() -> bool {
    OWN_DEVICE.try_with(|()| ()).is_ok()
}

/// Who sent the command of a task, for work that goes on in another thread. It can only be read from a task, so nobody can
/// make one up.
#[derive(Debug, Clone, Copy)]
pub struct Sender {
    own_device: bool,
}

impl Sender {
    pub fn of_this_task() -> Self {
        Self {
            own_device: is_from_own_device(),
        }
    }

    /// Do `work` for the same sender.
    pub fn run<T>(self, work: impl FnOnce() -> T) -> T {
        if self.own_device {
            OWN_DEVICE.sync_scope((), work)
        } else {
            work()
        }
    }
}

#[cfg(test)]
#[path = "own_device_tests.rs"]
mod tests;
