//! Linux Bubblewrap (`bwrap`) memfd staging and `exec` launcher (`cfg(target_os = "linux")`).

#![cfg(target_os = "linux")]

use super::file_mask::verify_file_mask_parent_identity;
use super::{
    TRUSTED_BWRAP_PATHS, build_bwrap_plan_for_homes_with_avoid, encode_bwrap_args_fd,
    resolve_trusted_bwrap_binary,
};
use crate::error::SandboxError;
use crate::linux::SeccompArch;
use crate::policy::SandboxPolicy;

/// Materialize sealed, rewound, inheritable memfds for `plan` and `exec` `bwrap --args 3 -- <program> <args...>`.
///
/// Must be called on Linux AFTER `close_extra_fds` and WITHOUT calling `apply_linux` first
/// (since `apply_linux` blocks `unshare`/`mount` needed by `bwrap`).
pub fn exec_bwrap_sandbox(
    policy: &SandboxPolicy,
    homes: &[String],
    scrubbed_env: &std::collections::BTreeMap<String, String>,
    program: &std::ffi::OsStr,
    program_args: &[std::ffi::OsString],
    status_fd: Option<i32>,
) -> Result<std::convert::Infallible, SandboxError> {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    #[cfg(target_arch = "x86_64")]
    let arch = SeccompArch::X86_64;
    #[cfg(target_arch = "aarch64")]
    let arch = SeccompArch::Aarch64;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    return Err(SandboxError::PlatformUnsupported(
        "Bubblewrap seccomp filter is only supported on x86_64 and aarch64 Linux",
    ));

    let bwrap_bin = resolve_trusted_bwrap_binary(TRUSTED_BWRAP_PATHS)?;
    let mut plan = build_bwrap_plan_for_homes_with_avoid(policy, arch, homes, true, status_fd)?;

    // Append `--setenv` pairs for the scrubbed environment (because `--clearenv` wipes bwrap's env).
    let mut final_args = plan.args.clone();
    for (k, v) in scrubbed_env {
        final_args.push("--setenv".to_string());
        final_args.push(k.clone());
        final_args.push(v.clone());
    }
    let updated_args_payload = encode_bwrap_args_fd(&final_args)?;
    let args_fd = plan
        .fd_bindings
        .first()
        .map(|b| b.fd)
        .ok_or(SandboxError::InvalidPolicyFd(3))?;
    if let Some(first) = plan.fd_bindings.first_mut() {
        first.payload = updated_args_payload;
    }

    // First materialize every sealed, rewound memfd into a high staging fd above all target fds
    // (and above `status_fd`) so no `dup2` can clobber another pending staging descriptor.
    let max_reserved_fd = plan
        .fd_bindings
        .iter()
        .map(|b| b.fd)
        .chain(status_fd)
        .max()
        .unwrap_or(3);
    let min_staging_fd = max_reserved_fd.saturating_add(1);
    let mut staged: Vec<(i32, i32)> = Vec::with_capacity(plan.fd_bindings.len());

    let close_all = |fds: &[(i32, i32)]| {
        for &(src, _) in fds {
            unsafe { libc::close(src) };
        }
    };

    for binding in &plan.fd_bindings {
        if binding.fd < 3 || Some(binding.fd) == status_fd {
            close_all(&staged);
            return Err(SandboxError::InvalidPolicyFd(binding.fd));
        }
        let cname = CString::new("goat2-bwrap").map_err(|_| SandboxError::EnforcementFailed {
            stage: "linux_bwrap_memfd",
            detail: "invalid memfd name".to_string(),
        })?;
        // SAFETY: standard Linux memfd_create syscall with valid NUL-terminated name.
        let mut raw_fd = unsafe {
            libc::syscall(
                libc::SYS_memfd_create,
                cname.as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        } as i32;
        if raw_fd < 0 {
            let err = io::Error::last_os_error();
            close_all(&staged);
            return Err(SandboxError::Io {
                stage: "linux_bwrap_memfd",
                source: err,
            });
        }
        if raw_fd < min_staging_fd {
            let moved = unsafe { libc::fcntl(raw_fd, libc::F_DUPFD_CLOEXEC, min_staging_fd) };
            let dup_err = io::Error::last_os_error();
            unsafe { libc::close(raw_fd) };
            if moved < 0 {
                close_all(&staged);
                return Err(SandboxError::Io {
                    stage: "linux_bwrap_memfd_stage",
                    source: dup_err,
                });
            }
            raw_fd = moved;
        }
        // Write payload in full.
        let mut written = 0;
        while written < binding.payload.len() {
            let n = unsafe {
                libc::write(
                    raw_fd,
                    binding.payload[written..].as_ptr().cast(),
                    binding.payload.len() - written,
                )
            };
            if n < 0 {
                let err = io::Error::last_os_error();
                unsafe { libc::close(raw_fd) };
                close_all(&staged);
                return Err(SandboxError::Io {
                    stage: "linux_bwrap_memfd_write",
                    source: err,
                });
            }
            written += n as usize;
        }
        // Rewind to offset 0 and seal against further mutation.
        if unsafe { libc::lseek(raw_fd, 0, libc::SEEK_SET) } < 0 {
            let err = io::Error::last_os_error();
            unsafe { libc::close(raw_fd) };
            close_all(&staged);
            return Err(SandboxError::Io {
                stage: "linux_bwrap_memfd_seek",
                source: err,
            });
        }
        let seals =
            libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
        let _ = unsafe { libc::fcntl(raw_fd, libc::F_ADD_SEALS, seals) };
        staged.push((raw_fd, binding.fd));
    }

    // Re-verify every cached file_mask parent (dev, ino) immediately before dup2/exec so a
    // parent-directory swap or symlink replacement between plan and launch fails closed.
    for entry in &plan.file_mask_entries {
        if let Err(err) = verify_file_mask_parent_identity(&entry.target, entry.parent_identity) {
            close_all(&staged);
            return Err(err);
        }
    }

    // Move each staged memfd onto its exact target fd and clear FD_CLOEXEC so bwrap inherits it.
    for (idx, &(src_fd, target_fd)) in staged.iter().enumerate() {
        if unsafe { libc::dup2(src_fd, target_fd) } < 0 {
            let err = io::Error::last_os_error();
            for &(_, prev_target) in &staged[..idx] {
                unsafe { libc::close(prev_target) };
            }
            close_all(&staged[idx..]);
            return Err(SandboxError::Io {
                stage: "linux_bwrap_dup2",
                source: err,
            });
        }
        unsafe { libc::close(src_fd) };
        if unsafe { libc::fcntl(target_fd, libc::F_SETFD, 0) } != 0 {
            let err = io::Error::last_os_error();
            for &(_, prev_target) in &staged[..=idx] {
                unsafe { libc::close(prev_target) };
            }
            close_all(&staged[idx + 1..]);
            return Err(SandboxError::Io {
                stage: "linux_bwrap_clear_cloexec",
                source: err,
            });
        }
    }

    if let Some(fd) = status_fd {
        let msg = b"exec\n";
        let _ = unsafe { libc::write(fd, msg.as_ptr().cast(), msg.len()) };
    }

    let args_fd_str = args_fd.to_string();
    let err = Command::new(&bwrap_bin)
        .args(["--args", &args_fd_str, "--"])
        .arg(program)
        .args(program_args)
        .env_clear()
        .exec();

    Err(SandboxError::Io {
        stage: "linux_bwrap_exec",
        source: err,
    })
}
