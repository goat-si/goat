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
mod tests;
