//! The Vault fence: reading its policy, putting it up and becoming the program.

use super::*;

/// Why `--vault-fence` started nothing.
pub(super) enum NotStarted {
    Fence(String),
    /// The fence was up. The program could not be run.
    #[cfg(unix)]
    Program(String),
}

impl NotStarted {
    /// The code a shell gives for a program that it found and could not run.
    #[cfg(unix)]
    const PROGRAM_CODE: u8 = 126;

    pub(super) fn told(self) -> ExitCode {
        let (message, code) = match self {
            Self::Fence(message) => (message, 1),
            #[cfg(unix)]
            Self::Program(message) => (message, Self::PROGRAM_CODE),
        };
        eprintln!("goat2-sandbox-exec: {message}");
        ExitCode::from(code)
    }
}

/// `--vault-fence`. Every failure before the program starts is a refusal, told on the status descriptor.
#[cfg(unix)]
pub(super) fn run_vault_fence(args: CliArgs) -> Result<(), NotStarted> {
    use std::os::unix::process::CommandExt;

    if let Err(refusal) = enter_vault_fence(&args) {
        if args.agent_stdio {
            let _ = write_all_to_stdout(&refusal.reason.status_line());
        }
        if let Some(fd) = args.status_fd {
            write_status(fd, &refusal.reason.status_line());
        }
        return Err(NotStarted::Fence(refusal.to_string()));
    }
    let Some(program) = args.program.filter(|_| !args.check_only) else {
        return Ok(());
    };
    if let Some(fd) = args.status_fd {
        write_status(fd, "exec\n");
    }
    if args.agent_stdio {
        // Without this line the host treats the start as failed, so nothing may run.
        write_all_to_stdout("exec\n").map_err(|err| NotStarted::Fence(format!("status: {err}")))?;
    }
    let _ = goat2_sandbox::restore_default_sigpipe();
    let mut command = std::process::Command::new(&program);
    if let Some(argv0) = &args.argv0 {
        command.arg0(argv0);
    }
    let err = command.args(&args.program_args).exec();
    let message = format!("exec failed for {program:?}: {err}");
    if let Some(fd) = args.status_fd {
        write_status(fd, &format!("goat2-sandbox-exec: {message}\n"));
    }
    Err(NotStarted::Program(message))
}

#[cfg(unix)]
fn enter_vault_fence(args: &CliArgs) -> Result<(), goat2_sandbox::FenceRefusal> {
    use goat2_sandbox::{FenceRefusal, FenceUnavailable, VaultFencePolicy};

    let failed = |what: &str, err: &dyn std::fmt::Display| {
        FenceRefusal::new(FenceUnavailable::Unsupported, format!("{what}: {err}"))
    };
    // First, so that from here on the host reaches everything this process starts through one process group.
    // SAFETY: setsid takes no arguments and changes only this process.
    if args.new_session && unsafe { libc::setsid() } == -1 {
        let err = std::io::Error::last_os_error();
        return Err(failed("a session of its own", &err));
    }
    harden_launcher(args.status_fd)?;
    let folder = (args.folder_fd.map(enter_folder).transpose())
        .map_err(|err| failed("the open working folder", &err))?;
    let policy = if args.agent_stdio {
        read_framed(goat2_sandbox::MAX_POLICY_BYTES).map_err(|err| failed("policy", &err))?
    } else {
        goat2_sandbox::read_policy_bytes_from_fd(args.policy_fd)
            .map_err(|err| failed("policy", &err))?
    };
    let compiled = (args.compiled_profile)
        .then(|| read_framed(goat2_sandbox::MAX_COMPILED_PROFILE_BYTES))
        .transpose()
        .map_err(|err| failed("compiled profile", &err))?;
    let policy = VaultFencePolicy::from_json_slice(&policy)?;
    // An inherited descriptor could lead to a folder that is about to be hidden.
    goat2_sandbox::close_extra_fds(args.status_fd).map_err(|err| failed("descriptors", &err))?;
    put_up_vault_fence(&policy, args.program.as_deref(), compiled.as_deref())?;
    // On Linux the launcher had to enter its working folder again by name, below the new mounts.
    if let Some(folder) = folder {
        let now = folder_identity(".").map_err(|err| failed("the open working folder", &err))?;
        if now != folder {
            return Err(failed("the open working folder", &"it was moved"));
        }
    }
    Ok(())
}

/// Make an open folder the working folder. Gives its identity.
#[cfg(unix)]
fn enter_folder(fd: i32) -> std::io::Result<(u64, u64)> {
    // SAFETY: only uses a descriptor this process was handed. A closed one, or one of a file, gives an error.
    if unsafe { libc::fchdir(fd) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    folder_identity(".")
}

#[cfg(unix)]
fn folder_identity(path: &str) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

/// Before the launcher reads anything: other processes cannot look into it, and it survives a closed pipe.
#[cfg(unix)]
pub(super) fn harden_launcher(status_fd: Option<i32>) -> Result<(), goat2_sandbox::FenceRefusal> {
    let failed = |what: &str, err: std::io::Error| {
        goat2_sandbox::FenceRefusal::new(
            goat2_sandbox::FenceUnavailable::Unsupported,
            format!("{what}: {err}"),
        )
    };
    #[cfg(target_os = "linux")]
    goat2_sandbox::hide_launcher_from_other_processes()
        .map_err(|err| failed("PR_SET_DUMPABLE", err))?;
    let _ = goat2_sandbox::suppress_sigpipe();
    if let Some(fd) = status_fd {
        close_on_exec(fd).map_err(|err| failed("status fd", err))?;
    }
    Ok(())
}

/// Only Linux needs the name of the program: it looks for it behind the fence before it answers. Only macOS has a use for a
/// compiled profile.
#[cfg(unix)]
pub(super) fn put_up_vault_fence(
    policy: &goat2_sandbox::VaultFencePolicy,
    program: Option<&std::ffi::OsStr>,
    compiled: Option<&[u8]>,
) -> Result<(), goat2_sandbox::FenceRefusal> {
    #[cfg(target_os = "linux")]
    {
        let _ = compiled;
        goat2_sandbox::enter_vault_fence(policy, program)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = program;
        goat2_sandbox::enter_vault_fence_with(policy, compiled).map(drop)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        use goat2_sandbox::{FenceRefusal, FenceUnavailable};
        let _ = (policy, program, compiled);
        Err(FenceRefusal::new(
            FenceUnavailable::SystemUnsupported,
            "only Linux and macOS have a Vault fence",
        ))
    }
}

#[cfg(not(unix))]
pub(super) fn run_vault_fence(_args: CliArgs) -> Result<(), NotStarted> {
    Err(NotStarted::Fence(
        "--vault-fence is only supported on Linux and macOS".to_string(),
    ))
}

#[cfg(unix)]
pub(super) fn close_on_exec(fd: i32) -> std::io::Result<()> {
    // SAFETY: changes a flag of a descriptor this process was handed; a closed one gives an error.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Standard input or output without std's buffer, left open for the program.
#[cfg(unix)]
fn unbuffered(fd: i32) -> std::mem::ManuallyDrop<std::fs::File> {
    use std::os::fd::FromRawFd;
    // SAFETY: only called for descriptors 0 and 1, which stay open, and never closed through this handle.
    std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) })
}

#[cfg(unix)]
pub(super) fn write_all_to_stdout(text: &str) -> std::io::Result<()> {
    std::io::Write::write_all(&mut *unbuffered(1), text.as_bytes())
}

#[cfg(unix)]
fn read_framed(largest: usize) -> std::io::Result<Vec<u8>> {
    read_block(&mut *unbuffered(0), largest)
}

/// `--compile-vault-fence`. The host ends this process when it takes too long.
#[cfg(target_os = "macos")]
pub(super) fn run_compile() -> Result<(), String> {
    use std::io::Write;
    let _ = goat2_sandbox::suppress_sigpipe();
    let policy =
        read_framed(goat2_sandbox::MAX_POLICY_BYTES).map_err(|err| format!("policy: {err}"))?;
    let policy = goat2_sandbox::VaultFencePolicy::from_json_slice(&policy)
        .map_err(|refusal| refusal.to_string())?;
    let compiled =
        goat2_sandbox::compile_vault_fence(&policy).map_err(|refusal| refusal.to_string())?;
    unbuffered(1)
        .write_all(&compiled)
        .map_err(|err| format!("output: {err}"))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn run_compile() -> Result<(), String> {
    Err("only macOS has a compiled profile".to_string())
}

/// A decimal length, a newline and that many bytes. Reads nothing beyond them.
#[cfg(unix)]
pub(super) fn read_block(
    input: &mut impl std::io::Read,
    largest: usize,
) -> std::io::Result<Vec<u8>> {
    let invalid = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what);
    let mut length: Option<usize> = None;
    loop {
        let mut byte = [0u8; 1];
        input.read_exact(&mut byte)?;
        length = match (byte[0], length) {
            (b'\n', Some(_)) => break,
            (digit @ b'0'..=b'9', None) => Some(usize::from(digit - b'0')),
            // No leading zeros, so a length has a bounded number of digits.
            (digit @ b'0'..=b'9', Some(high)) if high > 0 => {
                Some(high * 10 + usize::from(digit - b'0'))
            }
            _ => return Err(invalid("the length is not a number")),
        };
        if length.is_some_and(|length| length > largest) {
            return Err(invalid("it is too large"));
        }
    }
    let mut block = vec![0u8; length.unwrap_or(0)];
    input.read_exact(&mut block)?;
    Ok(block)
}
