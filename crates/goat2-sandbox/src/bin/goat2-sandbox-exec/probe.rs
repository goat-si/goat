//! Whether this machine can put up the whole Vault fence.

#[cfg(unix)]
use super::fence::{harden_launcher, put_up_vault_fence, write_all_to_stdout};

/// `--probe-machine`. Exits with 0 only when the whole fence can be put up.
#[cfg(unix)]
pub(super) fn run() -> Result<(), String> {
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
    put_up_vault_fence(probe.policy(), Some(SHELL.as_ref()), None)?;
    let _ = goat2_sandbox::restore_default_sigpipe();
    let err = std::process::Command::new(SHELL)
        .args(["-c", ":"])
        .env_clear()
        .exec();
    Err(failed(SHELL, err))
}

#[cfg(not(unix))]
pub(super) fn run() -> Result<(), String> {
    println!(
        "{}",
        goat2_sandbox::FenceUnavailable::SystemUnsupported
            .status_line()
            .trim_end()
    );
    Err("only Linux and macOS have a Vault fence".to_string())
}
