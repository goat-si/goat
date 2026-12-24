//! Antigravity sign-in from provider settings: v1 `makeAntigravityAuth` with the `agy` CLI's
//! code login (goat-si/goat 916b5ccc1b2):
//! - `apps/server/src/provider/AntigravityAuth.ts` (`runSignIn` :336-406, the code login link and
//!   message :410-434, `respond` :553-583, the interaction :676-690, `safeAuthFailure` messages,
//!   `AUTH_TIMEOUT_MS` 300 s)
//! - `apps/server/src/provider/Drivers/AntigravityDriver.ts:508-603` (`codeLogin`: `agy acp --login`
//!   with the instance's profile, without `DISPLAY`/`WAYLAND_DISPLAY`, the first
//!   `https://accounts.google.com/` line on stdout as the link, the code on stdin, exit 0 = stored),
//!   `:648-659` (after it, a session confirms the account and lists its models: v1
//!   `onAuthenticated` -> `publishCatalog`)
//!
//! The runtime with a harness (`agy_acp_server`) signs in through ACP `authenticate` with GOAT's
//! browser helper and a loopback redirect in v1; that path is not carried (a thread's session still
//! shows its sign-in link).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{
    CredentialOwner, ProviderAuthMethod, ProviderAuthMethodType, ProviderAuthPhase,
    ProviderAuthResponse, ProviderAuthState, ProviderSetup,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::antigravity::AntigravityInstallation;
use super::antigravity_auth::{
    AntigravityAuthConfig, AntigravityAuthMethod, AntigravityCredentialStorage,
    AuthorizationUrlKind, clear_stale_override_auth_state, cli_scope_args, login_response,
    parse_authorization_url, sync_system_login_file_into_profile,
};
use crate::engine::AcpEngineFactory;
use crate::flavor::ObservedAccount;
use crate::probe::antigravity::{
    LOGIN_STATUS_TIMEOUT, RuntimeError, catalog_check, hold_catalog, instance_of,
    probe_antigravity_login_status, runtime_and_command, select_cli,
};
use crate::sign_in::{SIGN_OUT_TIMEOUT, SignInAction, SignInOutcome, SignInRun, run_on_agent};

/// v1 AntigravityAuth.ts:49.
pub const LOGIN_CODE_FIELD: &str = "code";
const LOGIN_CODE_LABEL: &str = "Code from the Antigravity page";
const CODE_MESSAGE: &str =
    "Open the Google sign-in link, then paste the code from the Antigravity page here.";
const BAD_CODE: &str = "Paste the code from the Antigravity page, or that page's full URL.";
const WAITING_FOR_GOOGLE: &str = "Waiting for Google to finish sign-in.";
const CHECKING: &str = "Checking Antigravity access and models.";
const START_FAILED: &str = "Could not start Antigravity sign-in.";
const NOT_FINISHED: &str = "Antigravity could not finish Google sign-in. Start sign-in again.";
const FAILED: &str = "Google sign-in failed. Start sign-in again.";
const NO_CODE_LOGIN: &str = "This Antigravity runtime signs in from a thread: start a thread with Antigravity and open its sign-in link. Sign-in from settings needs the agy CLI.";
const LOGOUT_UNSUPPORTED: &str =
    "This Antigravity version does not support sign-out. Update the provider.";
const LOGOUT_TIMED_OUT: &str = "Antigravity sign-out timed out.";
const LOGOUT_FAILED: &str = "Antigravity sign-out failed. Try again.";
const SIGNED_OUT: &str = "Signed out of Google.";
/// The longest stdout line read while waiting for the link (v1 16384 per line).
const MAX_LINE: usize = 16_384;
/// Maximum wait for `agy acp --login` to emit the Google sign-in URL on stdout.
const CODE_LOGIN_URL_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum wait for `agy acp --login` to finish exchanging the code and exit after stdin closes.
const CODE_LOGIN_EXIT_TIMEOUT: Duration = Duration::from_secs(60);
const CODE_LOGIN_TIMED_OUT: &str = "Antigravity sign-in timed out. Start sign-in again.";

#[derive(Debug, PartialEq, Eq)]
enum CappedLine {
    Line(String),
    TooLong,
    Eof,
}

/// Read one `\n`-terminated line up to `max_bytes` without allocating past `max_bytes`.
/// Returns `CappedLine::TooLong` as soon as more than `max_bytes` arrive before a newline (even
/// when no newline is ever sent), keeping memory strictly bounded.
async fn read_capped_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<CappedLine> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(CappedLine::Eof);
            }
            if buf.len() > max_bytes {
                return Ok(CappedLine::TooLong);
            }
            return Ok(CappedLine::Line(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(nl) = available.iter().position(|&b| b == b'\n') {
            let mut content = &available[..nl];
            if content.last() == Some(&b'\r') {
                content = &content[..content.len() - 1];
            } else if nl == 0 && buf.last() == Some(&b'\r') {
                buf.pop();
            }
            if buf.len() + content.len() > max_bytes {
                reader.consume(nl + 1);
                return Ok(CappedLine::TooLong);
            }
            buf.extend_from_slice(content);
            reader.consume(nl + 1);
            return Ok(CappedLine::Line(String::from_utf8_lossy(&buf).into_owned()));
        }
        // Allow one extra trailing `\r` in case the next chunk begins with `\n` (`\r\n` split).
        let limit = if available.last() == Some(&b'\r') {
            max_bytes + 1
        } else {
            max_bytes
        };
        if buf.len() + available.len() > limit {
            let n = available.len();
            reader.consume(n);
            return Ok(CappedLine::TooLong);
        }
        buf.extend_from_slice(available);
        let n = available.len();
        reader.consume(n);
    }
}

/// v1 setup for the Antigravity driver (`canAuthenticate: true`; GOAT 2 installs no runtime).
pub fn setup() -> ProviderSetup {
    ProviderSetup {
        can_authenticate: true,
        can_install: false,
        documentation_url: None,
    }
}

/// v1 `authMethods` (AntigravityDriver.ts:721): default Google sign-in.
pub fn methods() -> Vec<ProviderAuthMethod> {
    methods_for(&AntigravityAuthConfig::default())
}

/// Sign-in method matching the instance's configured Antigravity auth mode.
pub fn methods_for(auth: &AntigravityAuthConfig) -> Vec<ProviderAuthMethod> {
    let name = match auth.auth_method {
        AntigravityAuthMethod::OauthPersonal => "Log in with Google",
        AntigravityAuthMethod::OauthBusiness => "Log in with Gemini Enterprise",
        AntigravityAuthMethod::GeminiApiKey => "Connect with Gemini API key",
        AntigravityAuthMethod::AgentPlatform => "Connect with Agent Platform",
    };
    vec![ProviderAuthMethod {
        id: auth.auth_method.id().into(),
        account_email: None,
        can_remove: None,
        name: name.into(),
        description: None,
        r#type: ProviderAuthMethodType::Agent,
    }]
}

pub fn methods_for_target(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
) -> Result<Vec<ProviderAuthMethod>, EngineError> {
    let factory = crate::probe::instance_factory(factory, target)?;
    let auth = factory
        .flavor()
        .antigravity_auth_config()
        .unwrap_or_default();
    Ok(methods_for(&auth))
}

/// Start the sign-in flow for `target` (a running one is replaced, as in v1).
pub fn start(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    updates: mpsc::UnboundedSender<ProviderAuthState>,
) -> Result<ProviderAuthState, EngineError> {
    let factory = crate::probe::instance_factory(factory, target)?;
    let Some(accounts) = factory.flavor().antigravity_accounts() else {
        return Err(EngineError::Unsupported("auth_start".into()));
    };
    let auth = factory
        .flavor()
        .antigravity_auth_config()
        .unwrap_or_default();
    if let Some(issue) = auth.issue() {
        return Err(EngineError::Unavailable(issue.to_owned()));
    }
    let mut config = factory.probe_config().clone();
    let (mut runtime, command) = match runtime_and_command(&factory, &config) {
        Ok(found) => found,
        Err(RuntimeError::Launch(error)) => return Err(error),
        Err(RuntimeError::Resolve(detail)) => {
            return Err(EngineError::Unavailable(detail.to_owned()));
        }
    };
    let uses_browser = auth.auth_method.uses_browser();
    if uses_browser
        && AntigravityInstallation::external(runtime.executable.clone())
            .harness_path
            .is_some()
    {
        return Err(EngineError::Unavailable(NO_CODE_LOGIN.to_owned()));
    }
    let storage = factory.flavor().antigravity_credential_storage();
    let user_home = factory.flavor().antigravity_user_home();
    let flows = accounts.sign_ins();
    Ok(flows.start_with_owner(
        &target.instance_id,
        methods_for(&auth),
        Some(CredentialOwner::Provider),
        updates,
        move |flow| async move {
            select_cli(&mut runtime, &command, &mut config, LOGIN_STATUS_TIMEOUT).await?;
            let profile = factory.flavor().account_profile();
            if uses_browser {
                clear_stale_override_auth_state(&profile.join("antigravity-acp"));
                let login =
                    code_login(&flow, &runtime.executable, &command, &profile, storage).await;
                login?;
                if storage == AntigravityCredentialStorage::SystemCli
                    && let Some(home) = user_home.as_deref()
                {
                    sync_system_login_file_into_profile(&profile.join("antigravity-acp"), home)
                        .map_err(|err| err.to_string())?;
                }
            }
            // v1 onAuthenticated -> publishCatalog: a session confirms the account and its models.
            flow.verifying_with(CHECKING);
            // Takes the profile's check over: a background check still running ends without effect.
            // Held so that cancel, logout or the sign-in timeout (which abort this task) give it up.
            let mut hold = accounts
                .recheck(&profile)
                .and_then(|claim| hold_catalog(&factory, &config, &runtime.executable, claim));
            if uses_browser {
                let _ =
                    probe_antigravity_login_status(&factory, &config, LOGIN_STATUS_TIMEOUT).await;
            }
            // Waits until a run it took over has stopped; a newer sign-in's run may hold it now.
            let current = match hold.as_mut() {
                Some(hold) => hold.start_run().await,
                None => true,
            };
            let checked = if current {
                catalog_check(&factory, &config, &runtime.executable).await
            } else {
                Err(FAILED.to_owned())
            };
            if let Some(hold) = hold {
                // A refresh that asked for another check while this one ran starts it.
                hold.end(checked.clone());
            }
            accounts.notify(&instance_of(&factory, &config));
            match (checked, factory.flavor().observed_account()) {
                (_, Some(ObservedAccount::SignedIn { .. })) => Ok(()),
                (Err(message), _) => Err(message),
                _ => Err(FAILED.to_owned()),
            }
        },
    ))
}

/// v1 `AntigravityAuth.logout` (`AntigravityAuth.ts:592-668`): cancel any running sign-in flow,
/// start a disposable runtime, check `agentCapabilities.auth.logout`, call ACP `logout`, and
/// mark the profile signed out.
pub async fn logout(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
) -> Result<ProviderAuthState, EngineError> {
    let factory = crate::probe::instance_factory(factory, target)?;
    let Some(accounts) = factory.flavor().antigravity_accounts() else {
        return Err(EngineError::Unsupported("auth_logout".into()));
    };
    accounts.sign_ins().end(target.instance_id.as_str());
    let auth = factory
        .flavor()
        .antigravity_auth_config()
        .unwrap_or_default();
    let mut config = factory.probe_config().clone();
    let (mut runtime, command) = match runtime_and_command(&factory, &config) {
        Ok(found) => found,
        Err(RuntimeError::Launch(error)) => return Err(error),
        Err(RuntimeError::Resolve(detail)) => {
            return Err(EngineError::Unavailable(detail.to_owned()));
        }
    };
    select_cli(&mut runtime, &command, &mut config, LOGIN_STATUS_TIMEOUT)
        .await
        .map_err(EngineError::Unavailable)?;
    let profile = factory.flavor().account_profile();
    let storage = factory.flavor().antigravity_credential_storage();
    let cwd = if profile.as_os_str().is_empty() {
        crate::probe::support::safe_process_cwd().unwrap_or_else(|| PathBuf::from("."))
    } else {
        let dir = profile.join("antigravity-acp").join("catalog-check");
        std::fs::create_dir_all(&dir)
            .map_err(|_| EngineError::Unavailable(LOGOUT_FAILED.to_owned()))?;
        dir
    };
    // In `SystemCli` mode, run the official `agy logout` subcommand first (without isolated
    // profile flags) so OS keyring / `~/.gemini/antigravity-cli` OAuth credentials clear cleanly
    // in sync with the terminal CLI. Older CLIs without `logout` fall through to ACP `logout`.
    // In `IsolatedProfile` mode, use the ACP `logout` capability directly against the isolated
    // profile and clear local profile token files below.
    if storage == AntigravityCredentialStorage::SystemCli
        && !runtime.managed
        && AntigravityInstallation::external(runtime.executable.clone())
            .harness_path
            .is_none()
    {
        let (_, mut cli_env) = crate::probe::support::command_environments(&command);
        if storage == AntigravityCredentialStorage::SystemCli {
            cli_env.remove("GEMINI_HOME");
        }
        let mut args = cli_scope_args(
            (!profile.as_os_str().is_empty()).then_some(profile.as_path()),
            storage,
        );
        args.push("logout".to_owned());
        if let Ok(Some(result)) = crate::probe::support::spawn_and_collect(
            &runtime.executable,
            &args,
            &cli_env,
            Some(&cwd),
            SIGN_OUT_TIMEOUT,
        )
        .await
            && result.code == 0
        {
            let _ = super::antigravity_auth::clear_profile_sign_in_files(&profile);
            accounts.sign_in_required(&profile);
            accounts.notify(&instance_of(&factory, &config));
            return Ok(ProviderAuthState {
                instance_id: target.instance_id.clone(),
                phase: ProviderAuthPhase::Idle,
                flow_id: None,
                authorization_url: None,
                expires_at: None,
                message: Some(SIGNED_OUT.to_owned()),
                methods: Some(methods_for(&auth)),
                interaction: None,
                credential_owner: Some(CredentialOwner::Provider),
                loopback_relay: None,
                failure: None,
            });
        }
    }
    let mut logout_target = target.clone();
    let launch = logout_target.launch.get_or_insert_with(Default::default);
    launch.binary = Some(runtime.executable);
    let run = std::sync::Arc::new(SignInRun::new(SignInAction::Logout));
    let outcome = tokio::time::timeout(
        SIGN_OUT_TIMEOUT,
        run_on_agent(&factory, &logout_target, &cwd, &BTreeMap::new(), run, None),
    )
    .await;
    // Always wipe local profile OAuth token files even if ACP logout timed out, failed, or was
    // unsupported so stale credentials cannot survive sign-out and silently re-authenticate.
    let cleared_files = super::antigravity_auth::clear_profile_sign_in_files(&profile);
    let outcome = match outcome {
        Ok(result) => result,
        Err(_) => {
            if cleared_files > 0 {
                accounts.sign_in_required(&profile);
            } else {
                accounts.credentials_changed(&profile);
            }
            accounts.notify(&instance_of(&factory, &config));
            return Err(EngineError::Unavailable(LOGOUT_TIMED_OUT.to_owned()));
        }
    };
    match outcome {
        Ok(Some(SignInOutcome::SignedOut)) => {
            accounts.sign_in_required(&profile);
            accounts.notify(&instance_of(&factory, &config));
            Ok(ProviderAuthState {
                instance_id: target.instance_id.clone(),
                phase: ProviderAuthPhase::Idle,
                flow_id: None,
                authorization_url: None,
                expires_at: None,
                message: Some(SIGNED_OUT.to_owned()),
                methods: Some(methods_for(&auth)),
                interaction: None,
                credential_owner: Some(CredentialOwner::Provider),
                loopback_relay: None,
                failure: None,
            })
        }
        Ok(Some(SignInOutcome::LogoutUnsupported)) => {
            if cleared_files > 0 {
                accounts.sign_in_required(&profile);
            } else {
                accounts.credentials_changed(&profile);
            }
            accounts.notify(&instance_of(&factory, &config));
            Err(EngineError::Unavailable(LOGOUT_UNSUPPORTED.to_owned()))
        }
        Ok(_) | Err(_) => {
            if cleared_files > 0 {
                accounts.sign_in_required(&profile);
            } else {
                accounts.credentials_changed(&profile);
            }
            accounts.notify(&instance_of(&factory, &config));
            Err(EngineError::Unavailable(LOGOUT_FAILED.to_owned()))
        }
    }
}

pub fn respond(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    flow_id: &str,
    interaction_id: &str,
    response: ProviderAuthResponse,
) -> Result<ProviderAuthState, EngineError> {
    let accounts = factory
        .flavor()
        .antigravity_accounts()
        .ok_or_else(|| EngineError::Unsupported("auth_respond".into()))?;
    accounts.sign_ins().respond(
        target.instance_id.as_str(),
        flow_id,
        interaction_id,
        response,
    )
}

pub fn cancel(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    flow_id: &str,
) -> Result<ProviderAuthState, EngineError> {
    let accounts = factory
        .flavor()
        .antigravity_accounts()
        .ok_or_else(|| EngineError::Unsupported("auth_cancel".into()))?;
    accounts
        .sign_ins()
        .cancel(target.instance_id.as_str(), flow_id)
}

/// v1 `codeLogin`: `<runtime> <acp args> --login` in the instance's profile; the Google link from
/// stdout goes to the person, their code (or the Antigravity page's URL) to stdin; exit 0 means the
/// runtime stored the sign-in. The runtime leads its own process group, ended whole when the flow
/// stops (cancel, timeout, a new flow) or the login exits.
async fn code_login(
    flow: &crate::sign_in::FlowHandle,
    runtime: &std::path::Path,
    command: &crate::flavor::LaunchCommand,
    profile: &std::path::Path,
    storage: AntigravityCredentialStorage,
) -> Result<(), String> {
    code_login_with_timeouts(
        flow,
        runtime,
        command,
        profile,
        storage,
        CODE_LOGIN_URL_TIMEOUT,
        CODE_LOGIN_EXIT_TIMEOUT,
    )
    .await
}

async fn code_login_with_timeouts(
    flow: &crate::sign_in::FlowHandle,
    runtime: &std::path::Path,
    command: &crate::flavor::LaunchCommand,
    profile: &std::path::Path,
    storage: AntigravityCredentialStorage,
    url_timeout: Duration,
    exit_timeout: Duration,
) -> Result<(), String> {
    let mut launch = crate::process::Launch::new(runtime).without_host_identity();
    launch.args = if storage == AntigravityCredentialStorage::SystemCli {
        vec![
            std::ffi::OsString::from("acp"),
            std::ffi::OsString::from("--login"),
        ]
    } else {
        command
            .args
            .iter()
            .map(Into::into)
            .chain([std::ffi::OsString::from("--login")])
            .collect()
    };
    launch.remove_env(command.env_remove.iter().cloned());
    launch.remove_env(["DISPLAY".to_owned(), "WAYLAND_DISPLAY".to_owned()]);
    launch.env_set = command
        .env
        .iter()
        .filter(|(name, _)| {
            name != "DISPLAY"
                && name != "WAYLAND_DISPLAY"
                && !(storage == AntigravityCredentialStorage::SystemCli && name == "GEMINI_HOME")
        })
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    let cwd: PathBuf = profile.join("antigravity-acp").join("catalog-check");
    std::fs::create_dir_all(&cwd).map_err(|_| START_FAILED.to_owned())?;
    launch.cwd = Some(cwd);
    let mut child =
        crate::process::ChildProcess::spawn(&launch).map_err(|_| START_FAILED.to_owned())?;
    let mut stdin = child.take_stdin().ok_or(START_FAILED)?;
    let stdout = child.take_stdout().ok_or(START_FAILED)?;
    let mut reader = tokio::io::BufReader::new(stdout);
    let pending = match tokio::time::timeout(url_timeout, async {
        loop {
            match read_capped_line(&mut reader, MAX_LINE).await {
                Ok(CappedLine::TooLong) => {
                    return Err("Antigravity sign-in output is too large.".to_owned());
                }
                Ok(CappedLine::Line(line))
                    if line.trim().starts_with("https://accounts.google.com/") =>
                {
                    return parse_authorization_url(line.trim(), AuthorizationUrlKind::Code)
                        .map_err(str::to_owned);
                }
                Ok(CappedLine::Line(_)) => {}
                Ok(CappedLine::Eof) | Err(_) => return Err(NOT_FINISHED.to_owned()),
            }
        }
    })
    .await
    {
        Ok(Ok(pending)) => pending,
        Ok(Err(error)) => {
            child.shutdown().await;
            return Err(error);
        }
        Err(_) => {
            child.shutdown().await;
            return Err(CODE_LOGIN_TIMED_OUT.to_owned());
        }
    };
    // The rest of stdout is drained with a fixed 4 KiB buffer so the runtime never blocks on a
    // full pipe and unbounded no-newline output cannot grow memory; the drain ends when the group
    // is gone.
    tokio::spawn(async move {
        let mut discard = [0u8; 4096];
        while matches!(reader.read(&mut discard).await, Ok(n) if n > 0) {}
    });
    let mut message = CODE_MESSAGE;
    let response = loop {
        let code = flow
            .ask_code(
                &pending.authorization_url,
                message,
                LOGIN_CODE_FIELD,
                LOGIN_CODE_LABEL,
            )
            .await?;
        match login_response(&pending, &code) {
            Some(response) => break response,
            None => message = BAD_CODE,
        }
    };
    flow.verifying_with(WAITING_FOR_GOOGLE);
    if stdin
        .write_all(format!("{response}\n").as_bytes())
        .await
        .is_err()
    {
        drop(stdin);
        child.shutdown().await;
        return Err("Could not deliver the sign-in code.".to_owned());
    }
    drop(stdin);
    let exited = tokio::time::timeout(exit_timeout, child.wait()).await;
    // Whatever the login left running in its group ends with it.
    child.shutdown().await;
    match exited {
        Ok(Ok(status)) if status.success() => Ok(()),
        Err(_) => Err(CODE_LOGIN_TIMED_OUT.to_owned()),
        _ => {
            let stderr = child.stderr_tail();
            if let Some(guidance) =
                goat2_engine_api::headless_auth::classify_headless_auth_error(&stderr)
            {
                let suffix = if storage == AntigravityCredentialStorage::SystemCli {
                    " You can also turn off system CLI login sharing in provider settings to use an isolated profile, or configure an API key."
                } else {
                    ""
                };
                Err(format!("{}{suffix}", guidance.message))
            } else {
                Err(NOT_FINISHED.to_owned())
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn mkfifo(path: &std::path::Path) {
        let path = std::ffi::CString::new(path.display().to_string()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }

    /// Cancelling the settings sign-in ends the whole `agy acp --login` process group: a child
    /// the runtime started (here a `sleep` that holds a FIFO open) does not outlive the flow.
    #[tokio::test]
    async fn cancelling_a_code_login_ends_the_runtime_and_its_children() {
        let dir = tempfile::tempdir().unwrap();
        let (ready, held) = (dir.path().join("ready"), dir.path().join("held"));
        mkfifo(&ready);
        mkfifo(&held);
        // The runtime starts a child that opens `held` for writing and reports its pid on
        // `ready`, prints the Google link, then waits for the code on stdin.
        let agy = dir.path().join("agy");
        crate::test_script::write_script(
            &agy,
            &format!(
                "#!/bin/sh\nsh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' &\necho '{}'\nread code\n",
                held.display(),
                ready.display(),
                "https://accounts.google.com/o/oauth2/auth?client_id=mock&response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=mock-state"
            ),
        );
        let command = crate::flavor::LaunchCommand {
            program: agy.clone(),
            args: vec!["acp".into()],
            env: Vec::new(),
            env_remove: Vec::new(),
        };
        let profile = dir.path().join("profile");
        let flows = Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
        let started = flows.start(&instance, methods(), tx, move |flow| async move {
            code_login(
                &flow,
                &agy,
                &command,
                &profile,
                AntigravityCredentialStorage::IsolatedProfile,
            )
            .await
        });
        let reader = {
            let held = held.clone();
            tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
        };
        let said = tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
            .await
            .unwrap();
        let pid: i32 = said.trim().parse().unwrap();
        let mut reader = reader.await.unwrap();
        // The flow shows the link and waits for the code.
        loop {
            let state = rx.recv().await.expect("the flow is open");
            if state.phase == goat2_contracts::ProviderAuthPhase::Waiting {
                break;
            }
        }
        flows
            .cancel("antigravity", started.flow_id.as_deref().unwrap())
            .unwrap();
        // EOF on `held` once every writer (the runtime's child) is gone.
        let gone = tokio::task::spawn_blocking(move || {
            let mut rest = Vec::new();
            std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
        });
        if tokio::time::timeout(std::time::Duration::from_secs(10), gone)
            .await
            .is_err()
        {
            // SAFETY: plain syscall; ends the leaked child so the blocked reader returns.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("the login's child {pid} kept running after the sign-in was cancelled");
        }
    }

    /// Wave 10 P2-2: a huge no-newline stdout flood fails immediately at `MAX_LINE` without
    /// waiting for `\n` or allocating unboundedly, and kills the child process group.
    #[tokio::test]
    async fn code_login_rejects_huge_no_newline_stdout_boundedly() {
        let dir = tempfile::tempdir().unwrap();
        let agy = dir.path().join("agy-flood");
        crate::test_script::write_script(
            &agy,
            "#!/bin/sh\nhead -c 65536 /dev/zero | tr '\\0' x\nsleep 30\n",
        );
        let command = crate::flavor::LaunchCommand {
            program: agy.clone(),
            args: vec!["acp".into()],
            env: Vec::new(),
            env_remove: Vec::new(),
        };
        let profile = dir.path().join("profile");
        let flows = Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
        let _ = flows.start(&instance, methods(), tx, move |flow| async move {
            code_login(
                &flow,
                &agy,
                &command,
                &profile,
                AntigravityCredentialStorage::IsolatedProfile,
            )
            .await
        });
        let final_state = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while let Some(state) = rx.recv().await {
                if matches!(
                    state.phase,
                    ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
                ) {
                    return Some(state);
                }
            }
            None
        })
        .await
        .expect("huge no-newline stdout must fail promptly instead of waiting for newline")
        .expect("flow must finish");
        assert_eq!(final_state.phase, ProviderAuthPhase::Failed);
        assert!(
            final_state
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("too large"),
            "unexpected message: {:?}",
            final_state.message
        );
    }

    /// Wave 10 P2-2: waiting for the Google sign-in URL times out cleanly and kills the runtime
    /// process group (including grandchildren).
    #[tokio::test]
    async fn code_login_url_timeout_kills_grandchild_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let (ready, held) = (dir.path().join("ready"), dir.path().join("held"));
        mkfifo(&ready);
        mkfifo(&held);
        let agy = dir.path().join("agy-hang-url");
        crate::test_script::write_script(
            &agy,
            &format!(
                "#!/bin/sh\nsh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' &\nexec sleep 1000\n",
                held.display(),
                ready.display(),
            ),
        );
        let command = crate::flavor::LaunchCommand {
            program: agy.clone(),
            args: vec!["acp".into()],
            env: Vec::new(),
            env_remove: Vec::new(),
        };
        let profile = dir.path().join("profile");
        let reader_task = {
            let held = held.clone();
            tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
        };
        let pid_task = {
            let ready = ready.clone();
            tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
        };
        let flows = Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
        let _ = flows.start(&instance, methods(), tx, move |flow| async move {
            code_login_with_timeouts(
                &flow,
                &agy,
                &command,
                &profile,
                AntigravityCredentialStorage::IsolatedProfile,
                Duration::from_millis(400),
                Duration::from_secs(5),
            )
            .await
        });
        let pid: i32 = tokio::time::timeout(Duration::from_secs(5), pid_task)
            .await
            .expect("grandchild should report pid")
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut reader = tokio::time::timeout(Duration::from_secs(5), reader_task)
            .await
            .expect("grandchild should open held fifo")
            .unwrap();
        let mut final_state = None;
        while let Some(state) = rx.recv().await {
            if matches!(
                state.phase,
                ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
            ) {
                final_state = Some(state);
                break;
            }
        }
        let state = final_state.expect("timeout must fail sign-in flow");
        assert_eq!(state.phase, ProviderAuthPhase::Failed);
        assert!(
            state
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("timed out"),
            "unexpected message: {:?}",
            state.message
        );
        let gone = tokio::task::spawn_blocking(move || {
            let mut rest = Vec::new();
            std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
        });
        if tokio::time::timeout(Duration::from_secs(5), gone)
            .await
            .is_err()
        {
            // SAFETY: clean up leaked grandchild so the blocked reader returns.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("antigravity login grandchild {pid} survived URL wait timeout");
        }
    }

    /// Wave 10 P2-2: waiting for `agy acp --login` to exit after code submission times out cleanly
    /// and kills its grandchild process group.
    #[tokio::test]
    async fn code_login_exit_timeout_kills_grandchild_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let (ready, held) = (dir.path().join("ready"), dir.path().join("held"));
        mkfifo(&ready);
        mkfifo(&held);
        let agy = dir.path().join("agy-hang-exit");
        crate::test_script::write_script(
            &agy,
            &format!(
                "#!/bin/sh\necho '{}'\nread code\nsh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' &\nexec sleep 1000\n",
                "https://accounts.google.com/o/oauth2/auth?client_id=mock&response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=mock-state",
                held.display(),
                ready.display(),
            ),
        );
        let command = crate::flavor::LaunchCommand {
            program: agy.clone(),
            args: vec!["acp".into()],
            env: Vec::new(),
            env_remove: Vec::new(),
        };
        let profile = dir.path().join("profile");
        let reader_task = {
            let held = held.clone();
            tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
        };
        let pid_task = {
            let ready = ready.clone();
            tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
        };
        let flows = Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
        let started = flows.start(&instance, methods(), tx, move |flow| async move {
            code_login_with_timeouts(
                &flow,
                &agy,
                &command,
                &profile,
                AntigravityCredentialStorage::IsolatedProfile,
                Duration::from_secs(5),
                Duration::from_millis(400),
            )
            .await
        });
        let interaction_id = loop {
            let state = rx.recv().await.expect("flow is open");
            if state.phase == ProviderAuthPhase::Waiting
                && let Some(Some(goat2_contracts::ProviderAuthInteraction::Credentials {
                    id, ..
                })) = state.interaction
            {
                break id;
            }
        };
        flows
            .respond(
                "antigravity",
                started.flow_id.as_deref().unwrap(),
                &interaction_id,
                ProviderAuthResponse::Credentials {
                    values: BTreeMap::from([(
                        LOGIN_CODE_FIELD.to_owned(),
                        "mock-auth-code".to_owned(),
                    )]),
                },
            )
            .unwrap();
        let pid: i32 = tokio::time::timeout(Duration::from_secs(5), pid_task)
            .await
            .expect("grandchild should report pid")
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut reader = tokio::time::timeout(Duration::from_secs(5), reader_task)
            .await
            .expect("grandchild should open held fifo")
            .unwrap();
        let mut final_state = None;
        while let Some(state) = rx.recv().await {
            if matches!(
                state.phase,
                ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
            ) {
                final_state = Some(state);
                break;
            }
        }
        let state = final_state.expect("exit timeout must fail sign-in flow");
        assert_eq!(state.phase, ProviderAuthPhase::Failed);
        assert!(
            state
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("timed out"),
            "unexpected message: {:?}",
            state.message
        );
        let gone = tokio::task::spawn_blocking(move || {
            let mut rest = Vec::new();
            std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
        });
        if tokio::time::timeout(Duration::from_secs(5), gone)
            .await
            .is_err()
        {
            // SAFETY: clean up leaked grandchild so the blocked reader returns.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("antigravity login grandchild {pid} survived exit wait timeout");
        }
    }

    #[tokio::test]
    async fn read_capped_line_bounds_size_and_handles_crlf_splits() {
        let mut reader = tokio::io::BufReader::with_capacity(4, &b"1234567890\r\nok\n"[..]);
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Line("1234567890".to_owned())
        );
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Line("ok".to_owned())
        );
        assert_eq!(
            read_capped_line(&mut reader, 10).await.unwrap(),
            CappedLine::Eof
        );

        let huge = vec![b'a'; 128 * 1024];
        let mut reader = tokio::io::BufReader::with_capacity(1024, huge.as_slice());
        assert_eq!(
            read_capped_line(&mut reader, MAX_LINE).await.unwrap(),
            CappedLine::TooLong
        );
    }

    /// SystemCli code_login runs `agy acp --login` without `--gemini-dir`, `GEMINI_HOME`, or
    /// `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`; official `agy logout` clears system credentials and
    /// profile files; `probe_antigravity_login_status` detects external account switches and marks
    /// existing sessions `ProgramStatus::Stale`.
    #[tokio::test]
    async fn system_cli_login_logout_status_and_session_staleness_stay_consistent() {
        use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
        use crate::agents::antigravity_auth::{AntigravityProfile, antigravity_environment};
        use crate::flavor::AcpFlavor;
        use goat2_engine_api::ProgramStatus;

        let dir = tempfile::tempdir().unwrap();
        let profile_dir = dir.path().join("profile");
        let user_home = dir.path().join("home");
        std::fs::create_dir_all(user_home.join(".gemini/antigravity-cli")).unwrap();
        let log_file = dir.path().join("agy-calls.log");
        let status_file = dir.path().join("status.txt");
        std::fs::write(
            &status_file,
            "Signed in as first@example.com (Google AI Pro).\n",
        )
        .unwrap();

        let agy = dir.path().join("agy");
        let auth_url = "https://accounts.google.com/o/oauth2/auth?response_type=code&state=sys1&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback";
        crate::test_script::write_script(
            &agy,
            &format!(
                r#"#!/bin/sh
echo "ARGS=$* | FORCE=${{AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-}} | GEMINI_HOME=${{GEMINI_HOME:-}}" >> "{}"
case "$*" in
  *"--login"*)
    echo "{}"
    read code
    exit 0
    ;;
  *"login --status"*)
    if [ -f "{}" ]; then
      cat "{}"
      exit 0
    else
      echo "Error: not signed in; run 'agy login' to sign in" >&2
      exit 1
    fi
    ;;
  *"logout"*)
    rm -f "{}"
    echo "Signed out."
    exit 0
    ;;
esac
exit 1
"#,
                log_file.display(),
                auth_url,
                status_file.display(),
                status_file.display(),
                status_file.display(),
            ),
        );

        let mut profile = AntigravityProfile::new(&profile_dir, String::new());
        profile.user_home = Some(user_home);
        let auth = AntigravityAuthConfig {
            credential_storage: AntigravityCredentialStorage::SystemCli,
            ..Default::default()
        };
        profile.prepare(&auth).unwrap();

        let flavor = Arc::new(Antigravity {
            auth: auth.clone(),
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation::external(agy.clone()),
                profile: profile.clone(),
                runtime_temp_directory: None,
                base_env: Some(std::collections::HashMap::new()),
            }),
            ..Antigravity::default()
        });
        let factory = AcpEngineFactory::new(flavor.clone());
        let config = factory.probe_config().clone();

        // 1. Verify session staleness check tracks account_generation.
        let spec = crate::probe::probe_spec(dir.path(), None);
        let status_check = flavor
            .session_program_status_check(&spec)
            .expect("antigravity flavor reports staleness");
        assert_eq!(status_check(), ProgramStatus::Current);

        // 2. Verify code_login in SystemCli omits --gemini-dir, GEMINI_HOME, and FORCE_FILE.
        let env_cfg = antigravity_environment(
            &profile,
            &std::collections::HashMap::new(),
            &auth,
            None,
            None,
        );
        let launch_cmd = crate::flavor::LaunchCommand {
            program: agy.clone(),
            args: vec![
                "acp".into(),
                "--gemini-dir".into(),
                profile_dir.display().to_string(),
                "--app-data-dir".into(),
                "antigravity-acp".into(),
            ],
            env: env_cfg.set,
            env_remove: env_cfg.remove,
        };
        let flows = Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
        let started = flows.start(&instance, methods(), tx, {
            let agy = agy.clone();
            let profile_dir = profile_dir.clone();
            move |flow| async move {
                code_login(
                    &flow,
                    &agy,
                    &launch_cmd,
                    &profile_dir,
                    AntigravityCredentialStorage::SystemCli,
                )
                .await
            }
        });
        let interaction_id = loop {
            let state = rx.recv().await.expect("flow open");
            if state.phase == ProviderAuthPhase::Waiting
                && let Some(Some(goat2_contracts::ProviderAuthInteraction::Credentials {
                    id, ..
                })) = state.interaction
            {
                break id;
            }
        };
        flows
            .respond(
                "antigravity",
                started.flow_id.as_deref().unwrap(),
                &interaction_id,
                ProviderAuthResponse::Credentials {
                    values: BTreeMap::from([(LOGIN_CODE_FIELD.to_owned(), "4/code-ok".to_owned())]),
                },
            )
            .unwrap();
        while let Some(state) = rx.recv().await {
            if state.phase == ProviderAuthPhase::Succeeded {
                break;
            }
        }

        // 3. Probe login status -> observes first@example.com, then external switch to second@example.com
        // bumps generation so the session status check immediately reports ProgramStatus::Stale.
        assert!(!probe_antigravity_login_status(&factory, &config, Duration::from_secs(5)).await);
        assert_eq!(status_check(), ProgramStatus::Current);

        std::fs::write(
            &status_file,
            "Signed in as second@example.com (Google AI Ultra).\n",
        )
        .unwrap();
        assert!(probe_antigravity_login_status(&factory, &config, Duration::from_secs(5)).await);
        assert_eq!(status_check(), ProgramStatus::Stale);

        // 4. Logout calls official `agy logout` (no --gemini_dir in SystemCli) and marks SignedOut.
        let target = ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("antigravity"),
            home: None,
            shared_home: None,
            launch: None,
            server_url: None,
            server_password: None,
        };
        let out = logout(&factory, &target)
            .await
            .expect("agy logout succeeds");
        assert_eq!(out.phase, ProviderAuthPhase::Idle);
        assert_eq!(flavor.observed_account(), Some(ObservedAccount::SignedOut));

        let logged = std::fs::read_to_string(&log_file).unwrap();
        let lines: Vec<&str> = logged.lines().collect();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("ARGS=acp --login | FORCE= | GEMINI_HOME=")),
            "SystemCli code_login must omit --gemini-dir, FORCE_FILE, and GEMINI_HOME: {logged}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("ARGS=login --status | FORCE= | GEMINI_HOME=")),
            "SystemCli login --status must omit --gemini_dir, FORCE_FILE, and GEMINI_HOME: {logged}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("ARGS=logout | FORCE= | GEMINI_HOME=")),
            "SystemCli logout must omit --gemini_dir, FORCE_FILE, and GEMINI_HOME: {logged}"
        );
    }
}
