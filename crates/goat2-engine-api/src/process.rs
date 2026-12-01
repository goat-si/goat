//! Shared child-process utilities: bounded front-trimming stderr tails and process-group guards.

/// Default byte cap kept by [StderrTail] (64 KiB).
pub const DEFAULT_STDERR_TAIL_BYTES: usize = 64 * 1024;

/// Bounded byte tail of a child process's stderr (front-trimmed on overflow).
///
/// Once the front has been cut, [StderrTail::text] starts from the first whole line so a cut
/// through the middle of a credential can never leave an unrecognized tail behind.
#[derive(Debug, Clone)]
pub struct StderrTail {
    bytes: Vec<u8>,
    max_bytes: usize,
    /// The front was cut: the leading partial line is dropped by [Self::text].
    truncated: bool,
}

impl Default for StderrTail {
    fn default() -> Self {
        Self::with_max_bytes(DEFAULT_STDERR_TAIL_BYTES)
    }
}

impl StderrTail {
    /// Creates an empty tail capped at `max_bytes` bytes.
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            bytes: Vec::new(),
            max_bytes,
            truncated: false,
        }
    }

    /// Appends `chunk`, trimming the front when the buffer exceeds `max_bytes`.
    pub fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > self.max_bytes {
            let cut = self.bytes.len() - self.max_bytes;
            self.bytes.drain(..cut);
            self.truncated = true;
        }
    }

    /// Whether earlier bytes have been trimmed from the front.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// The kept stderr; once the front was cut, starts at the first whole line.
    pub fn text(&self) -> String {
        let bytes = if self.truncated {
            self.bytes
                .iter()
                .position(|b| *b == b'\n')
                .map_or(&[][..], |i| &self.bytes[i + 1..])
        } else {
            &self.bytes[..]
        };
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Appends `chunk` onto `current`, front-trimming to at most `max_chars` Unicode scalar values.
pub fn append_char_tail(current: &mut String, chunk: &str, max_chars: usize) {
    current.push_str(chunk);
    let chars = current.chars().count();
    if chars > max_chars {
        let cut = current
            .char_indices()
            .nth(chars - max_chars)
            .map(|(i, _)| i)
            .unwrap_or(0);
        current.drain(..cut);
    }
}

/// Kills a child's process group with `SIGKILL` when dropped while armed (Unix; no-op elsewhere).
///
/// Use with a child started via `CommandExt::process_group(0)` so a timeout, cancellation, or
/// early return never leaves helper/hook descendants running. Disarm once the leader is reaped so
/// a reused pgid is never signalled.
#[derive(Debug)]
pub struct GroupGuard {
    pub pgid: Option<u32>,
}

impl GroupGuard {
    /// Arms a guard for `pgid` (typically `child.id()`).
    pub fn new(pgid: Option<u32>) -> Self {
        Self { pgid }
    }

    /// Sends `SIGKILL` to the process group if armed (Unix).
    pub fn kill(&self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid
            && pgid > 0
            && let Ok(pid) = libc::pid_t::try_from(pgid)
        {
            // SAFETY: signals the process group created for our unreaped child (process_group(0)).
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }

    /// Disarms the guard without signalling (call once the leader has been reaped).
    pub fn disarm(&mut self) {
        self.pgid = None;
    }

    /// Signals the process group now and disarms so subsequent drops do not re-signal it.
    pub fn kill_now(&mut self) {
        self.kill();
        self.disarm();
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_stderr_tail_starts_at_a_whole_line() {
        let mut tail = StderrTail::default();
        tail.push(b"one\ntwo\n");
        assert!(!tail.is_truncated());
        assert_eq!(tail.text(), "one\ntwo\n");

        let mut tail = StderrTail::default();
        tail.push(b"sk-proj-SECRETPREFIX");
        tail.push(&vec![b'x'; DEFAULT_STDERR_TAIL_BYTES - 10]);
        tail.push(b"\nlast line\n");
        assert!(tail.is_truncated());
        assert_eq!(tail.text(), "last line\n");
    }

    #[test]
    fn append_char_tail_keeps_last_unicode_chars() {
        let mut buf = String::new();
        append_char_tail(&mut buf, "abcdef", 4);
        assert_eq!(buf, "cdef");
        append_char_tail(&mut buf, "bé", 4);
        assert_eq!(buf, "efbé");
    }

    #[test]
    fn group_guard_disarms_cleanly() {
        let mut guard = GroupGuard::new(None);
        guard.kill();
        guard.kill_now();
        assert_eq!(guard.pgid, None);
    }
}
