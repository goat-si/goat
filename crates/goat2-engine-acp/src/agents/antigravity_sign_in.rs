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

use goat2_contracts::{
    CredentialOwner, ProviderAuthMethod, ProviderAuthMethodType, ProviderAuthPhase,
    ProviderAuthResponse, ProviderAuthState, ProviderSetup,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::antigravity::AntigravityInstallation;
use super::antigravity_auth::{
    AntigravityAuthConfig, AntigravityAuthMethod, AuthorizationUrlKind, login_response,
    parse_authorization_url,
};
use crate::engine::AcpEngineFactory;
use crate::flavor::ObservedAccount;
use crate::probe::antigravity::{
    RuntimeError, catalog_check, hold_catalog, instance_of, runtime_and_command,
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
    let config = factory.probe_config().clone();
    let (runtime, command) = match runtime_and_command(&factory, &config) {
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
    let flows = accounts.sign_ins();
    Ok(flows.start_with_owner(
        &target.instance_id,
        methods_for(&auth),
        Some(CredentialOwner::Provider),
        updates,
        move |flow| async move {
            let profile = factory.flavor().account_profile();
            if uses_browser {
                let login = code_login(&flow, &runtime.executable, &command, &profile).await;
                login?;
            }
            // v1 onAuthenticated -> publishCatalog: a session confirms the account and its models.
            flow.verifying_with(CHECKING);
            // Takes the profile's check over: a background check still running ends without effect.
            // Held so that cancel, logout or the sign-in timeout (which abort this task) give it up.
            let mut hold = accounts
                .recheck(&profile)
                .and_then(|claim| hold_catalog(&factory, &config, &runtime.executable, claim));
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
    let config = factory.probe_config().clone();
    let (runtime, _command) = match runtime_and_command(&factory, &config) {
        Ok(found) => found,
        Err(RuntimeError::Launch(error)) => return Err(error),
        Err(RuntimeError::Resolve(detail)) => {
            return Err(EngineError::Unavailable(detail.to_owned()));
        }
    };
    let profile = factory.flavor().account_profile();
    let cwd = if profile.as_os_str().is_empty() {
        crate::probe::support::safe_process_cwd().unwrap_or_else(|| PathBuf::from("."))
    } else {
        let dir = profile.join("antigravity-acp").join("catalog-check");
        std::fs::create_dir_all(&dir)
            .map_err(|_| EngineError::Unavailable(LOGOUT_FAILED.to_owned()))?;
        dir
    };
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
) -> Result<(), String> {
    let mut launch = crate::process::Launch::new(runtime).without_host_identity();
    launch.args = command
        .args
        .iter()
        .map(Into::into)
        .chain([std::ffi::OsString::from("--login")])
        .collect();
    launch.remove_env(command.env_remove.iter().cloned());
    launch.remove_env(["DISPLAY".to_owned(), "WAYLAND_DISPLAY".to_owned()]);
    launch.env_set = command
        .env
        .iter()
        .filter(|(name, _)| name != "DISPLAY" && name != "WAYLAND_DISPLAY")
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    let cwd: PathBuf = profile.join("antigravity-acp").join("catalog-check");
    std::fs::create_dir_all(&cwd).map_err(|_| START_FAILED.to_owned())?;
    launch.cwd = Some(cwd);
    let mut child =
        crate::process::ChildProcess::spawn(&launch).map_err(|_| START_FAILED.to_owned())?;
    let mut stdin = child.take_stdin().ok_or(START_FAILED)?;
    let stdout = child.take_stdout().ok_or(START_FAILED)?;
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let pending = loop {
        match lines.next_line().await {
            Ok(Some(line)) if line.len() > MAX_LINE => {
                return Err("Antigravity sign-in output is too large.".to_owned());
            }
            Ok(Some(line)) if line.trim().starts_with("https://accounts.google.com/") => {
                break parse_authorization_url(line.trim(), AuthorizationUrlKind::Code)
                    .map_err(str::to_owned)?;
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return Err(NOT_FINISHED.to_owned()),
        }
    };
    // The rest of stdout is drained so the runtime never blocks on a full pipe; the drain ends
    // when the group is gone.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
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
    stdin
        .write_all(format!("{response}\n").as_bytes())
        .await
        .map_err(|_| "Could not deliver the sign-in code.".to_owned())?;
    drop(stdin);
    let exited = child.wait().await;
    // Whatever the login left running in its group ends with it.
    child.shutdown().await;
    match exited {
        Ok(status) if status.success() => Ok(()),
        _ => Err(NOT_FINISHED.to_owned()),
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
            code_login(&flow, &agy, &command, &profile).await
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
}
