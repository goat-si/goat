//! High-level ACP sign-in operations: method mapping, credential name validation, discovery,
//! sign-in dispatch, sign-out, and running a [SignInRun] on a fresh agent process.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{ProviderAuthMethod, ProviderAuthMethodType};
use goat2_engine_api::ProviderTarget;

use crate::engine::{AcpEngineFactory, UrlAuthHandler};
use crate::probe::registry::ProbeAuthMethod;

use super::flow::FlowHandle;
use super::run::{SignInAction, SignInOutcome, SignInRun};
use super::{DISCOVERY_TIMEOUT, SIGN_OUT_TIMEOUT, START_FAILED, UNSETTABLE_NAME};

/// v1 auth.ts:166-176: the advertised methods as sign-in methods: ids of at most 128
/// characters, terminal methods included on Unix and Windows (a Unix pseudo-terminal or a Windows
/// pseudo console runs the login command) and omitted elsewhere, at most 32, env_var as
/// credentials.
pub fn provider_auth_methods(methods: &[ProbeAuthMethod]) -> Vec<ProviderAuthMethod> {
    methods
        .iter()
        .filter(|m| {
            m.id.chars().count() <= 128 && (cfg!(any(unix, windows)) || m.kind != "terminal")
        })
        .take(32)
        .map(|m| ProviderAuthMethod {
            id: m.id.clone(),
            account_email: None,
            can_remove: None,
            name: m.name.clone(),
            description: m.description.clone(),
            r#type: match m.kind.as_str() {
                "env_var" => ProviderAuthMethodType::Credentials,
                "terminal" => ProviderAuthMethodType::Terminal,
                _ => ProviderAuthMethodType::Agent,
            },
        })
        .collect()
}

/// Run `run` on a fresh agent process started the way a session starts (v1 auth.ts
/// `makeRuntime`: the catalog's runtime spawn) for `target`, with `extra_env` added to its
/// environment only (never its arguments). `Ok(None)`: a sign-in whose session check passed.
pub async fn run_on_agent(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
    extra_env: &BTreeMap<String, String>,
    run: Arc<SignInRun>,
    url_auth: Option<UrlAuthHandler>,
) -> Result<Option<SignInOutcome>, String> {
    let mut target = target.clone();
    // The instance's variables (kept like plausible secrets) and the values the person gave in
    // this flow (`extra_env`, replaced whatever their length) stay out of this run's failures
    // and sign-in links: discovery, sign-in and sign-out alike. The engine adds the inherited
    // values that look secret once it knows the agent's launch.
    run.keep_secrets(
        target
            .launch
            .iter()
            .flat_map(|launch| launch.env.values().cloned()),
    );
    run.keep_given(extra_env.values().cloned());
    if !extra_env.is_empty() {
        let _ = run
            .credential_names
            .set(extra_env.keys().cloned().collect());
        let launch = target.launch.get_or_insert_with(Default::default);
        launch
            .env
            .extend(extra_env.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let mut factory = factory
        .for_target(Some(&target))
        .map_err(|_| START_FAILED.to_owned())?
        .into_owned()
        .for_probe()
        .with_sign_in(Arc::clone(&run));
    if let Some(handler) = url_auth {
        factory = factory.with_url_auth(handler);
    }
    let mut spec = crate::probe::probe_spec(cwd, None);
    spec.engine.provider_instance_id = target.instance_id.clone();
    spec.instance = Some(target);
    let opened = match factory.start_inner(spec).await {
        Ok(started) => {
            crate::probe::AcpProbeSession {
                session: started.session,
                events: started.events,
            }
            .close()
            .await;
            true
        }
        Err(_) => false,
    };
    match run.take() {
        Some(Ok(outcome)) => Ok(Some(outcome)),
        Some(Err(detail)) => Err(detail),
        None if opened => Ok(None),
        None => Err(START_FAILED.to_owned()),
    }
}

/// v1 auth.ts:135-180: the agent's sign-in methods from `initialize` on a fresh process.
pub async fn discover_methods(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
) -> Result<Vec<ProbeAuthMethod>, String> {
    discover_program(factory, target, cwd)
        .await
        .map(|(methods, _)| methods)
}

pub(super) async fn discover_program(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
) -> Result<(Vec<ProbeAuthMethod>, PathBuf), String> {
    let run = Arc::new(SignInRun::new(SignInAction::Discover));
    let found = tokio::time::timeout(
        DISCOVERY_TIMEOUT,
        run_on_agent(
            factory,
            target,
            cwd,
            &BTreeMap::new(),
            Arc::clone(&run),
            None,
        ),
    )
    .await
    .map_err(|_| "The ACP agent did not advertise sign-in methods in time.".to_owned())??;
    match found {
        Some(SignInOutcome::Discovered(raw)) => Ok((
            crate::probe::registry::normalize_auth_methods(Some(&raw), None),
            run.program
                .get()
                .cloned()
                .ok_or_else(|| START_FAILED.to_owned())?,
        )),
        _ => Err("Could not discover this agent's sign-in methods.".to_owned()),
    }
}

/// v1 auth.ts:336-360: ACP `logout` on a fresh process. `Ok(false)`: the agent does not
/// advertise it (the caller still forgets what GOAT kept for the sign-in).
pub async fn sign_out(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
) -> Result<bool, String> {
    let run = Arc::new(SignInRun::new(SignInAction::Logout));
    let outcome = tokio::time::timeout(
        SIGN_OUT_TIMEOUT,
        run_on_agent(factory, target, cwd, &BTreeMap::new(), run, None),
    )
    .await
    .map_err(|_| "The ACP agent did not finish signing out in time.".to_owned())??;
    Ok(!matches!(outcome, Some(SignInOutcome::LogoutUnsupported)))
}

/// Names a credentials step may ask for: well formed (the wire's environment variable name,
/// at most 128 characters), never a name the host sets itself (`PATH`, `CODEX_HOME`,
/// `CLAUDE_CONFIG_DIR`, `GOAT2_*`: goat2-host providers/settings.rs `reserved`) and never GOAT's
/// own identity ([crate::probe::support::is_host_identity]). An agent's answer for any other
/// name could never be kept, so such a step is never shown.
pub fn settable_credential_name(name: &str) -> bool {
    let mut chars = name.chars();
    let well_formed = name.len() <= 128
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    well_formed
        && !name.starts_with("GOAT2_")
        && !name.starts_with("GOAT_")
        && !name.eq_ignore_ascii_case("PATH")
        && !matches!(name, "CODEX_HOME" | "CLAUDE_CONFIG_DIR")
        && !crate::probe::support::is_host_identity(name)
}

/// The credentials step's fields: the agent's names once each, in its order; Err (a fixed
/// message) when one of them cannot be set.
pub fn credential_names(names: &[String]) -> Result<Vec<String>, String> {
    let mut fields: Vec<String> = Vec::new();
    for name in names {
        if !settable_credential_name(name) {
            return Err(UNSETTABLE_NAME.to_owned());
        }
        if !fields.contains(name) {
            fields.push(name.clone());
        }
    }
    Ok(fields)
}

/// v1 auth.ts:234-330 for one method. An env_var method first asks the person for its variables
/// (a `credentials` interaction) and checks them on the agent without `authenticate`; the
/// values come back for the caller to store. A terminal method runs the login command inside a
/// Unix PTY, surfaces terminal output and any login URL, and then opens a fresh ACP session to
/// verify persisted credentials. An agent method runs `authenticate`, a URL sign-in the agent
/// asks for meanwhile becomes a browser interaction. Either way a session must open.
pub async fn sign_in(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
    method: &ProbeAuthMethod,
    flow: &FlowHandle,
) -> Result<BTreeMap<String, String>, String> {
    if method.kind == "terminal" {
        #[cfg(any(unix, windows))]
        {
            super::terminal::run_terminal_sign_in(factory, target, cwd, method, flow).await?;
            return Ok(BTreeMap::new());
        }
        #[cfg(not(any(unix, windows)))]
        {
            return Err(
                "Interactive provider login is unavailable on this environment.".to_owned(),
            );
        }
    }
    let mut values = BTreeMap::new();
    let mut url_auth = None;
    if method.kind == "env_var" {
        let names = credential_names(&method.env_var_names)?;
        if !names.is_empty() {
            values = flow.ask_credentials(&names).await?;
        }
    } else {
        url_auth = Some(flow.url_auth());
    }
    let verifying = flow.clone();
    let linked = flow.clone();
    let run = Arc::new(
        SignInRun::new(SignInAction::Authenticate {
            method_id: method.id.clone(),
        })
        .on_verifying(move || verifying.verifying())
        .on_link(move |url, code| linked.sign_in_link(url, code)),
    );
    run_on_agent(factory, target, cwd, &values, run, url_auth).await?;
    Ok(values)
}
