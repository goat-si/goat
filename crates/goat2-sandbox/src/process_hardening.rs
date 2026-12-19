//! Linux/Unix helper process hardening: `oom_score_adj`, `SIGPIPE` suppression, and safe
//! in-place `/proc/self/environ` secret masking.
//!
//! Security & resilience invariants:
//! 1. **Linux helper `oom_score_adj`**: Raises the helper process's `/proc/self/oom_score_adj`
//!    (default `+500`) so the Linux OOM killer terminates sandboxed/helper children before the host.
//! 2. **`SIGPIPE` suppression**: Installs `SIG_IGN` for `SIGPIPE` on Unix so a closed parent/peer
//!    pipe returns `EPIPE` cleanly instead of terminating the helper mid-cleanup.
//! 3. **In-place `/proc/self/environ` secret masking**: `libc::clearenv()` clears the `environ`
//!    pointer table without wiping the underlying initial stack bytes read by `/proc/self/environ`.
//!    Overwriting secret values in-place with `*` before `clearenv()` scrubs secret bytes from
//!    `/proc/self/environ` while keeping the NUL-delimited framing intact.

use crate::credentials::is_sensitive_credential_env_key;
use crate::error::SandboxError;

/// Default positive Linux `oom_score_adj` applied to helper/sandbox processes (`+500` out of `1000`).
pub const DEFAULT_HELPER_OOM_SCORE_ADJ: i16 = 500;

/// Minimum and maximum Linux `oom_score_adj` values accepted by the kernel.
pub const MIN_OOM_SCORE_ADJ: i16 = -1000;
pub const MAX_OOM_SCORE_ADJ: i16 = 1000;

/// Outcome of attempting to configure `/proc/self/oom_score_adj`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OomScoreOutcome {
    /// Successfully wrote `score` to `/proc/self/oom_score_adj`.
    Applied(i16),
    /// Kernel/container denied writing `oom_score_adj` (e.g. `EACCES`/`EPERM`/`EROFS`/`ENOENT`).
    SkippedUnavailable,
    /// Non-Linux platform (no `/proc/self/oom_score_adj`).
    UnsupportedPlatform,
}

/// Returns `true` when an environment variable key holds a host token, credential, or secret
/// that should be masked in-place in `/proc/self/environ`.
pub fn is_process_secret_env_key(key: &str) -> bool {
    if is_sensitive_credential_env_key(key) {
        return true;
    }
    let upper = key.to_ascii_uppercase();
    (upper.starts_with("GOAT2_") && (upper.ends_with("_TOKEN") || upper.ends_with("_SECRET")))
        || upper.starts_with("GOAT2_GATEWAY_")
        || upper == "GOAT2_KEYCHAIN_MASTER_KEY_HEX"
        || (upper.starts_with("PEN_") && upper.ends_with("_SECRET"))
        || (upper.starts_with("MCP_")
            && (upper.ends_with("_TOKEN")
                || upper.ends_with("_SECRET")
                || upper.ends_with("_API_KEY")
                || upper.ends_with("_PASSWORD")))
}

/// Apply Linux `/proc/self/oom_score_adj` for a helper process.
///
/// Rejects out-of-range scores (`< -1000` or `> 1000`) fail-closed. On Linux, writes the score to
/// `/proc/self/oom_score_adj` and degrades cleanly to [`OomScoreOutcome::SkippedUnavailable`] if
/// the kernel/container refuses the write (`EACCES`, `EPERM`, `EROFS`, `ENOENT`).
pub fn apply_helper_oom_score_adj(score: i16) -> Result<OomScoreOutcome, SandboxError> {
    if !(MIN_OOM_SCORE_ADJ..=MAX_OOM_SCORE_ADJ).contains(&score) {
        return Err(SandboxError::InvalidResourceLimit {
            field: "oom_score_adj",
            reason: "oom_score_adj must be within -1000..=1000",
        });
    }
    #[cfg(target_os = "linux")]
    {
        match std::fs::write("/proc/self/oom_score_adj", format!("{score}\n")) {
            Ok(()) => Ok(OomScoreOutcome::Applied(score)),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::ReadOnlyFilesystem
                ) || matches!(
                    err.raw_os_error(),
                    Some(libc::EACCES | libc::EPERM | libc::EROFS)
                ) =>
            {
                Ok(OomScoreOutcome::SkippedUnavailable)
            }
            Err(source) => Err(SandboxError::Io {
                stage: "oom_score_adj",
                source,
            }),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(OomScoreOutcome::UnsupportedPlatform)
    }
}

/// Suppress `SIGPIPE` (`SIG_IGN`) on Unix so broken pipes surface as `EPIPE` errors cleanly.
#[cfg(unix)]
pub fn suppress_sigpipe() -> Result<(), SandboxError> {
    // SAFETY: `sigaction` with `SIG_IGN` and zeroed `sa_mask` is thread-safe and valid for SIGPIPE.
    let rc = unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = libc::SIG_IGN;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGPIPE, &sa, std::ptr::null_mut())
    };
    if rc != 0 {
        return Err(SandboxError::Io {
            stage: "suppress_sigpipe",
            source: std::io::Error::last_os_error(),
        });
    }
    Ok(())
}

/// Restore `SIGPIPE` to `SIG_DFL` on Unix (e.g. immediately before `exec` of a child program that
/// expects standard POSIX pipe behavior).
#[cfg(unix)]
pub fn restore_default_sigpipe() -> Result<(), SandboxError> {
    // SAFETY: `sigaction` with `SIG_DFL` and zeroed `sa_mask` is valid for SIGPIPE.
    let rc = unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGPIPE, &sa, std::ptr::null_mut())
    };
    if rc != 0 {
        return Err(SandboxError::Io {
            stage: "restore_sigpipe",
            source: std::io::Error::last_os_error(),
        });
    }
    Ok(())
}

/// Mask secret environment values in-place inside a NUL-delimited `KEY=VALUE\0...` buffer
/// (matching the layout of Linux `/proc/self/environ`), preserving buffer length and NUL framing.
///
/// Returns the number of secret entries masked.
pub fn mask_environ_buffer_in_place(buf: &mut [u8], is_secret: impl Fn(&str) -> bool) -> usize {
    let mut masked_count = 0usize;
    let mut start = 0usize;
    while start < buf.len() {
        let end = buf[start..]
            .iter()
            .position(|&b| b == 0)
            .map_or(buf.len(), |rel| start + rel);
        let entry = &mut buf[start..end];
        if let Some(eq_idx) = entry.iter().position(|&b| b == b'=')
            && let Ok(key) = std::str::from_utf8(&entry[..eq_idx])
            && is_secret(key)
        {
            for byte in &mut entry[eq_idx + 1..] {
                // SAFETY: `byte` is a valid aligned mutable reference to a `u8` inside `buf`.
                unsafe { std::ptr::write_volatile(byte, b'*') };
            }
            masked_count = masked_count.saturating_add(1);
        }
        start = end.saturating_add(1);
    }
    masked_count
}

/// Overwrite secret values in the current Linux process's `environ` strings in-place so
/// `/proc/self/environ` no longer exposes host tokens/secrets after startup or `clearenv()`.
///
/// # Safety
/// Caller MUST ensure the process is strictly single-threaded (no other threads concurrently
/// reading or mutating the process environment via `std::env`, `getenv`, or `setenv`).
///
/// Returns the number of environment entries masked.
#[cfg(target_os = "linux")]
pub unsafe fn mask_process_environ_secrets_in_place() -> usize {
    unsafe extern "C" {
        static mut environ: *mut *mut libc::c_char;
    }

    // SAFETY: Caller guarantees single-threaded startup before concurrent env reads.
    // We only mutate value bytes after '=' up to (never including) the existing NUL terminator.
    unsafe {
        let mut cursor = environ;
        if cursor.is_null() {
            return 0;
        }
        let mut masked_count = 0usize;
        while !(*cursor).is_null() {
            let ptr = *cursor;
            let mut len = 0usize;
            let mut eq_idx: Option<usize> = None;
            loop {
                let b = *ptr.add(len) as u8;
                if b == 0 {
                    break;
                }
                if eq_idx.is_none() && b == b'=' {
                    eq_idx = Some(len);
                }
                len += 1;
            }
            if let Some(eq) = eq_idx {
                let key_slice = std::slice::from_raw_parts(ptr.cast::<u8>(), eq);
                if let Ok(key) = std::str::from_utf8(key_slice)
                    && is_process_secret_env_key(key)
                {
                    for idx in (eq + 1)..len {
                        std::ptr::write_volatile(ptr.add(idx).cast::<u8>(), b'*');
                    }
                    masked_count = masked_count.saturating_add(1);
                }
            }
            cursor = cursor.add(1);
        }
        masked_count
    }
}

/// Non-Linux no-op counterpart of Linux in-place `/proc/self/environ` secret masking.
///
/// # Safety
/// Same single-threaded precondition as the Linux implementation so cross-platform call sites
/// uphold a uniform safety contract.
#[cfg(not(target_os = "linux"))]
pub unsafe fn mask_process_environ_secrets_in_place() -> usize {
    0
}

/// Summary of helper process hardening applied at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelperHardeningReport {
    pub oom_score: OomScoreOutcome,
    pub sigpipe_suppressed: bool,
    pub masked_environ_entries: usize,
}

/// Apply standard helper process hardening during single-threaded startup:
/// Linux `oom_score_adj`, Unix `SIGPIPE` suppression, and in-place `/proc/self/environ` masking.
///
/// # Safety
/// Caller MUST be strictly single-threaded when invoking this function because it calls
/// [`mask_process_environ_secrets_in_place`].
pub unsafe fn apply_helper_startup_hardening(
    oom_score_adj: i16,
) -> Result<HelperHardeningReport, SandboxError> {
    let oom_score = apply_helper_oom_score_adj(oom_score_adj)?;
    #[cfg(unix)]
    let sigpipe_suppressed = {
        suppress_sigpipe()?;
        true
    };
    #[cfg(not(unix))]
    let sigpipe_suppressed = false;
    // SAFETY: Caller upholds the single-threaded startup precondition.
    let masked_environ_entries = unsafe { mask_process_environ_secrets_in_place() };
    Ok(HelperHardeningReport {
        oom_score,
        sigpipe_suppressed,
        masked_environ_entries,
    })
}
