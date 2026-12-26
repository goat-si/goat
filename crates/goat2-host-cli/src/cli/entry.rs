//! The `goat2` binary's entry (#5542): the CLI runs on a thread of its own with an 8 MiB stack.

use std::convert::Infallible;
use std::future::Future;

use super::{CliOutput, EXIT_ERROR};

/// Stack of the thread the CLI runs on. Windows gives a process's main thread 1 MiB and Rust gives a
/// spawned thread 2 MiB, but a debug build's host-backed commands need up to about 2.5 MiB (`mcp
/// list`, `bot list`, `ssh list`, `channel list`; `connect status` about 1.8 MiB), so on the Windows
/// main thread they died with a stack overflow before printing anything. 8 MiB is what Linux and
/// macOS give the main thread, where the same commands already ran.
pub const CLI_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Stamps `version` into goat2-host-kit's build info, runs the CLI future `cli` makes on a thread with
/// [CLI_STACK_BYTES] of stack, prints its output and exits the process with its exit code. A panic on that
/// thread ends the process as one in `main` does (its message is already printed).
pub fn run_main<C, F>(version: String, cli: C) -> !
where
    C: FnOnce() -> F + Send + 'static,
    F: Future<Output = CliOutput>,
{
    goat2_host_kit::build_info::set(version);
    let thread = std::thread::Builder::new()
        .name("goat2-cli".to_owned())
        .stack_size(CLI_STACK_BYTES)
        .spawn(move || run(cli));
    match thread {
        Ok(handle) => match handle.join() {
            Ok(never) => match never {},
            Err(panic) => std::panic::resume_unwind(panic),
        },
        Err(err) => {
            eprintln!("goat2: failed to start the CLI thread: {err}");
            std::process::exit(EXIT_ERROR);
        }
    }
}

/// The CLI as the binary's `main` ran it before #5542: it prints the output and exits with the CLI's
/// code while the runtime is still alive (an exit runs no destructors, so nothing waits for the
/// runtime to shut down).
fn run<C, F>(cli: C) -> Infallible
where
    C: FnOnce() -> F,
    F: Future<Output = CliOutput>,
{
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("goat2: failed to initialize runtime: {err}");
            std::process::exit(EXIT_ERROR);
        }
    };
    // Boxed, so the CLI's future lives on the heap instead of this thread's stack.
    let output = rt.block_on(Box::pin(cli()));
    if !output.stdout.is_empty() {
        println!("{}", output.stdout);
    }
    if !output.stderr.is_empty() {
        eprintln!("{}", output.stderr);
    }
    std::process::exit(output.exit_code);
}
