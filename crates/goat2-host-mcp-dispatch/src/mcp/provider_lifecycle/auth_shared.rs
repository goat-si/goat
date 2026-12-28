//! Shared secret-safe auth projection, validated non-shell browser opener, and argv-free
//! `aside repl --file -` human handoff launcher for Local and Remote provider auth adapters.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use goat2_contracts::{
    MachineRef, ProviderAuthInteraction, ProviderAuthPhase, ProviderAuthState, ServerProviderEntry,
};
use goat2_host_ports::mcp::provider_lifecycle::{
    ValidatedAuthUrl, build_aside_repl_stdin, validate_auth_url,
};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::OwnedMutexGuard;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

const ASIDE_LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);

/// Fixed, safe model-visible phase description (never echoes raw driver stderr or URLs).
pub(super) fn safe_phase_message(phase: &ProviderAuthPhase, is_remote: bool) -> &'static str {
    let where_str = if is_remote {
        "on the remote host"
    } else {
        "on this machine"
    };
    match phase {
        ProviderAuthPhase::Idle => "Provider sign-in is idle.",
        ProviderAuthPhase::Starting => {
            if is_remote {
                "Starting headless sign-in on the remote host."
            } else {
                "Starting provider sign-in."
            }
        }
        ProviderAuthPhase::Waiting => {
            if is_remote {
                "Waiting for sign-in completion on the remote host."
            } else {
                "Waiting for sign-in completion."
            }
        }
        ProviderAuthPhase::Verifying => "Verifying provider credentials.",
        ProviderAuthPhase::Succeeded => {
            let _ = where_str;
            "Provider sign-in succeeded."
        }
        ProviderAuthPhase::Failed => "Provider sign-in failed.",
        ProviderAuthPhase::Cancelled => "Provider sign-in cancelled.",
    }
}

/// The address of the sign-in page as the provider gave it, not checked.
fn raw_auth_url(state: &ProviderAuthState) -> Option<&str> {
    state.authorization_url.as_deref().or_else(|| {
        match state.interaction.as_ref().and_then(Option::as_ref)? {
            ProviderAuthInteraction::Browser { url, .. } => Some(url.as_str()),
            ProviderAuthInteraction::DeviceCode { url, .. } => Some(url.as_str()),
            _ => None,
        }
    })
}

/// Extract the validated sign-in URL from a `ProviderAuthState`, if any, enforcing per-driver
/// trusted OAuth hosts.
pub(super) fn extract_validated_auth_url(
    driver: &str,
    state: &ProviderAuthState,
    is_remote: bool,
) -> Result<Option<ValidatedAuthUrl>, &'static str> {
    match raw_auth_url(state) {
        Some(url) => validate_auth_url(driver, url, is_remote).map(Some),
        None => Ok(None),
    }
}

/// How long a start waits for the sign-in page when the provider shows it after its first answer.
const PAGE_WAIT: Duration = Duration::from_secs(20);
/// How long reading the sign-in once more may take before its page is opened. The run's fence is held meanwhile.
const RECHECK_WAIT: Duration = Duration::from_secs(5);

/// How the wait for the page of a sign-in went. Each carries the newest state that was read of that sign-in.
#[derive(Debug)]
pub(super) enum PageWait {
    /// It shows its page. The address is not checked yet.
    Ready(ProviderAuthState),
    /// No page follows: it is over or being verified, or it waits for a typed key.
    Ended(ProviderAuthState),
    /// There was still no page when the time was over.
    TimedOut(ProviderAuthState),
}

impl PageWait {
    /// What state decides, None while its page can still come.
    pub(super) fn decided(state: &ProviderAuthState) -> Option<Self> {
        let waits_for_key = matches!(
            state.interaction,
            Some(Some(ProviderAuthInteraction::Credentials { .. }))
        );
        match state.phase {
            ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting => {
                if raw_auth_url(state).is_some() {
                    Some(Self::Ready(state.clone()))
                } else {
                    waits_for_key.then(|| Self::Ended(state.clone()))
                }
            }
            ProviderAuthPhase::Idle
            | ProviderAuthPhase::Verifying
            | ProviderAuthPhase::Succeeded
            | ProviderAuthPhase::Failed
            | ProviderAuthPhase::Cancelled => Some(Self::Ended(state.clone())),
        }
    }
}

/// The state that a list of providers shows of the very sign-in that state is from. Another one of the account is not it.
pub(super) fn same_sign_in(
    entries: &[ServerProviderEntry],
    state: &ProviderAuthState,
) -> Option<ProviderAuthState> {
    let flow_id = state.flow_id.as_deref()?;
    let entry = entries
        .iter()
        .find(|entry| entry.instance_id == state.instance_id)?;
    let shown = entry.auth_flow.as_ref()?;
    (shown.flow_id.as_deref() == Some(flow_id)).then(|| shown.clone())
}

/// A sign-in after the wait for its page.
pub(super) struct AwaitedPage {
    pub(super) state: ProviderAuthState,
    /// The run's fence, taken again. Only with it may the page be opened.
    pub(super) fenced: Option<OwnedMutexGuard<()>>,
    pub(super) timed_out: bool,
}

/// Waits for the page of a sign-in that began without one, here or on machine. The caller let go of the run's fence. When
/// the page is there, the run is authorized again under the fence, and the sign-in is read once more, because it can have
/// ended while the fence was taken.
pub(super) async fn await_page(
    host: &Host,
    caller: &Caller,
    gate_target: Option<&str>,
    machine: Option<&MachineRef>,
    state: ProviderAuthState,
) -> Result<AwaitedPage, SurfaceResult> {
    const PATH: &str = "provider.login";
    let state = match until_page(host, machine, state, PAGE_WAIT).await {
        PageWait::Ready(state) => state,
        over => return Ok(AwaitedPage::without_page(over)),
    };
    let fenced = crate::control::gate::fence_and_authorize_write(host, caller, PATH, gate_target);
    let refused = match fenced.await {
        Ok(fenced) => match super::refused_by_fence() {
            None => {
                return Ok(match until_page(host, machine, state, RECHECK_WAIT).await {
                    PageWait::Ready(state) => AwaitedPage {
                        state,
                        fenced: Some(fenced),
                        timed_out: false,
                    },
                    over => AwaitedPage::without_page(over),
                });
            }
            Some(refused) => refused,
        },
        Err(refused) => refused,
    };
    super::audit_lifecycle(
        host,
        caller,
        PATH,
        machine,
        state.instance_id.as_str(),
        "page_not_opened",
        json!({ "loginAction": "start", "handoff": "aside" }),
    );
    Err(page_not_opened(refused, &state))
}

impl AwaitedPage {
    fn without_page(over: PageWait) -> Self {
        let (state, timed_out) = match over {
            PageWait::Ready(state) | PageWait::Ended(state) => (state, false),
            PageWait::TimedOut(state) => (state, true),
        };
        Self {
            state,
            fenced: None,
            timed_out,
        }
    }
}

async fn until_page(
    host: &Host,
    machine: Option<&MachineRef>,
    state: ProviderAuthState,
    wait: Duration,
) -> PageWait {
    match machine {
        None => super::auth_local::until_page_here(host, state, wait).await,
        Some(machine) => super::auth_remote::until_page_on(host, machine, state, wait).await,
    }
}

/// A refusal after the sign-in began. The gate's own words say that nothing ran, and its answers would keep the call's
/// clientRequestId from ever working, so both are replaced where they do not hold any more.
fn page_not_opened(refused: SurfaceResult, state: &ProviderAuthState) -> SurfaceResult {
    const BEGUN: &str = "The sign-in was started, but its page was not opened";
    const AGAIN: &str = "Call provider.login again with a new clientRequestId to open it";
    let mut answer = match refused {
        SurfaceResult::Error { error }
            if !matches!(
                error.code,
                ErrorCode::Unavailable
                    | ErrorCode::Timeout
                    | ErrorCode::ResourceExhausted
                    | ErrorCode::Internal
            ) =>
        {
            let message = if error.reason == "no_active_run" {
                format!("{BEGUN}: the calling run has ended.")
            } else {
                format!("{BEGUN}: {}", error.message)
            };
            SurfaceResult::err(error.code, error.reason, message, false)
        }
        SurfaceResult::Error { error } if error.reason != "runtime_mode_changed" => {
            SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "sign_in_page_not_opened",
                format!("{BEGUN}: the run could not be checked again. {AGAIN}."),
                false,
            )
        }
        _ => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "runtime_mode_changed",
            format!(
                "{BEGUN}: the thread's runtime mode changed, so a person has to approve it. {AGAIN} once they did."
            ),
            false,
        ),
    };
    if let SurfaceResult::Error { error } = &mut answer {
        error.details = Some(json!({
            "instanceId": state.instance_id.as_str(),
            "flowId": state.flow_id,
        }));
    }
    answer
}

/// Says in the answer of a start that its page did not come in time.
pub(super) fn note_page_timed_out(answer: &mut Value) {
    answer["pageTimedOut"] = json!(true);
    answer["message"] = json!(
        "The sign-in page could not be opened in time. Look at the sign-in with action 'status', or call provider.login again with a new clientRequestId, which goes on with a sign-in that still runs."
    );
}

/// Strictly redacted model-visible projection of a `ProviderAuthState`.
///
/// Security invariants:
/// - NEVER emits the full `authorizationUrl` (only `authorizationOrigin` during Starting/Waiting).
/// - NEVER emits `ProviderAuthInteraction::Terminal.output`.
/// - NEVER emits raw driver `message`, tokens, or OAuth codes.
#[allow(
    clippy::too_many_arguments,
    reason = "Internal projection helper shared by local and remote auth adapters"
)]
pub(super) fn project_auth_state(
    host: &Host,
    state: &ProviderAuthState,
    driver: &str,
    is_remote: bool,
    machine: Option<&MachineRef>,
    validated_origin: Option<&str>,
    browser_opened: bool,
    handoff_mode: &str,
) -> Value {
    let active = matches!(
        state.phase,
        ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting
    );
    let mut out = json!({
        "mode": if is_remote { "remote" } else { "local" },
        "instanceId": state.instance_id.as_str(),
        "driver": driver,
        "flowId": state.flow_id,
        "phase": state.phase,
        "handoffMode": handoff_mode,
        "browserOpened": browser_opened,
        "message": safe_phase_message(&state.phase, is_remote),
    });
    if let Some(obj) = out.as_object_mut() {
        if let Some(m) = machine {
            obj.insert("machine".to_owned(), json!(m));
        }
        if let Some(failure) = super::check_wait::failure_value(state) {
            obj.insert("failure".to_owned(), failure);
        }
        if active && let Some(origin) = validated_origin {
            obj.insert("authorizationOrigin".to_owned(), json!(origin));
        }
        if active && let Some(interaction) = state.interaction.as_ref().and_then(Option::as_ref) {
            match interaction {
                ProviderAuthInteraction::Browser {
                    id,
                    requires_consent,
                    accepts_callback,
                    ..
                } => {
                    obj.insert("interactionId".to_owned(), json!(id));
                    obj.insert("interactionKind".to_owned(), json!("browser"));
                    obj.insert("requiresConsent".to_owned(), json!(requires_consent));
                    obj.insert(
                        "acceptsCallback".to_owned(),
                        json!(accepts_callback.unwrap_or(false)),
                    );
                }
                ProviderAuthInteraction::DeviceCode { id, user_code, .. } => {
                    obj.insert("interactionId".to_owned(), json!(id));
                    obj.insert("interactionKind".to_owned(), json!("deviceCode"));
                    obj.insert(
                        "deviceCode".to_owned(),
                        json!({
                            "verificationOrigin": validated_origin,
                            "userCode": user_code,
                        }),
                    );
                }
                ProviderAuthInteraction::Credentials { id, fields } => {
                    obj.insert("interactionId".to_owned(), json!(id));
                    obj.insert("interactionKind".to_owned(), json!("credentials"));
                    let field_meta: Vec<Value> = fields
                        .iter()
                        .map(|f| {
                            json!({
                                "name": f.name,
                                "label": f.label,
                                "secret": f.secret,
                            })
                        })
                        .collect();
                    obj.insert("credentialFields".to_owned(), json!(field_meta));
                }
                ProviderAuthInteraction::Terminal { id, .. } => {
                    obj.insert("interactionId".to_owned(), json!(id));
                    obj.insert("interactionKind".to_owned(), json!("terminal"));
                }
            }
        }
    }
    crate::control::redact_host_value(host, &mut out);
    out
}

/// Host-side browser launch is intentionally not performed directly by the Rust daemon (to obey
/// GOAT's `os-side-effect-apis` rule: only an explicit user click in the GOAT UI or an approved
/// `handoff: "aside"` opens a browser tab). Returns `false` so callers instruct the user to open
/// Provider Authentication in the GOAT UI or request `handoff: "aside"`.
pub(super) fn open_local_browser(_validated: &ValidatedAuthUrl) -> Result<(), &'static str> {
    Err("use GOAT UI or explicit handoff: aside to open browser sign-in")
}

/// Discover the `aside` CLI executable safely (`~/.local/bin/aside` or `PATH` via `split_paths`).
pub(super) fn find_aside_binary() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(aside) = ASIDE.with_borrow(Clone::clone) {
        return aside;
    }
    let mut candidates = Vec::new();
    if let Some(home) = goat2_engine_api::home::home_dir() {
        candidates.push(home.join(".local").join("bin").join("aside"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in goat2_engine_api::path_env::split_paths(&path) {
            #[cfg(windows)]
            candidates.push(dir.join("aside.exe"));
            #[cfg(not(windows))]
            candidates.push(dir.join("aside"));
        }
    }
    candidates.into_iter().find(|p| is_executable_file(p))
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
thread_local! {
    /// What [find_aside_binary] finds in a test. The outer None means that it looks as always.
    static ASIDE: std::cell::RefCell<Option<Option<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

/// Gives back what the thread had before when it is dropped.
#[cfg(all(test, unix))]
pub(super) struct AsideForTest(Option<Option<PathBuf>>);

#[cfg(all(test, unix))]
impl Drop for AsideForTest {
    fn drop(&mut self) {
        ASIDE.replace(self.0.take());
    }
}

/// Let this thread find program as Aside, or none, so no test opens the person's own.
#[cfg(all(test, unix))]
pub(super) fn aside_for_this_thread(program: Option<PathBuf>) -> AsideForTest {
    AsideForTest(ASIDE.replace(Some(program)))
}

fn aside_not_available() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::FailedPrecondition,
        "aside_not_available",
        "Aside CLI is not installed on this machine. Use handoff:'auto' or 'browser' instead.",
        false,
    )
}

/// The refusal of a start whose page could not be opened anyway, so nobody waits for it.
pub(super) fn refused_without_aside() -> Option<SurfaceResult> {
    find_aside_binary().is_none().then(aside_not_available)
}

/// Launch `aside repl --file -` with the validated URL piped over private stdin (zero URL in argv,
/// zero temp files on disk, zero LLM reading untrusted pages, bounded 15s launch timeout).
pub(super) async fn launch_aside_human_handoff(
    validated: &ValidatedAuthUrl,
) -> Result<(), SurfaceResult> {
    let Some(aside_bin) = find_aside_binary() else {
        return Err(aside_not_available());
    };
    let stdin_script = build_aside_repl_stdin(&validated.full_url).map_err(|msg| {
        SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_auth_url", msg, false)
    })?;
    run_aside_repl_stdin(&aside_bin, &stdin_script).await
}

/// Testable helper that spawns `<aside_bin> repl --file -` and pipes `stdin_script` with
/// process-group / kill-on-drop isolation and a hard launch timeout.
pub(super) async fn run_aside_repl_stdin(
    aside_bin: &Path,
    stdin_script: &str,
) -> Result<(), SurfaceResult> {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    // It drives the person's own browser, so it cannot run behind the Vault fence.
    let start = goat2_host_kit::fenced_start::unfenced(aside_bin).await;
    let (program, first) = start.map_err(|error| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "vault_fence",
            format!("Aside was not started while the Vault fence is on: {error}"),
            false,
        )
    })?;
    let mut std_cmd = std::process::Command::new(program);
    std_cmd.no_console_window();
    std_cmd
        .args(first)
        .args(["repl", "--file", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    goat2_engine_api::process::scrub_host_runtime_env(&mut std_cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        std_cmd.process_group(0);
    }
    let mut cmd = tokio::process::Command::from(std_cmd);
    cmd.kill_on_drop(true);
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "aside_launch_failed",
            "Could not launch Aside CLI for provider sign-in handoff.",
            false,
        )
    })?;
    #[cfg(windows)]
    let _win_job = goat2_engine_api::windows_job::own(&child).ok();

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(stdin_script.as_bytes()).await;
        let _ = stdin.shutdown().await;
    }

    let waited = tokio::time::timeout(ASIDE_LAUNCH_TIMEOUT, child.wait()).await;
    match waited {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(_)) => Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "aside_handoff_failed",
            "Aside Browser handoff did not complete. Open the sign-in URL in your browser instead.",
            false,
        )),
        Ok(Err(_)) | Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = child.id()
                && pid > 1
            {
                // SAFETY: child is unreaped and leads its own process group.
                unsafe {
                    libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                }
            }
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(SurfaceResult::err(
                ErrorCode::Timeout,
                "aside_handoff_timeout",
                "Aside Browser handoff timed out. Complete sign-in directly in your browser.",
                true,
            ))
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn aside_repl_pipes_url_over_stdin_never_argv() {
        let dir = tempfile::tempdir().unwrap();
        let argv_file = dir.path().join("argv.txt");
        let stdin_file = dir.path().join("stdin.txt");
        let fake_aside = dir.path().join("aside");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\ncat > '{}'\n",
            argv_file.display(),
            stdin_file.display()
        );
        std::fs::write(&fake_aside, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_aside, std::fs::Permissions::from_mode(0o755)).unwrap();

        let url = "https://accounts.google.com/o/oauth2/auth?state=secret-state-123";
        let stdin_payload = build_aside_repl_stdin(url).unwrap();
        run_aside_repl_stdin(&fake_aside, &stdin_payload)
            .await
            .expect("fake aside succeeds");

        let argv = std::fs::read_to_string(&argv_file).unwrap();
        let stdin_got = std::fs::read_to_string(&stdin_file).unwrap();
        assert!(
            !argv.contains("accounts.google.com"),
            "URL leaked into argv: {argv}"
        );
        assert!(
            !argv.contains("secret-state-123"),
            "state leaked into argv: {argv}"
        );
        assert_eq!(
            argv.lines().collect::<Vec<_>>(),
            vec!["repl", "--file", "-"]
        );
        assert!(stdin_got.contains(
            "openTab(\"https://accounts.google.com/o/oauth2/auth?state=secret-state-123\")"
        ));
        assert!(stdin_got.contains("handOff(tab,"));
    }
}
