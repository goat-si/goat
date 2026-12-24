//! Fail-closed OS sandbox launcher (`goat2-sandbox-exec`).
//!
//! Usage:
//!   `goat2-sandbox-exec --policy-fd <N> -- <program> [args...]`
//!   `goat2-sandbox-exec --policy-fd <N> --check-only`
//!   `goat2-sandbox-exec --vault-fence --policy-fd <N> -- <program> [args...]`
//!   `goat2-sandbox-exec --vault-fence --policy-fd <N> --check-only`
//!   `goat2-sandbox-exec --vault-fence --agent-stdio [--new-session] [--folder-fd <N>] -- <program> [args...]`
//!   `goat2-sandbox-exec --probe-machine`
//!   `--status-fd <M>` (optional, before `--`): the launcher writes `exec\n` there just before it
//!   execs the program and its error text if it fails first; the descriptor is close-on-exec, so a
//!   reader that gets exactly `exec\n` and then EOF knows the program started.
//!
//! `--vault-fence` is for full-access agents: the policy is a [goat2_sandbox::VaultFencePolicy], and the
//! program keeps the environment, process group and working folder. When the fence cannot be put up the
//! launcher writes `fence:<reason>\n` to the status descriptor and exits, and the program is never started.
//! With `--check-only` it puts up the whole fence around itself and exits with 0, or refuses in the same way.
//!
//! `goat2-sandbox-exec --probe-machine` takes nothing else. It puts up a fence over folders it makes itself and writes
//! the same answer line to standard output, about this machine alone: see [goat2_sandbox::MachineProbe].
//!
//! `--agent-stdio` replaces both descriptors where the program's own standard input and output are the only
//! pipes. Standard input starts with the policy as a decimal length, a newline and exactly that many bytes, and
//! everything after it is left unread for the program. Standard output starts with `exec\n` just before the
//! program replaces the launcher, or holds only `fence:<reason>\n`. If starting the program fails after `exec`,
//! only standard error says so.
//!
//! `--new-session`, only with `--agent-stdio`, makes the launcher and so the program the leader of a new session
//! before anything is read. An interactive login shell needs that, because in the host's session it would take the
//! terminal the host was started from. The host cannot do it, because the hook it would need makes its spawn a fork.
//! When the launcher already leads a process group the session cannot be made and the start is refused.
//!
//! `--folder-fd <N>`, only with `--agent-stdio`, is an open folder the program starts in. The launcher enters it through
//! the descriptor, so a new name of the folder or another folder at its old name changes nothing. When the program would
//! not be in that very folder behind the fence, the start is refused.
//!
//! Security invariants:
//! - Never reads policy paths, flags, or bypass switches from any environment variable.
//! - Rejects `--policy-fd <N>` with `N < 3`.
//! - Enforces strict bounded reads (`MAX_POLICY_BYTES`), `deny_unknown_fields`, and full validation.
//! - Closes the policy fd and all extra descriptors (`>= 3`) before executing the target.
//! - Scrubs the process environment, applies resource limits, and installs the OS sandbox before `exec`.

use std::ffi::OsString;
use std::process::ExitCode;

#[derive(Debug, PartialEq, Eq)]
struct CliArgs {
    policy_fd: i32,
    status_fd: Option<i32>,
    argv0: Option<OsString>,
    check_only: bool,
    use_bwrap: bool,
    vault_fence: bool,
    /// The policy comes from standard input and the status goes to standard output. `policy_fd` and
    /// `status_fd` are then unused.
    agent_stdio: bool,
    /// The program leads a session of its own.
    new_session: bool,
    /// An open folder to start in.
    folder_fd: Option<i32>,
    program: Option<OsString>,
    program_args: Vec<OsString>,
}

fn parse_fd_value(raw: &str) -> Result<i32, String> {
    let fd = raw
        .parse::<i32>()
        .map_err(|_| format!("invalid descriptor {raw:?}: expected integer >= 3"))?;
    if fd < 3 {
        return Err(format!("invalid descriptor {fd}: must be >= 3"));
    }
    Ok(fd)
}

fn parse_args<I, S>(args: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut iter = args.into_iter().map(Into::into);
    let mut policy_fd: Option<i32> = None;
    let mut status_fd: Option<i32> = None;
    let mut argv0: Option<OsString> = None;
    let mut check_only = false;
    let mut use_bwrap = false;
    let mut vault_fence = false;
    let mut agent_stdio = false;
    let mut new_session = false;
    let mut folder_fd: Option<i32> = None;
    let mut program: Option<OsString> = None;
    let mut program_args: Vec<OsString> = Vec::new();
    let mut saw_separator = false;

    while let Some(arg) = iter.next() {
        let Some(text) = arg.to_str() else {
            return Err("non-UTF-8 flag before `--` is not permitted".to_string());
        };

        if text == "--" {
            saw_separator = true;
            program = iter.next();
            program_args.extend(iter);
            break;
        } else if text == "--policy-fd" {
            if policy_fd.is_some() {
                return Err("duplicate --policy-fd flag".to_string());
            }
            let Some(val) = iter.next() else {
                return Err("missing value for --policy-fd".to_string());
            };
            let Some(val_str) = val.to_str() else {
                return Err("non-UTF-8 value for --policy-fd".to_string());
            };
            policy_fd = Some(parse_fd_value(val_str)?);
        } else if let Some(rest) = text.strip_prefix("--policy-fd=") {
            if policy_fd.is_some() {
                return Err("duplicate --policy-fd flag".to_string());
            }
            policy_fd = Some(parse_fd_value(rest)?);
        } else if text == "--status-fd" {
            let Some(val) = iter.next().filter(|_| status_fd.is_none()) else {
                return Err("missing or duplicate --status-fd".to_string());
            };
            let fd = val.to_str().map(parse_fd_value).transpose()?;
            status_fd = Some(fd.ok_or_else(|| "non-UTF-8 value for --status-fd".to_string())?);
        } else if text == "--argv0" {
            let Some(val) = iter.next().filter(|_| argv0.is_none()) else {
                return Err("missing or duplicate --argv0".to_string());
            };
            if val.is_empty() || val.to_str().is_some_and(|s| s.contains('\0')) {
                return Err("invalid empty or NUL --argv0 value".to_string());
            }
            argv0 = Some(val);
        } else if text == "--check-only" {
            if check_only {
                return Err("duplicate --check-only flag".to_string());
            }
            check_only = true;
        } else if text == "--use-bwrap" {
            if use_bwrap {
                return Err("duplicate --use-bwrap flag".to_string());
            }
            use_bwrap = true;
        } else if text == "--vault-fence" {
            if vault_fence {
                return Err("duplicate --vault-fence flag".to_string());
            }
            vault_fence = true;
        } else if text == "--agent-stdio" {
            if agent_stdio {
                return Err("duplicate --agent-stdio flag".to_string());
            }
            agent_stdio = true;
        } else if text == "--new-session" {
            if new_session {
                return Err("duplicate --new-session flag".to_string());
            }
            new_session = true;
        } else if text == "--folder-fd" {
            let Some(val) = iter.next().filter(|_| folder_fd.is_none()) else {
                return Err("missing or duplicate --folder-fd".to_string());
            };
            let fd = val.to_str().map(parse_fd_value).transpose()?;
            folder_fd = Some(fd.ok_or_else(|| "non-UTF-8 value for --folder-fd".to_string())?);
        } else {
            return Err(format!("unrecognized argument before `--`: {text:?}"));
        }
    }

    if agent_stdio {
        if !vault_fence {
            return Err("--agent-stdio requires --vault-fence".to_string());
        }
        if policy_fd.is_some() || status_fd.is_some() {
            return Err(
                "--agent-stdio cannot be combined with --policy-fd or --status-fd".to_string(),
            );
        }
        if check_only {
            return Err("--agent-stdio cannot be combined with --check-only".to_string());
        }
        policy_fd = Some(0);
    } else if new_session {
        return Err("--new-session requires --agent-stdio".to_string());
    } else if folder_fd.is_some() {
        return Err("--folder-fd requires --agent-stdio".to_string());
    }
    let policy_fd = policy_fd.ok_or_else(|| "missing required --policy-fd <N> flag".to_string())?;

    if vault_fence && use_bwrap {
        return Err("--vault-fence cannot be combined with --use-bwrap".to_string());
    }
    if check_only {
        if saw_separator || program.is_some() {
            return Err("--check-only cannot be combined with a target command".to_string());
        }
    } else {
        if !saw_separator {
            return Err("missing `-- <program> [args...]` separator".to_string());
        }
        match &program {
            None => return Err("missing target <program> after `--`".to_string()),
            Some(p) if p.is_empty() => {
                return Err("target <program> must not be empty".to_string());
            }
            Some(_) => {}
        }
    }

    if status_fd == Some(policy_fd) {
        return Err("--status-fd must differ from --policy-fd".to_string());
    }

    Ok(CliArgs {
        policy_fd,
        status_fd,
        argv0,
        check_only,
        use_bwrap,
        vault_fence,
        agent_stdio,
        new_session,
        folder_fd,
        program,
        program_args,
    })
}

/// `--vault-fence`. Every failure before the program starts is a refusal, told on the status descriptor.
#[cfg(unix)]
fn run_vault_fence(args: CliArgs) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    if let Err(refusal) = enter_vault_fence(&args) {
        if args.agent_stdio {
            let _ = write_all_to_stdout(&refusal.reason.status_line());
        }
        if let Some(fd) = args.status_fd {
            write_status(fd, &refusal.reason.status_line());
        }
        return Err(refusal.to_string());
    }
    let Some(program) = args.program.filter(|_| !args.check_only) else {
        return Ok(());
    };
    if let Some(fd) = args.status_fd {
        write_status(fd, "exec\n");
    }
    if args.agent_stdio {
        // Without this line the host treats the start as failed, so nothing may run.
        write_all_to_stdout("exec\n").map_err(|err| format!("status: {err}"))?;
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
    Err(message)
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
        read_policy_from_stdin().map_err(|err| failed("policy", &err))?
    } else {
        goat2_sandbox::read_policy_bytes_from_fd(args.policy_fd)
            .map_err(|err| failed("policy", &err))?
    };
    let policy = VaultFencePolicy::from_json_slice(&policy)?;
    // An inherited descriptor could lead to a folder that is about to be hidden.
    goat2_sandbox::close_extra_fds(args.status_fd).map_err(|err| failed("descriptors", &err))?;
    put_up_vault_fence(&policy, args.program.as_deref())?;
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
fn harden_launcher(status_fd: Option<i32>) -> Result<(), goat2_sandbox::FenceRefusal> {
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

/// Only Linux needs the name of the program: it looks for it behind the fence before it answers.
#[cfg(unix)]
fn put_up_vault_fence(
    policy: &goat2_sandbox::VaultFencePolicy,
    program: Option<&std::ffi::OsStr>,
) -> Result<(), goat2_sandbox::FenceRefusal> {
    #[cfg(target_os = "linux")]
    return goat2_sandbox::enter_vault_fence(policy, program);
    #[cfg(target_os = "macos")]
    {
        let _ = program;
        goat2_sandbox::enter_vault_fence(policy)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        use goat2_sandbox::{FenceRefusal, FenceUnavailable};
        let _ = (policy, program);
        Err(FenceRefusal::new(
            FenceUnavailable::SystemUnsupported,
            "only Linux and macOS have a Vault fence",
        ))
    }
}

/// `--probe-machine`. Exits with 0 only when the whole fence can be put up.
#[cfg(unix)]
fn run_probe() -> Result<(), String> {
    match probe_machine() {
        Probed::Answer(answer) => {
            let line = match &answer {
                Ok(()) => "exec\n".to_string(),
                Err(refusal) => refusal.reason.status_line(),
            };
            write_all_to_stdout(&line).map_err(|err| format!("status: {err}"))?;
            answer.map_err(|refusal| refusal.to_string())
        }
        Probed::ChildAnswered => Err("the fence was refused".to_string()),
    }
}

#[cfg(unix)]
enum Probed {
    Answer(Result<(), goat2_sandbox::FenceRefusal>),
    /// The child wrote the refusal to standard output.
    ChildAnswered,
}

/// The fence cannot be taken down again, so a child enters it and this process removes the folders afterwards.
#[cfg(unix)]
fn probe_machine() -> Probed {
    use goat2_sandbox::{FenceRefusal, FenceUnavailable, MachineProbe};
    /// The child's exit code after it wrote the refusal.
    const ANSWERED: i32 = 3;

    let failed = |what: &str, err: &dyn std::fmt::Display| {
        let detail = format!("the machine probe: {what}: {err}");
        Probed::Answer(Err(FenceRefusal::new(
            FenceUnavailable::Unsupported,
            detail,
        )))
    };
    let launcher = match std::env::current_exe() {
        Ok(launcher) => launcher,
        Err(err) => return failed("the launcher's own path", &err),
    };
    if let Err(refusal) = harden_launcher(None) {
        return Probed::Answer(Err(refusal));
    }
    if let Err(err) = goat2_sandbox::close_extra_fds(None) {
        return failed("descriptors", &err);
    }
    let probe = match MachineProbe::prepare(&launcher) {
        Ok(probe) => probe,
        Err(refusal) => return Probed::Answer(Err(refusal)),
    };
    // SAFETY: the launcher has one thread, so the child may do everything this process may.
    let child = unsafe { libc::fork() };
    if child < 0 {
        return failed("fork", &std::io::Error::last_os_error());
    }
    if child == 0 {
        // exit() and exec() run no destructors, so the folders stay for the parent to remove.
        std::process::exit(match run_behind_probe_fence(&probe) {
            Ok(never) => match never {},
            Err(refusal) => {
                eprintln!("goat2-sandbox-exec: {refusal}");
                match write_all_to_stdout(&refusal.reason.status_line()) {
                    Ok(()) => ANSWERED,
                    Err(_) => 1,
                }
            }
        });
    }
    let mut status = 0;
    // SAFETY: waits for the child made above and writes to a local.
    while unsafe { libc::waitpid(child, &mut status, 0) } != child {
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return failed("waiting for the child", &err);
        }
    }
    match (libc::WIFEXITED(status), libc::WEXITSTATUS(status)) {
        (true, 0) => Probed::Answer(probe.answer()),
        (true, ANSWERED) => Probed::ChildAnswered,
        _ => failed(
            "the program behind the fence",
            &format!("wait status {status}"),
        ),
    }
}

/// Returns only when the fence or the program behind it did not start.
#[cfg(unix)]
fn run_behind_probe_fence(
    probe: &goat2_sandbox::MachineProbe,
) -> Result<std::convert::Infallible, goat2_sandbox::FenceRefusal> {
    use std::os::unix::process::CommandExt;
    const SHELL: &str = "/bin/sh";

    let failed = |what: &str, err: std::io::Error| {
        goat2_sandbox::FenceRefusal::new(
            goat2_sandbox::FenceUnavailable::Unsupported,
            format!("the machine probe: {what}: {err}"),
        )
    };
    std::env::set_current_dir(probe.folder()).map_err(|err| failed("its folder", err))?;
    put_up_vault_fence(probe.policy(), Some(SHELL.as_ref()))?;
    let _ = goat2_sandbox::restore_default_sigpipe();
    let err = std::process::Command::new(SHELL)
        .args(["-c", ":"])
        .env_clear()
        .exec();
    Err(failed(SHELL, err))
}

#[cfg(not(unix))]
fn run_probe() -> Result<(), String> {
    println!(
        "{}",
        goat2_sandbox::FenceUnavailable::SystemUnsupported
            .status_line()
            .trim_end()
    );
    Err("only Linux and macOS have a Vault fence".to_string())
}

#[cfg(not(unix))]
fn run_vault_fence(_args: CliArgs) -> Result<(), String> {
    Err("--vault-fence is only supported on Linux and macOS".to_string())
}

#[cfg(unix)]
fn close_on_exec(fd: i32) -> std::io::Result<()> {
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
fn write_all_to_stdout(text: &str) -> std::io::Result<()> {
    std::io::Write::write_all(&mut *unbuffered(1), text.as_bytes())
}

#[cfg(unix)]
fn read_policy_from_stdin() -> std::io::Result<Vec<u8>> {
    read_framed_policy(&mut *unbuffered(0))
}

/// A decimal length, a newline and that many bytes. Reads nothing beyond them.
#[cfg(unix)]
fn read_framed_policy(input: &mut impl std::io::Read) -> std::io::Result<Vec<u8>> {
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
            _ => return Err(invalid("the policy length is not a number")),
        };
        if length.is_some_and(|length| length > goat2_sandbox::MAX_POLICY_BYTES) {
            return Err(invalid("the policy is too large"));
        }
    }
    let mut policy = vec![0u8; length.unwrap_or(0)];
    input.read_exact(&mut policy)?;
    Ok(policy)
}

#[cfg(unix)]
fn run(args: CliArgs) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::Command;

    use goat2_sandbox::{
        DEFAULT_HELPER_OOM_SCORE_ADJ, ImmutableSafetyGate, apply_helper_oom_score_adj,
        apply_rlimits, candidate_home_dirs_with_policy, clear_process_environment, close_extra_fds,
        mask_process_environ_secrets_in_place, read_policy_from_fd,
        resolve_exec_target_preserving_argv0, restore_default_sigpipe, suppress_sigpipe,
        validate_os_sandbox_plan,
    };

    // 0. Harden launcher process: suppress SIGPIPE during setup/status writes and raise
    //    Linux oom_score_adj so sandbox helpers are reaped before the host under OOM.
    let _ = suppress_sigpipe();
    let _ = apply_helper_oom_score_adj(DEFAULT_HELPER_OOM_SCORE_ADJ);

    // 0b. The status descriptor must not reach the program: close-on-exec.
    if let Some(fd) = args.status_fd {
        close_on_exec(fd).map_err(|err| format!("status fd {fd}: {err}"))?;
    }

    // 1. Read & validate policy from --policy-fd (closes the fd immediately).
    let policy =
        read_policy_from_fd(args.policy_fd).map_err(|e| format!("policy load failed: {e}"))?;

    // 2. Close all remaining descriptors >= 3.
    close_extra_fds(args.status_fd).map_err(|e| format!("fd hygiene failed: {e}"))?;

    // 3. Pre-validate the platform sandbox plan while inherited `$HOME` is still intact,
    //    capture candidate home directories BEFORE clearing the environment (so macOS Seatbelt
    //    and Linux Bubblewrap credential masking still protect `$HOME` post-clear), and enforce
    //    the immutable safety gate.
    if args.use_bwrap {
        #[cfg(target_os = "linux")]
        {
            #[cfg(target_arch = "x86_64")]
            let arch = goat2_sandbox::SeccompArch::X86_64;
            #[cfg(target_arch = "aarch64")]
            let arch = goat2_sandbox::SeccompArch::Aarch64;
            #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
            {
                let _ = goat2_sandbox::build_bwrap_plan(&policy, arch)
                    .map_err(|e| format!("bwrap sandbox plan validation failed: {e}"))?;
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            return Err("--use-bwrap is only supported on Linux".to_string());
        }
    } else {
        validate_os_sandbox_plan(&policy)
            .map_err(|e| format!("OS sandbox plan validation failed: {e}"))?;
    }
    ImmutableSafetyGate::global()
        .enforce_sandbox_policy(&policy)
        .map_err(|e| format!("immutable safety gate denied: {e}"))?;
    let captured_homes = candidate_home_dirs_with_policy(&policy);

    // 4. Preflight check mode exits cleanly after policy & platform plan verification.
    if args.check_only {
        return Ok(());
    }

    let program = args
        .program
        .ok_or_else(|| "missing target program".to_string())?;

    // 5. Snapshot & scrub inherited environment, enforce POSIX exec hijacking checks (preserving
    //    BusyBox argv[0] and absolute paths containing `=`), mask `/proc/self/environ` secret
    //    values in-place, then wipe env.
    let inherited: Vec<(String, String)> = std::env::vars().collect();
    let scrubbed_env = policy
        .scrub_environment(&inherited)
        .map_err(|e| format!("environment scrub failed: {e}"))?;
    let resolved_target = if policy.block_exec_hijacking {
        Some(
            resolve_exec_target_preserving_argv0(Path::new(&program), &scrubbed_env)
                .map_err(|e| format!("exec hijacking check failed: {e}"))?,
        )
    } else {
        None
    };
    let effective_argv0 = args
        .argv0
        .or_else(|| resolved_target.as_ref().map(|t| t.argv0.clone()))
        .unwrap_or_else(|| program.clone());
    // SAFETY: `goat2-sandbox-exec` is strictly single-threaded from process entry through `exec`.
    let _ = unsafe { mask_process_environ_secrets_in_place() };
    clear_process_environment().map_err(|e| format!("environment clear failed: {e}"))?;

    // 6. Switch working directory if requested.
    if let Some(dir) = &policy.working_dir {
        std::env::set_current_dir(dir)
            .map_err(|e| format!("failed to set working_dir {dir:?}: {e}"))?;
    }

    // 7. Detach from any inherited controlling terminal (mitigates TIOCSTI ioctl injection).
    // Ignore EPERM when this process is already a process group leader.
    let _ = unsafe { libc::setsid() };

    // 8. Enforce POSIX resource limits.
    apply_rlimits(&policy.limits).map_err(|e| format!("rlimit enforcement failed: {e}"))?;

    // 9. Optional Linux Bubblewrap path: skip pre-exec `apply_linux` (which blocks unshare/mount)
    //    and hand sealed memfds (--args, --seccomp, --ro-bind-data) directly to trusted `bwrap`.
    if args.use_bwrap {
        #[cfg(target_os = "linux")]
        {
            // Restore default SIGPIPE before exec'ing bwrap so child processes never inherit SIG_IGN.
            let _ = restore_default_sigpipe();
            return goat2_sandbox::exec_bwrap_sandbox(
                &policy,
                &captured_homes,
                &scrubbed_env,
                &program,
                &args.program_args,
                args.status_fd,
            )
            .map(|never| match never {})
            .map_err(|e| format!("bwrap sandbox failed: {e}"));
        }
        #[cfg(not(target_os = "linux"))]
        {
            return Err("--use-bwrap is only supported on Linux".to_string());
        }
    }

    // 10. Apply native OS sandbox (Seatbelt with captured homes on macOS, Landlock+Seccomp on Linux).
    #[cfg(target_os = "macos")]
    goat2_sandbox::apply_seatbelt_for_homes(&policy, &captured_homes)
        .map_err(|e| format!("OS sandbox enforcement failed: {e}"))?;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = &captured_homes;
        goat2_sandbox::apply_os_sandbox(&policy)
            .map_err(|e| format!("OS sandbox enforcement failed: {e}"))?;
    }

    // 11. Replace process image with target program, preserved argv[0], and scrubbed environment.
    if let Some(fd) = args.status_fd {
        write_status(fd, "exec\n");
    }
    let _ = restore_default_sigpipe();
    let mut cmd = Command::new(&program);
    cmd.arg0(&effective_argv0)
        .args(&args.program_args)
        .env_clear()
        .envs(&scrubbed_env);
    let err = cmd.exec();

    Err(format!("exec failed for {program:?}: {err}"))
}

#[cfg(windows)]
fn run(_args: CliArgs) -> Result<(), String> {
    Err(
        "goat2-sandbox-exec POSIX `--policy-fd` exec launcher is unsupported on Windows; \
         use Windows AppContainer + JobObject process creation APIs directly"
            .to_string(),
    )
}

#[cfg(not(any(unix, windows)))]
fn run(_args: CliArgs) -> Result<(), String> {
    Err("goat2-sandbox-exec is unsupported on this operating system".to_string())
}

/// Best effort: the reader treats anything but `exec\n` then EOF as a failed launch.
#[cfg(unix)]
fn write_status(fd: i32, text: &str) {
    let bytes = text.as_bytes();
    // SAFETY: writes a borrowed buffer to a descriptor this process was handed; errors are ignored.
    let _ = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
}

fn main() -> ExitCode {
    if std::env::args_os().skip(1).eq(["--probe-machine"]) {
        return match run_probe() {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("goat2-sandbox-exec: {msg}");
                ExitCode::from(1)
            }
        };
    }
    let args = match parse_args(std::env::args_os().skip(1)) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("goat2-sandbox-exec: {msg}");
            return ExitCode::from(2);
        }
    };

    let status_fd = args.status_fd;
    if args.vault_fence {
        // It reports to the status descriptor itself.
        return match run_vault_fence(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("goat2-sandbox-exec: {msg}");
                ExitCode::from(1)
            }
        };
    }
    if let Err(msg) = run(args) {
        #[cfg(unix)]
        if let Some(fd) = status_fd {
            write_status(fd, &format!("goat2-sandbox-exec: {msg}\n"));
        }
        #[cfg(not(unix))]
        let _ = status_fd;
        eprintln!("goat2-sandbox-exec: {msg}");
        return ExitCode::from(1);
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_exec_and_check_only_invocations() {
        let exec_args =
            parse_args(["--policy-fd", "3", "--", "/bin/echo", "hello", "world"]).unwrap();
        assert_eq!(exec_args.policy_fd, 3);
        assert!(!exec_args.check_only);
        assert_eq!(exec_args.program, Some(OsString::from("/bin/echo")));
        assert_eq!(
            exec_args.program_args,
            vec![OsString::from("hello"), OsString::from("world")]
        );

        let eq_args = parse_args(["--policy-fd=7", "--check-only"]).unwrap();
        assert_eq!(eq_args.policy_fd, 7);
        assert!(eq_args.check_only);
        assert!(eq_args.program.is_none());
        assert!(!eq_args.vault_fence);

        let fence = parse_args(["--vault-fence", "--policy-fd", "3", "--", "claude"]).unwrap();
        assert!(fence.vault_fence);
        assert!(!fence.agent_stdio);

        let stdio = parse_args(["--vault-fence", "--agent-stdio", "--", "claude", "-p"]).unwrap();
        assert!(stdio.vault_fence && stdio.agent_stdio);
        assert_eq!(stdio.status_fd, None);
        assert_eq!(stdio.program, Some(OsString::from("claude")));
        assert_eq!(stdio.program_args, vec![OsString::from("-p")]);

        let flags = ["--vault-fence", "--agent-stdio", "--new-session"];
        let session = parse_args(flags.into_iter().chain(["--", "zsh"])).unwrap();
        assert!(session.new_session && !stdio.new_session);
        assert_eq!(stdio.folder_fd, None);

        let flags = ["--vault-fence", "--agent-stdio", "--folder-fd", "7"];
        let folder = parse_args(flags.into_iter().chain(["--", "git"])).unwrap();
        assert_eq!(folder.folder_fd, Some(7));
    }

    #[cfg(unix)]
    #[test]
    fn the_framed_policy_ends_where_its_length_says() {
        let read = |mut bytes: &[u8]| {
            let policy = read_framed_policy(&mut bytes);
            (policy.ok(), bytes.to_vec())
        };
        assert_eq!(
            read(b"5\n{\"a\"}for the agent"),
            (Some(b"{\"a\"}".to_vec()), b"for the agent".to_vec())
        );
        let limit = goat2_sandbox::MAX_POLICY_BYTES;
        let mut largest = format!("{limit}\n").into_bytes();
        largest.resize(largest.len() + limit, b' ');
        assert_eq!(read(&largest).0.unwrap().len(), limit);
        let over = format!("{}\n", limit + 1);
        for bad in [
            "",
            "\n",
            "5",
            "5\n{}",
            "-1\n",
            "+2\n{}",
            " 2\n{}",
            "02\n{}",
            "2 \n{}",
            "0x2\n{}",
            "99999999999999999999999\n",
            &over,
        ] {
            assert_eq!(read(bad.as_bytes()).0, None, "{bad:?}");
        }
    }

    #[test]
    fn rejects_invalid_cli_arguments_fail_closed() {
        let cases: &[&[&str]] = &[
            &[],
            &["--", "/bin/echo"],
            &["--policy-fd", "0", "--", "/bin/echo"],
            &["--policy-fd", "1", "--", "/bin/echo"],
            &["--policy-fd", "2", "--", "/bin/echo"],
            &["--policy-fd", "-5", "--", "/bin/echo"],
            &["--policy-fd", "abc", "--", "/bin/echo"],
            &["--policy-fd", "3"],
            &["--policy-fd", "3", "--"],
            &["--policy-fd", "3", "--", ""],
            &["--policy-fd", "3", "--unknown", "--", "/bin/echo"],
            &["--policy-fd", "3", "--policy-fd", "4", "--", "/bin/echo"],
            &["--policy-fd", "3", "--check-only", "--", "/bin/echo"],
            &["--vault-fence", "--policy-fd", "3"],
            &["--vault-fence", "--", "/bin/echo"],
            &["--probe-machine", "--", "/bin/echo"],
            &["--vault-fence", "--probe-machine"],
            &["--agent-stdio", "--", "/bin/echo"],
            &["--agent-stdio", "--policy-fd", "3", "--", "/bin/echo"],
            &["--vault-fence", "--agent-stdio"],
            &["--vault-fence", "--agent-stdio", "--check-only"],
            &["--new-session", "--policy-fd", "3", "--", "/bin/echo"],
            &[
                "--vault-fence",
                "--folder-fd",
                "4",
                "--policy-fd",
                "3",
                "--",
                "/bin/echo",
            ],
            &["--vault-fence", "--agent-stdio", "--folder-fd"],
            &[
                "--vault-fence",
                "--agent-stdio",
                "--folder-fd",
                "2",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--agent-stdio",
                "--folder-fd",
                "4",
                "--folder-fd",
                "5",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--new-session",
                "--policy-fd",
                "3",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--agent-stdio",
                "--new-session",
                "--new-session",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--agent-stdio",
                "--agent-stdio",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--agent-stdio",
                "--policy-fd",
                "3",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--agent-stdio",
                "--status-fd",
                "4",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--vault-fence",
                "--policy-fd",
                "3",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--use-bwrap",
                "--policy-fd",
                "3",
                "--",
                "/bin/echo",
            ],
        ];

        for args in cases {
            assert!(
                parse_args(args.iter().copied()).is_err(),
                "expected parse failure for {args:?}"
            );
        }
    }
}
