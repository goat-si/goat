//! An installer's process group, signalled only while its leader is unreaped (see [super]): the
//! leader's exit is seen with `waitid(WNOWAIT)`, which leaves it waitable, so its pid, and with it
//! the group id, cannot be handed to another process group while this host still signals it.

pub struct Group {
    pid: u32,
    reaped: bool,
}

impl Group {
    pub fn new(pid: u32) -> Self {
        Self { pid, reaped: false }
    }

    /// Whether the leader exited, without reaping it.
    pub fn leader_exited(&self) -> bool {
        if self.reaped {
            return true;
        }
        // SAFETY: plain data the call fills in.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: waitid on this host's own unreaped child; WNOWAIT leaves it waitable.
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                self.pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        rc == 0 && info.si_signo == libc::SIGCHLD
    }

    /// KILL everything in the group (the leader and anything it left behind).
    pub fn kill(&self) {
        if !self.reaped {
            // SAFETY: the leader is unreaped, so this group id is still this installer's group.
            unsafe {
                libc::kill(-(self.pid as libc::pid_t), libc::SIGKILL);
            }
        }
    }

    /// The leader was reaped: never signal this group id again.
    pub fn reaped(&mut self) {
        self.reaped = true;
    }
}

impl Drop for Group {
    /// An install dropped mid-way (the host stops) ends its group before tokio kills the leader.
    fn drop(&mut self) {
        self.kill();
    }
}
