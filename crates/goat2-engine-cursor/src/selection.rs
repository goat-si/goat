//! Select the Cursor CLI before giving it instance arguments or credentials.
//! Only a read-only version check may advance to another program.

use crate::probe::{GROK_MESSAGE, parse_version, run};
use crate::unified::child_var;
use goat2_engine_api::cli::{is_cursor_version, node_startup_cause};
use goat2_engine_api::{EngineError, ProviderTarget, TerminalLaunch};
use goat2_engine_sdk::process::Launch;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const VERSION_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) const VERSION_AUTH: &str =
    "The Cursor CLI requires authentication to check its version.";

pub(crate) enum Failure {
    Authentication,
    Launch(io::ErrorKind),
    Grok {
        program: PathBuf,
        version: Option<String>,
    },
    Rejected(String),
}

impl Failure {
    fn into_engine_error(self) -> EngineError {
        match self {
            Self::Launch(io::ErrorKind::TimedOut) => {
                EngineError::StartFailed("Cursor CLI was slow to respond. Try again.".into())
            }
            Self::Authentication => EngineError::StartFailed(VERSION_AUTH.into()),
            Self::Grok { .. } => EngineError::Unavailable(GROK_MESSAGE.into()),
            Self::Launch(_) => EngineError::Unavailable("Cursor CLI could not be started.".into()),
            Self::Rejected(message) => EngineError::Unavailable(message),
        }
    }
}

/// Includes absolute pins, plus the full shim names returned on Windows.
fn cursor_name(program: &Path) -> bool {
    program
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("agent")
                || name.eq_ignore_ascii_case(crate::args::DEFAULT_PROGRAM)
        })
}

/// An unknown agent may not see provider keys (even inherited ones), MCP wiring,
/// arbitrary instance settings, or user-supplied arguments. Keep only the runtime
/// and path settings needed to run the same executable as the real child.
fn identity_launch(launch: &Launch) -> Launch {
    let mut check = Launch::new(&launch.program)
        .without_host_identity()
        .arg("--version");
    check.cwd.clone_from(&launch.cwd);
    // SDK applies prefix removals to the inherited environment before env_set.
    check.env_remove_prefixes.push(String::new());
    for name in [
        "PATH",
        "PATHEXT",
        "HOME",
        "USERPROFILE",
        "SYSTEMROOT",
        "WINDIR",
        "LOCALAPPDATA",
        "TMPDIR",
        "TMP",
        "TEMP",
    ] {
        if let Some(value) = child_var(launch, name) {
            check.env_set.push((name.into(), value));
        }
    }
    check.env_set.push(("NO_COLOR".into(), "1".into()));
    check
}

// An auth response is an interaction, even if the version command exits
// nonzero. Never try another executable or forward the text it printed.
fn auth_refusal(output: &str) -> bool {
    let lower = output.to_ascii_lowercase().replace(['-', '_'], " ");
    [
        "unauthorized",
        "unauthorised",
        "unauthenticated",
        "authentication required",
        "authentication failed",
        "not authenticated",
        "not logged in",
        "not signed in",
        "login required",
        "sign in required",
        "invalid api key",
        "incorrect api key",
        "token expired",
        "api key expired",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
        || output
            .split_whitespace()
            .any(|word| matches!(word.trim_matches([':', '(', ')']), "401" | "403"))
}

async fn check(launch: &Launch, timeout: Duration) -> Result<Option<String>, Failure> {
    let named = cursor_name(&launch.program);
    let isolated = named.then(|| identity_launch(launch));
    let command = isolated.as_ref().unwrap_or(launch);
    let (ok, text, stderr) = run(command, timeout)
        .await
        .map_err(|e| Failure::Launch(e.kind()))?;
    if auth_refusal(&text) || auth_refusal(&stderr) {
        return Err(Failure::Authentication);
    }
    if !ok {
        return Err(Failure::Rejected(
            node_startup_cause(&stderr)
                .unwrap_or_else(|| "Cursor CLI version check failed.".into()),
        ));
    }
    let output = if text.trim().is_empty() {
        &stderr
    } else {
        &text
    };
    if [&text, &stderr].iter().any(|stream| {
        let lower = stream.to_ascii_lowercase();
        lower.contains("grok") || lower.contains("[unified]")
    }) {
        return Err(Failure::Grok {
            program: launch.program.clone(),
            version: parse_version(output),
        });
    }
    let version = parse_version(output);
    if named && (!is_cursor_version(output) || version.is_none()) {
        return Err(Failure::Rejected(
            "This program could not be identified as the Cursor CLI.".into(),
        ));
    }
    Ok(version)
}

/// Pin one spelling for status, model discovery and any login verification.
pub(crate) async fn select(
    target: &ProviderTarget,
) -> Result<(ProviderTarget, Option<String>), Failure> {
    let mut launch =
        crate::args::instance_command(target, "--version").map_err(Failure::Rejected)?;
    let version = select_program(&mut launch).await?;
    let mut pinned = target.clone();
    pinned.launch.get_or_insert_with(Default::default).binary = Some(launch.program);
    Ok((pinned, version))
}

async fn select_program(launch: &mut Launch) -> Result<Option<String>, Failure> {
    let deadline = tokio::time::Instant::now() + VERSION_TIMEOUT;
    let mut failure = Failure::Launch(io::ErrorKind::NotFound);
    for program in launch.cli_candidates() {
        launch.program = program;
        let Some(remaining) = deadline.checked_duration_since(tokio::time::Instant::now()) else {
            return Err(Failure::Launch(io::ErrorKind::TimedOut));
        };
        match check(launch, remaining).await {
            Ok(version) => return Ok(version),
            Err(error @ (Failure::Launch(io::ErrorKind::TimedOut) | Failure::Authentication)) => {
                return Err(error);
            }
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

pub(crate) async fn for_action(target: &ProviderTarget) -> Result<ProviderTarget, EngineError> {
    if !cursor_name(&crate::args::program(target.launch.as_ref())) {
        // A custom wrapper can define its own invocation contract.
        return Ok(target.clone());
    }
    select(target)
        .await
        .map(|(pinned, _)| pinned)
        .map_err(Failure::into_engine_error)
}

pub(crate) async fn check_acp(
    program: &Path,
    spec: &goat2_engine_api::SessionSpec,
) -> Result<(), EngineError> {
    if !cursor_name(program) {
        return Ok(());
    }
    let mut launch = crate::args::base_launch(spec.launch(), Some(Path::new(&spec.engine.cwd)));
    launch.program = program.to_owned();
    check(&launch, VERSION_TIMEOUT)
        .await
        .map(|_| ())
        .map_err(Failure::into_engine_error)
}

/// The host asks for this handoff synchronously, off its async runtime. Check
/// the program without starting the interactive session or passing its ID.
pub(crate) fn pin_terminal(
    terminal: &mut TerminalLaunch,
    target: &ProviderTarget,
    cwd: &Path,
) -> Result<(), EngineError> {
    if !cursor_name(&terminal.program) {
        return Ok(());
    }
    let mut launch = crate::args::base_launch(target.launch.as_ref(), Some(cwd));
    launch.program.clone_from(&terminal.program);
    let failed = || EngineError::StartFailed("Could not check the Cursor CLI.".into());
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| failed())?;
                runtime
                    .block_on(select_program(&mut launch))
                    .map_err(Failure::into_engine_error)
            })
            .map_err(|_| failed())?
            .join()
            .map_err(|_| failed())?
    })?;
    // The terminal relay bypasses the SDK, so include the script for a Node-backed shim.
    #[cfg(windows)]
    if let Some(shim) = goat2_engine_api::windows_shim::resolve_on_host(
        &launch.program,
        child_var(&launch, "PATH").as_deref(),
        child_var(&launch, "PATHEXT").as_deref(),
    ) {
        let (program, mut leading) = shim.into_parts();
        leading.append(&mut terminal.args);
        terminal.args = leading;
        launch.program = program;
    } else if launch
        .program
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        // A shim replaced after its version check must not go through cmd.exe.
        return Err(failed());
    }
    terminal.program = launch.program;
    Ok(())
}
