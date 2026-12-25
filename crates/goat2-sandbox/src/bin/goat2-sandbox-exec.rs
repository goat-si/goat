//! Fail-closed OS sandbox launcher (`goat2-sandbox-exec`).
//!
//! Usage:
//!   `goat2-sandbox-exec --policy-fd <N> -- <program> [args...]`
//!   `goat2-sandbox-exec --policy-fd <N> --check-only`
//!   `goat2-sandbox-exec --vault-fence --policy-fd <N> -- <program> [args...]`
//!   `goat2-sandbox-exec --vault-fence --policy-fd <N> --check-only`
//!   `goat2-sandbox-exec --vault-fence --agent-stdio [--new-session] [--folder-fd <N>] -- <program> [args...]`
//!   `goat2-sandbox-exec --probe-machine`
//!   `goat2-sandbox-exec --compile-vault-fence`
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
//! `goat2-sandbox-exec --compile-vault-fence` takes nothing else either. It reads a framed policy from standard input, as with
//! `--agent-stdio`, and writes the compiled profile of that fence to standard output. It starts nothing. Only macOS has one.
//!
//! `--compiled-profile`, only with `--agent-stdio`, says that such a profile follows the policy, framed in the same way. It is
//! used when it belongs to the fence that is put up now, and otherwise makes no difference.
//!
//! When the program itself cannot be started, although the fence is up, a `--vault-fence` launcher exits with 126, because 1 can
//! be an answer of the program.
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
//! `goat2-sandbox-exec --self-check --policy-fd <N> [--use-bwrap]` puts the sandbox up for real, tries to reach
//! descriptors, servers and shared memory of this machine from inside, and prints a JSON report. Exit code 0 means
//! that nothing was reachable. Every ordinary launch without `--use-bwrap` runs the cheap part of these checks
//! itself just before it starts the program.
//!
//! Named loopback ports on Linux and host lists (`allowlist`) start a helper process outside the sandbox
//! (goat2_sandbox::broker). With `--use-bwrap` the status descriptor says `exec` before that helper is ready: if it
//! then fails, the program is killed or runs without a network.
//!
//! Security invariants:
//! - Never reads policy paths, flags, or bypass switches from any environment variable.
//! - Rejects `--policy-fd <N>` with `N < 3`.
//! - Enforces strict bounded reads (`MAX_POLICY_BYTES`), `deny_unknown_fields`, and full validation.
//! - Closes the policy fd and all extra descriptors (`>= 3`) before executing the target.
//! - Scrubs the process environment, applies resource limits, and installs the OS sandbox before `exec`.

use std::ffi::OsString;
use std::process::ExitCode;

#[path = "goat2-sandbox-exec/probe.rs"]
mod probe;

#[derive(Debug, PartialEq, Eq)]
struct CliArgs {
    policy_fd: i32,
    status_fd: Option<i32>,
    argv0: Option<OsString>,
    check_only: bool,
    use_bwrap: bool,
    self_check: bool,
    vault_fence: bool,
    /// The policy comes from standard input and the status goes to standard output. `policy_fd` and
    /// `status_fd` are then unused.
    agent_stdio: bool,
    /// The program leads a session of its own.
    new_session: bool,
    /// An open folder to start in.
    folder_fd: Option<i32>,
    /// A compiled profile follows the policy.
    compiled_profile: bool,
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
    let mut self_check = false;
    let mut vault_fence = false;
    let mut agent_stdio = false;
    let mut new_session = false;
    let mut folder_fd: Option<i32> = None;
    let mut compiled_profile = false;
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
        } else if text == "--self-check" {
            if self_check {
                return Err("duplicate --self-check flag".to_string());
            }
            self_check = true;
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
        } else if text == "--compiled-profile" {
            if compiled_profile {
                return Err("duplicate --compiled-profile flag".to_string());
            }
            compiled_profile = true;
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
    } else if compiled_profile {
        return Err("--compiled-profile requires --agent-stdio".to_string());
    }
    let policy_fd = policy_fd.ok_or_else(|| "missing required --policy-fd <N> flag".to_string())?;

    if vault_fence && use_bwrap {
        return Err("--vault-fence cannot be combined with --use-bwrap".to_string());
    }
    if self_check && (vault_fence || check_only || status_fd.is_some() || argv0.is_some()) {
        return Err("--self-check only goes with --policy-fd and --use-bwrap".to_string());
    }
    if check_only || self_check {
        if saw_separator || program.is_some() {
            return Err("a check cannot be combined with a target command".to_string());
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
        self_check,
        vault_fence,
        agent_stdio,
        new_session,
        folder_fd,
        compiled_profile,
        program,
        program_args,
    })
}

/// Why `--vault-fence` started nothing.
enum NotStarted {
    Fence(String),
    /// The fence was up. The program could not be run.
    #[cfg(unix)]
    Program(String),
}

impl NotStarted {
    /// The code a shell gives for a program that it found and could not run.
    #[cfg(unix)]
    const PROGRAM_CODE: u8 = 126;

    fn told(self) -> ExitCode {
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
fn run_vault_fence(args: CliArgs) -> Result<(), NotStarted> {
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

/// Only Linux needs the name of the program: it looks for it behind the fence before it answers. Only macOS has a use for a
/// compiled profile.
#[cfg(unix)]
fn put_up_vault_fence(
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
fn run_vault_fence(_args: CliArgs) -> Result<(), NotStarted> {
    Err(NotStarted::Fence(
        "--vault-fence is only supported on Linux and macOS".to_string(),
    ))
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
fn read_framed(largest: usize) -> std::io::Result<Vec<u8>> {
    read_block(&mut *unbuffered(0), largest)
}

/// `--compile-vault-fence`. The host ends this process when it takes too long.
#[cfg(target_os = "macos")]
fn run_compile() -> Result<(), String> {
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
fn run_compile() -> Result<(), String> {
    Err("only macOS has a compiled profile".to_string())
}

/// A decimal length, a newline and that many bytes. Reads nothing beyond them.
#[cfg(unix)]
fn read_block(input: &mut impl std::io::Read, largest: usize) -> std::io::Result<Vec<u8>> {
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

#[cfg(unix)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run(args: CliArgs) -> Result<(), String> {
    use std::path::Path;

    use goat2_sandbox::confinement::{
        Confinement, Side, probe, split_for_self_check, verify_launch,
    };
    use goat2_sandbox::{
        DEFAULT_HELPER_OOM_SCORE_ADJ, ImmutableSafetyGate, apply_helper_oom_score_adj,
        apply_open_files_limit, apply_rlimits_but_open_files, candidate_home_dirs_with_policy,
        clear_process_environment, close_extra_fds, mask_process_environ_secrets_in_place,
        read_policy_from_fd, resolve_exec_target_preserving_argv0, restore_default_sigpipe,
        suppress_sigpipe, validate_os_sandbox_plan,
    };

    // 0. Harden launcher process: suppress SIGPIPE during setup/status writes and raise
    //    Linux oom_score_adj so sandbox helpers are reaped before the host under OOM.
    let _ = suppress_sigpipe();
    let _ = apply_helper_oom_score_adj(DEFAULT_HELPER_OOM_SCORE_ADJ);

    // 0a. A self-check goes on in a copy of this process and ends with its probes.
    let canaries = if args.self_check {
        match split_for_self_check().map_err(|e| format!("self-check failed: {e}"))? {
            Side::Inside(canaries) => Some(canaries),
            Side::Outside(None) => return Err("the sandbox could not be put up".to_string()),
            Side::Outside(Some((ok, report))) => {
                println!("{report}");
                std::process::exit(i32::from(!ok));
            }
        }
    } else {
        None
    };

    // 0b. The status descriptor must not reach the program: close-on-exec.
    if let Some(fd) = args.status_fd {
        close_on_exec(fd).map_err(|err| format!("status fd {fd}: {err}"))?;
    }

    // 1. Read & validate policy from --policy-fd (closes the fd immediately).
    let mut policy =
        read_policy_from_fd(args.policy_fd).map_err(|e| format!("policy load failed: {e}"))?;

    // 1b. Inside Bubblewrap the probes run as a program of their own: this one, readable there.
    let self_program = std::env::current_exe().map_err(|e| format!("no launcher path: {e}"))?;
    #[cfg(target_os = "linux")]
    if canaries.is_some() && args.use_bwrap {
        policy.read_paths.push(self_program.clone());
    }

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

    let (program, program_args) = match (&canaries, args.program) {
        (Some(canaries), _) => {
            let mut probe_args = vec![OsString::from(PROBE_FLAG)];
            probe_args.extend(canaries.to_args().map(OsString::from));
            let policy = serde_json::to_string(&policy).map_err(|e| e.to_string())?;
            probe_args.push(policy.into());
            (self_program.into_os_string(), probe_args)
        }
        (None, Some(program)) => (program, args.program_args),
        (None, None) => return Err("missing target program".to_string()),
    };

    // 5. Snapshot & scrub inherited environment, enforce POSIX exec hijacking checks (preserving
    //    BusyBox argv[0] and absolute paths containing `=`), mask `/proc/self/environ` secret
    //    values in-place, then wipe env.
    let mut inherited: Vec<(String, String)> = std::env::vars().collect();
    let mut scrubbed_env = policy
        .scrub_environment(&inherited)
        .map_err(|e| format!("environment scrub failed: {e}"))?;
    // The network helper is a copy of this process that lives on, so nothing the program may not see stays in memory.
    for (_, value) in &mut inherited {
        forget(value);
    }
    drop(inherited);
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
    // 5b. Judge the command itself. The policy can only refuse more than the sandbox already does.
    if let (Some(shell), None) = (&policy.shell, &canaries) {
        let cwd = policy
            .working_dir
            .clone()
            .or_else(|| std::env::current_dir().ok());
        let resolved = resolve_program(Path::new(&program), scrubbed_env.get("PATH"));
        shell
            .enforce(&goat2_sandbox::shell_policy::ShellInvocation {
                program: &program,
                resolved: resolved.as_deref(),
                argv0: &effective_argv0,
                args: &program_args,
                cwd: cwd.as_deref(),
            })
            .map_err(|e| format!("shell policy refused: {e}"))?;
    }
    policy.shell = None;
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

    // 7b. Start the network helper where the policy needs one: outside the sandbox and its limits, and after the
    //     host's environment is gone. It leaves with this process and whatever this process becomes.
    #[cfg(target_os = "linux")]
    let gate = if args.use_bwrap {
        goat2_sandbox::broker::start_for_bwrap(&policy, &mut scrubbed_env)
            .map_err(|e| format!("network helper failed: {e}"))?
    } else {
        None
    };
    let enforced = if args.use_bwrap {
        policy.clone()
    } else {
        goat2_sandbox::broker::start(&policy, &mut scrubbed_env)
            .map_err(|e| format!("network helper failed: {e}"))?
    };

    // 8. Enforce POSIX resource limits.
    let limit_failed = |e| format!("rlimit enforcement failed: {e}");
    apply_rlimits_but_open_files(&policy.limits).map_err(limit_failed)?;

    // 9. Optional Linux Bubblewrap path: skip pre-exec `apply_linux` (which blocks unshare/mount)
    //    and hand sealed memfds (--args, --seccomp, --ro-bind-data) directly to trusted `bwrap`.
    if args.use_bwrap {
        #[cfg(target_os = "linux")]
        {
            apply_open_files_limit(&policy.limits).map_err(limit_failed)?;
            // Restore default SIGPIPE before exec'ing bwrap so child processes never inherit SIG_IGN.
            let _ = restore_default_sigpipe();
            return goat2_sandbox::exec_bwrap_sandbox(
                &enforced,
                &captured_homes,
                &scrubbed_env,
                &program,
                &program_args,
                args.status_fd,
                gate,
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
    goat2_sandbox::apply_seatbelt_for_homes(&enforced, &captured_homes)
        .map_err(|e| format!("OS sandbox enforcement failed: {e}"))?;
    #[cfg(target_os = "linux")]
    {
        let _ = &captured_homes;
        if goat2_sandbox::linux::needs_private_network(&enforced.network) {
            goat2_sandbox::apply_linux_in_private_network(&enforced)
        } else {
            goat2_sandbox::apply_linux(&enforced)
        }
        .map_err(|e| format!("OS sandbox enforcement failed: {e}"))?;
    }

    // 10b. Try to get out before the program can. A self-check ends here.
    if let Some(canaries) = &canaries {
        std::process::exit(probe(&enforced, Confinement::Native, canaries).into());
    }
    verify_launch(&enforced).map_err(|e| format!("OS sandbox verification failed: {e}"))?;
    apply_open_files_limit(&policy.limits).map_err(limit_failed)?;

    // 11. Replace process image with target program, preserved argv[0], and scrubbed environment.
    if let Some(fd) = args.status_fd {
        write_status(fd, "exec\n");
    }
    let _ = restore_default_sigpipe();
    let err = become_program(&program, &effective_argv0, &program_args, &scrubbed_env);
    Err(format!("exec failed for {program:?}: {err}"))
}

/// Replace this process with the program. It returns only when that failed.
#[cfg(unix)]
fn become_program(
    program: &std::ffi::OsStr,
    argv0: &std::ffi::OsStr,
    args: &[OsString],
    environment: &std::collections::BTreeMap<String, String>,
) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(program)
        .arg0(argv0)
        .args(args)
        .env_clear()
        .envs(environment)
        .exec()
}

/// The file the program's name leads to, links followed. None if there is none, which exec reports.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn resolve_program(program: &std::path::Path, path: Option<&String>) -> Option<std::path::PathBuf> {
    if program.as_os_str().as_encoded_bytes().contains(&b'/') {
        return std::fs::canonicalize(program).ok();
    }
    path?
        .split(':')
        .map(|folder| std::path::Path::new(folder).join(program))
        .find(|file| file.is_file())
        .and_then(|file| std::fs::canonicalize(file).ok())
}

/// First argument of the process a self-check runs inside Bubblewrap. It only tries to get out.
const PROBE_FLAG: &str = "--self-check-probe";

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_probe(args: &[OsString]) -> Option<ExitCode> {
    use goat2_sandbox::confinement::{Canaries, Confinement, probe};

    let args: Vec<&str> = args.iter().map(|arg| arg.to_str()).collect::<Option<_>>()?;
    let (policy, canaries) = args.split_last()?;
    let policy = goat2_sandbox::SandboxPolicy::from_json_slice(policy.as_bytes()).ok()?;
    let canaries = Canaries::from_args(canaries)?;
    Some(probe(&policy, Confinement::Container, &canaries).into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn run_probe(_args: &[OsString]) -> Option<ExitCode> {
    None
}

/// Overwrite a string before its memory is given back.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn forget(value: &mut str) {
    // SAFETY: zero bytes are valid UTF-8.
    for byte in unsafe { value.as_bytes_mut() } {
        // SAFETY: a plain write to a live byte, which the compiler may not leave out.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

#[cfg(windows)]
fn run(_args: CliArgs) -> Result<(), String> {
    Err(
        "goat2-sandbox-exec POSIX `--policy-fd` exec launcher is unsupported on Windows; \
         use Windows AppContainer + JobObject process creation APIs directly"
            .to_string(),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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
        return match probe::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("goat2-sandbox-exec: {msg}");
                ExitCode::from(1)
            }
        };
    }
    if std::env::args_os().skip(1).eq(["--compile-vault-fence"]) {
        return match run_compile() {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("goat2-sandbox-exec: {msg}");
                ExitCode::from(1)
            }
        };
    }
    let mut raw = std::env::args_os().skip(1);
    if raw.next().is_some_and(|flag| flag == PROBE_FLAG) {
        let code = run_probe(&raw.collect::<Vec<_>>());
        return code.unwrap_or(ExitCode::from(2));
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
            Err(not_started) => not_started.told(),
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
            let policy = read_block(&mut bytes, goat2_sandbox::MAX_POLICY_BYTES);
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
            &["--compile-vault-fence", "--", "/bin/echo"],
            &[
                "--vault-fence",
                "--compiled-profile",
                "--policy-fd",
                "3",
                "--",
                "/bin/echo",
            ],
            &[
                "--vault-fence",
                "--agent-stdio",
                "--compiled-profile",
                "--compiled-profile",
                "--",
                "/bin/echo",
            ],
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
