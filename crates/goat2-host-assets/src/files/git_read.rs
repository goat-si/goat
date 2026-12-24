//! Reading one started git to its end, within its limits.

use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::ProcessTree;

use super::ignore_rules::{GIT_OUTPUT_MAX, ReadFailure};

/// Feeds and reads a started git, and stops it at `limit`. Whatever git started ends with it: a
/// read leaves nothing running on purpose, and a process holding the output would hold the reader.
pub(super) fn finish_read(
    mut child: std::process::Child,
    tree: &ProcessTree,
    stdin: Option<Vec<u8>>,
    limit: Duration,
) -> Result<(i32, Vec<u8>), ReadFailure> {
    use std::io::{Read, Write};
    let failed = || ReadFailure::Failed;
    let writer = match (stdin, child.stdin.take()) {
        (Some(input), Some(mut pipe)) => Some(std::thread::spawn(move || {
            let _ = pipe.write_all(&input);
        })),
        _ => None,
    };
    let mut stdout = child.stdout.take().ok_or_else(failed)?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) | Err(_) => break Some(out),
                Ok(n) if out.len() + n > GIT_OUTPUT_MAX => break None,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
        }
    });
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < limit && !reader.is_finished() => {
                std::thread::sleep(Duration::from_millis(2))
            }
            Ok(None) if reader.is_finished() => {
                // Output closed (or over the cap): give the process a moment to exit, then stop it.
                std::thread::sleep(Duration::from_millis(2));
                if started.elapsed() >= limit {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
            other => {
                timed_out = other.is_ok();
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    tree.close();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let out = reader.join().ok().flatten();
    if timed_out {
        return Err(ReadFailure::TimedOut);
    }
    let code = status.and_then(|status| status.code());
    code.zip(out).ok_or_else(failed)
}
