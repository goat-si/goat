//! Grok in-app xAI API key sign-in and sign-out, ported from GOAT v1
//! (`packages/provider-grok/src/server/auth.ts:77-240`, `driver.ts:188-241`).
//!
//! The user pastes an xAI API key into a secret `credentials` interaction (`api-key` / `apiKey`).
//! GOAT verifies it against `https://api.x.ai/v1/models` with a bearer token, then stores it
//! atomically in the instance's private 0600 credential file. Sign-out deletes the stored key.
//! The key is never echoed in logs, auth state, or error messages.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    CredentialOwner, ProviderAuthMethod, ProviderAuthMethodType, ProviderAuthPhase,
    ProviderAuthResponse, ProviderAuthState, ProviderCredentialField, ProviderSetup,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use tokio::io::{AsyncBufReadExt, AsyncReadExt};
use tokio::sync::mpsc;

use super::grok_auth::{GROK_API_KEY_ENV, GrokAuth, resolve_key};
use super::grok_slots::{GrokAuthSlot, GrokSlotConfig, scrub_and_pin_env_map};
use crate::engine::AcpEngineFactory;

/// v1 `auth.ts:23-24`.
pub const API_KEY_METHOD_ID: &str = "api-key";
pub const API_KEY_FIELD: &str = "apiKey";
/// Slot A (`<data_dir>/auth/grok-unified/`): official `grok login` for unified Grok Build / Cursor.
pub const UNIFIED_OAUTH_METHOD_ID: &str = "grok-unified-oauth";
/// Slot B (`<data_dir>/auth/grok-legacy-sub/`): the xAI account's own device sign-in for a legacy
/// Grok subscription ([super::grok_xai_oauth]).
pub const LEGACY_SUB_OAUTH_METHOD_ID: &str = "grok-legacy-sub-oauth";

const VERIFY_TIMEOUT: Duration = Duration::from_secs(15);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const ENV_OVERRIDES_START: &str =
    "Remove XAI_API_KEY from this provider's environment before saving a key here.";
const ENV_OVERRIDES_SAVING: &str = "XAI_API_KEY overrides this key; remove it before saving.";
const VERIFY_FAILED: &str = "Could not verify the Grok API key. Try again.";
const SAVE_FAILED: &str = "Could not save the Grok API key. Try again.";
const LOGOUT_ENV_ONLY: &str =
    "Remove XAI_API_KEY from this provider's environment to disconnect it.";
const LOGOUT_REMOVE_FAILED: &str = "Could not remove the stored Grok API key. Try again.";
const LOGOUT_STILL_ENV: &str =
    "Removed the saved API key. XAI_API_KEY in this provider's environment still signs Grok in.";

/// v1 `withGrokAuthPresentation` (`auth.ts:87-90`).
pub fn setup() -> ProviderSetup {
    ProviderSetup {
        can_authenticate: true,
        can_install: false,
        documentation_url: None,
    }
}

/// Advertised Grok sign-in methods:
/// - `api-key` stays first for backward compatibility with existing flows/tests.
/// - `grok-unified-oauth` signs into isolated Slot A (`<data_dir>/auth/grok-unified/`) via `grok login`.
/// - `grok-legacy-sub-oauth` signs into isolated Slot B (`<data_dir>/auth/grok-legacy-sub/`) with the
///   xAI account's own device sign-in.
pub fn methods() -> Vec<ProviderAuthMethod> {
    vec![
        ProviderAuthMethod {
            id: API_KEY_METHOD_ID.to_owned(),
            account_email: None,
            can_remove: None,
            name: "xAI API key".to_owned(),
            description: Some(
                "Paste an API key from the xAI console. It stays on this server.".to_owned(),
            ),
            r#type: ProviderAuthMethodType::Credentials,
        },
        ProviderAuthMethod {
            id: UNIFIED_OAUTH_METHOD_ID.to_owned(),
            account_email: None,
            can_remove: None,
            name: "Grok Build / Cursor (Unified)".to_owned(),
            description: Some(
                "Sign in via official `grok login` in GOAT 2's isolated unified slot.".to_owned(),
            ),
            r#type: ProviderAuthMethodType::Agent,
        },
        ProviderAuthMethod {
            id: LEGACY_SUB_OAUTH_METHOD_ID.to_owned(),
            account_email: None,
            can_remove: None,
            name: "Legacy Grok subscription".to_owned(),
            description: Some(
                "Sign in directly with your xAI / Grok account in GOAT 2's isolated legacy subscription slot."
                    .to_owned(),
            ),
            r#type: ProviderAuthMethodType::Agent,
        },
    ]
}

/// Map an OAuth sign-in method id to its isolated [GrokAuthSlot].
pub fn slot_for_method_id(method_id: &str) -> Option<GrokAuthSlot> {
    match method_id {
        UNIFIED_OAUTH_METHOD_ID => Some(GrokAuthSlot::Unified),
        LEGACY_SUB_OAUTH_METHOD_ID => Some(GrokAuthSlot::LegacySub),
        _ => None,
    }
}

/// True when the instance's effective environment (instance variables over host environment)
/// carries a non-blank `XAI_API_KEY`. An explicit blank instance override masks an inherited key.
pub(crate) fn merged_env_has_key(target: &ProviderTarget) -> bool {
    let set = target
        .launch
        .as_ref()
        .and_then(|launch| launch.env.get(GROK_API_KEY_ENV))
        .map(String::as_str);
    resolve_key(set, std::env::var(GROK_API_KEY_ENV).ok(), None).0
}

/// Start an in-app Grok sign-in flow for `target`:
/// - `None` or `Some("api-key")`: xAI API key credentials flow (v1 `makeGrokAuth`).
/// - `Some("grok-unified-oauth")`: official `grok login` inside isolated Slot A.
/// - `Some("grok-legacy-sub-oauth")`: the xAI account's device sign-in into isolated Slot B.
pub fn start(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    method_id: Option<String>,
    updates: mpsc::UnboundedSender<ProviderAuthState>,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_start".into()))?;
    if let Some(slot) = method_id.as_deref().and_then(slot_for_method_id) {
        if slot == GrokAuthSlot::LegacySub {
            return super::grok_xai_oauth::start_legacy_sub(auth, target, updates);
        }
        return start_slot_oauth(factory, auth, target, slot, updates);
    }
    if method_id
        .as_deref()
        .is_some_and(|id| id != API_KEY_METHOD_ID)
    {
        return Err(EngineError::Unsupported(
            "The provider did not advertise this sign-in method.".into(),
        ));
    }
    if merged_env_has_key(target) {
        return Err(EngineError::Unavailable(ENV_OVERRIDES_START.to_owned()));
    }
    let target = target.clone();
    let instance_id = target.instance_id.clone();
    let flows = auth.flows();
    Ok(flows.start_with_owner(
        &instance_id,
        methods(),
        Some(CredentialOwner::Goat2),
        updates,
        move |flow| async move {
            let mut values = flow
                .ask_credentials_with(
                    API_KEY_METHOD_ID,
                    vec![ProviderCredentialField {
                        name: API_KEY_FIELD.to_owned(),
                        label: "API key".to_owned(),
                        secret: true,
                    }],
                )
                .await?;
            let key = values
                .remove(API_KEY_FIELD)
                .map(|v| v.trim().to_owned())
                .unwrap_or_default();
            if key.is_empty() {
                return Err("Enter an API key to continue.".to_owned());
            }
            flow.verifying();
            if merged_env_has_key(&target) {
                return Err(ENV_OVERRIDES_SAVING.to_owned());
            }
            verify_api_key(auth.verify_endpoint(), &key).await?;
            if merged_env_has_key(&target) {
                return Err(ENV_OVERRIDES_SAVING.to_owned());
            }
            auth.save_key(target.instance_id.as_str(), &key)
                .map_err(|_| SAVE_FAILED.to_owned())?;
            Ok(())
        },
    ))
}

pub fn respond(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    flow_id: &str,
    interaction_id: &str,
    response: ProviderAuthResponse,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_respond".into()))?;
    auth.flows().respond(
        target.instance_id.as_str(),
        flow_id,
        interaction_id,
        response,
    )
}

pub async fn complete(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    flow_id: &str,
    callback_url: &str,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_complete".into()))?;
    auth.flows()
        .complete(target.instance_id.as_str(), flow_id, callback_url)
        .await
}

pub fn cancel(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    flow_id: &str,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_cancel".into()))?;
    auth.flows().cancel(target.instance_id.as_str(), flow_id)
}

/// Remove the instance's stored xAI API key and/or active isolated slot credentials.
/// Never touches `~/.grok`, `~/.opencodex`, or the non-active slot.
pub fn logout(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_logout".into()))?;
    let instance_id = target.instance_id.as_str();
    auth.flows().end(instance_id);
    let has_stored = auth.has_key(instance_id);
    let active_slot = active_slot_for(factory, target);
    let has_slot = auth.slot_status(active_slot, instance_id).signed_in;
    let has_env = merged_env_has_key(target);
    if !has_stored && !has_slot && has_env {
        return Err(EngineError::Unavailable(LOGOUT_ENV_ONLY.to_owned()));
    }
    if has_stored {
        auth.remove_key(instance_id)
            .map_err(|_| EngineError::Unavailable(LOGOUT_REMOVE_FAILED.to_owned()))?;
    }
    if has_slot {
        auth.slots()
            .clear_slot(active_slot, instance_id)
            .map_err(|_| EngineError::Unavailable(LOGOUT_REMOVE_FAILED.to_owned()))?;
    }
    Ok(ProviderAuthState {
        instance_id: target.instance_id.clone(),
        phase: ProviderAuthPhase::Idle,
        flow_id: None,
        authorization_url: None,
        expires_at: None,
        message: Some(if has_env {
            LOGOUT_STILL_ENV.to_owned()
        } else {
            "Signed out.".to_owned()
        }),
        methods: Some(methods()),
        interaction: None,
        credential_owner: Some(CredentialOwner::Goat2),
        loopback_relay: None,
        failure: None,
    })
}

fn active_slot_for(factory: &AcpEngineFactory, target: &ProviderTarget) -> GrokAuthSlot {
    let Ok(scoped) = crate::probe::instance_factory(factory, target) else {
        return GrokAuthSlot::Unified;
    };
    let cwd = crate::probe::support::safe_process_cwd().unwrap_or_else(|| PathBuf::from("."));
    let Ok(cmd) = crate::probe::effective_command(&scoped, scoped.probe_config(), &cwd) else {
        return GrokAuthSlot::Unified;
    };
    cmd.env
        .iter()
        .rev()
        .find(|(k, _)| k == super::grok_slots::GROK_SLOT_NAMESPACE_ENV)
        .map(|(_, v)| {
            if v == super::grok_slots::GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE {
                GrokAuthSlot::LegacySub
            } else {
                GrokAuthSlot::Unified
            }
        })
        .unwrap_or(GrokAuthSlot::Unified)
}

fn resolve_grok_login_program(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    slot: GrokAuthSlot,
) -> (PathBuf, BTreeMap<String, String>) {
    let cwd = crate::probe::support::safe_process_cwd().unwrap_or_else(|| PathBuf::from("."));
    let mut env = inherited_login_env(std::env::vars());
    let mut program = PathBuf::from("grok");
    if let Ok(scoped) = crate::probe::instance_factory(factory, target) {
        if let Some(slot_program) = scoped
            .flavor()
            .grok_program_for_slot(slot, target.instance_id.as_str())
        {
            program = slot_program;
        }
        if let Ok(cmd) = crate::probe::effective_command(&scoped, scoped.probe_config(), &cwd) {
            if program == Path::new("grok") {
                program = cmd.program;
            }
            for (k, v) in cmd.env {
                crate::probe::support::set_env(&mut env, k, v);
            }
        }
    }
    if let Some(launch) = &target.launch {
        if let Some(bin) = &launch.binary
            && slot != GrokAuthSlot::LegacySub
        {
            program = bin.clone();
        }
        for (k, v) in &launch.env {
            crate::probe::support::set_env(&mut env, k.clone(), v.clone());
        }
    }
    (program, env)
}

/// The environment `grok login` starts from: this process's variables without the host's runtime
/// ones (its token, data dir, port, helper entries, Electron's node switch), which a child must
/// never inherit (`goat2_engine_api::process::scrub_host_runtime_env`).
fn inherited_login_env(
    vars: impl IntoIterator<Item = (String, String)>,
) -> BTreeMap<String, String> {
    vars.into_iter()
        .filter(|(name, _)| {
            !goat2_engine_api::process::is_host_runtime_env_key(name)
                && !name.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
        })
        .collect()
}

fn start_slot_oauth(
    factory: &AcpEngineFactory,
    auth: std::sync::Arc<GrokAuth>,
    target: &ProviderTarget,
    slot: GrokAuthSlot,
    updates: mpsc::UnboundedSender<ProviderAuthState>,
) -> Result<ProviderAuthState, EngineError> {
    let instance_id = target.instance_id.clone();
    let (program, mut base_env) = resolve_grok_login_program(factory, target, slot);
    let slot_home = auth
        .slots()
        .ensure_slot_home(slot, instance_id.as_str())
        .map_err(|_| {
            EngineError::Unavailable("Could not prepare isolated Grok auth slot.".into())
        })?;
    let slot_cfg = GrokSlotConfig {
        active_slot: slot,
        ..Default::default()
    };
    scrub_and_pin_env_map(&mut base_env, &slot_home, &slot_cfg);
    base_env.insert("GROK_DISABLE_AUTOUPDATER".to_owned(), "1".to_owned());

    let sensitive = factory.probe_config().sensitive_env.clone();
    let flows = auth.flows();
    let flow_instance_id = instance_id.clone();
    Ok(flows.start_with_owner(
        &instance_id,
        methods(),
        Some(CredentialOwner::Goat2),
        updates,
        move |flow| async move {
            run_official_grok_login(&program, &base_env, &sensitive, &flow).await?;
            flow.verifying();
            let status = auth.slot_status(slot, flow_instance_id.as_str());
            // `grok login` exiting 0 is not a sign-in until its credentials are in the slot (the
            // slot pins GROK_HOME, where it writes auth.json): nothing is recorded as signed in
            // without them.
            if !status.has_auth_file {
                return Err(
                    "Grok sign-in finished without saving credentials. Start sign-in again."
                        .to_owned(),
                );
            }
            auth.slots()
                .save_slot_record(
                    slot,
                    flow_instance_id.as_str(),
                    Some(slot.label().to_owned()),
                    status.account_email,
                )
                .map_err(|_| "Could not persist Grok slot login state.".to_owned())?;
            Ok(())
        },
    ))
}

async fn run_official_grok_login(
    program: &Path,
    env: &BTreeMap<String, String>,
    sensitive: &[String],
    flow: &crate::sign_in::FlowHandle,
) -> Result<(), String> {
    let start = tokio::time::Instant::now();
    let selected = crate::probe::support::select_for_action(
        program,
        env,
        sensitive,
        Duration::from_millis(crate::probe::grok::VERSION_PROBE_TIMEOUT_MS),
    )
    .await?;
    run_official_grok_login_with_timeout(
        &selected,
        env,
        flow,
        LOGIN_TIMEOUT.saturating_sub(start.elapsed()),
    )
    .await
}

fn truncate_utf8_bytes(s: &mut String, max_bytes: usize) {
    if s.len() > max_bytes {
        let mut cut = max_bytes;
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
}

/// Read one line keeping at most `max_bytes` in memory, discarding any remaining bytes until `\n`
/// (or EOF) without allocating past `max_bytes`. Returns `Ok(None)` at EOF.
async fn read_capped_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut saw_any = false;
    let mut truncated = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if !saw_any {
                return Ok(None);
            }
            break;
        }
        saw_any = true;
        let newline = available.iter().position(|&b| b == b'\n');
        let content = match newline {
            Some(nl) => &available[..nl],
            None => available,
        };
        if !truncated {
            let remaining = max_bytes.saturating_sub(buf.len());
            if content.len() <= remaining {
                buf.extend_from_slice(content);
            } else {
                buf.extend_from_slice(&content[..remaining]);
                truncated = true;
            }
        }
        let consume_len = newline.map_or(available.len(), |nl| nl + 1);
        reader.consume(consume_len);
        if newline.is_some() {
            break;
        }
    }
    if !truncated && buf.last() == Some(&b'\r') {
        buf.pop();
    }
    let mut line = String::from_utf8_lossy(&buf).into_owned();
    truncate_utf8_bytes(&mut line, max_bytes);
    Ok(Some(line))
}

async fn drain_login_stream<R: tokio::io::AsyncRead + Unpin>(
    stream: R,
    tx: mpsc::UnboundedSender<String>,
    max_lines: usize,
    max_line_bytes: usize,
) {
    let mut reader = tokio::io::BufReader::new(stream);
    let mut forwarded = 0usize;
    while forwarded < max_lines {
        match read_capped_line(&mut reader, max_line_bytes).await {
            Ok(Some(line)) => {
                forwarded += 1;
                if tx.send(line).is_err() {
                    return;
                }
            }
            Ok(None) | Err(_) => return,
        }
    }
    // Always drain to EOF with a fixed 4 KiB buffer so a verbose `grok login` child never receives
    // SIGPIPE and unbounded no-newline output cannot grow memory.
    let mut discard = [0u8; 4096];
    while matches!(reader.read(&mut discard).await, Ok(n) if n > 0) {}
}

async fn run_official_grok_login_with_timeout(
    program: &Path,
    env: &BTreeMap<String, String>,
    flow: &crate::sign_in::FlowHandle,
    timeout: Duration,
) -> Result<(), String> {
    goat2_engine_api::vault_fence::refuse_unasked().map_err(|error| error.to_string())?;
    let (resolved, lead_args) = crate::process::resolve_launch(
        program,
        &|name| crate::probe::support::env_get(env, name).map(std::ffi::OsString::from),
        None,
    )
    .map_err(|_| "Grok CLI (`grok`) was not found on PATH.".to_owned())?;
    let mut cmd = tokio::process::Command::new(resolved);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
    cmd.args(lead_args)
        .arg("login")
        .env_clear()
        .envs(env)
        .env("NO_OPEN_BROWSER", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // Also for variables a caller put into `env`: the host's runtime variables never reach the child.
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    #[cfg(unix)]
    cmd.process_group(0);
    // No Node inspector in the child: a followed npm shim starts node.exe itself
    // (goat2_engine_api::node_inspector; Terra r1 of R-FP-6).
    goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), false);
    let (mut child, tree) = goat2_engine_api::spawn_guard::ProcessTree::spawn(
        &mut cmd,
        crate::process::spawn_retrying_text_busy,
    )
    .map_err(|_| "Could not start `grok login`.".to_owned())?;
    let child_pid = child.id().unwrap_or(0);
    let mut group = crate::probe::support::GroupGuard::new(child.id());
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (line_tx, mut line_rx) = mpsc::unbounded_channel::<String>();
    const MAX_LOGIN_OUTPUT_LINES: usize = 512;
    const MAX_LOGIN_LINE_BYTES: usize = 4096;
    if let Some(out) = stdout {
        let tx = line_tx.clone();
        tokio::spawn(drain_login_stream(
            out,
            tx,
            MAX_LOGIN_OUTPUT_LINES,
            MAX_LOGIN_LINE_BYTES,
        ));
    }
    if let Some(err) = stderr {
        let tx = line_tx.clone();
        tokio::spawn(drain_login_stream(
            err,
            tx,
            MAX_LOGIN_OUTPUT_LINES,
            MAX_LOGIN_LINE_BYTES,
        ));
    }
    drop(line_tx);

    let deadline = tokio::time::Instant::now() + timeout;
    let mut seen_url: Option<String> = None;
    let mut seen_code: Option<String> = None;
    let mut output_tail = String::new();
    const MAX_TAIL_BYTES: usize = 8192;
    let owner = (child_pid != 0).then_some(goat2_engine_api::loopback_callback::ListenerOwner {
        pid: child_pid,
        pgid: Some(child_pid),
    });
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                group.kill();
                tree.kill(&mut child);
                let _ = child.wait().await;
                group.disarm();
                return Err("Grok login timed out. Start sign-in again.".to_owned());
            }
            maybe_line = line_rx.recv() => {
                if let Some(line) = maybe_line {
                    if output_tail.len() + line.len() < MAX_TAIL_BYTES {
                        output_tail.push_str(&line);
                        output_tail.push('\n');
                    }
                    if let Some(url) = crate::sign_in::stderr_sign_in_url(&line) {
                        seen_url = Some(url);
                    }
                    if let Some(code) = crate::sign_in::device_code(&line) {
                        seen_code = Some(code);
                    }
                    if let Some(url) = &seen_url {
                        flow.sign_in_link_with_owner(url, seen_code.as_deref(), owner);
                    }
                } else {
                    break;
                }
            }
        }
    }
    let status = match tokio::time::timeout_at(deadline, child.wait()).await {
        Ok(Ok(status)) => {
            tree.close();
            group.disarm();
            status
        }
        Ok(Err(_)) => {
            group.kill();
            tree.kill(&mut child);
            let _ = child.wait().await;
            group.disarm();
            return Err("Grok login process failed.".to_owned());
        }
        Err(_) => {
            group.kill();
            tree.kill(&mut child);
            let _ = child.wait().await;
            group.disarm();
            return Err("Grok login timed out. Start sign-in again.".to_owned());
        }
    };
    if status.success() {
        Ok(())
    } else if let Some(guidance) =
        goat2_engine_api::headless_auth::classify_headless_auth_error(&output_tail)
    {
        Err(format!(
            "{} You can also sign in with an xAI API key.",
            guidance.message
        ))
    } else {
        Err("Grok login did not complete. Check your browser or try again.".to_owned())
    }
}

/// Verify `key` with `GET <endpoint>` + `Authorization: Bearer <key>` (v1 `driver.ts:192-219`).
/// Never includes the key or upstream response body in the returned error.
pub(crate) async fn verify_api_key(endpoint: &str, key: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(VERIFY_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| VERIFY_FAILED.to_owned())?;
    let response = client
        .get(endpoint)
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| VERIFY_FAILED.to_owned())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(VERIFY_FAILED.to_owned())
    }
}

#[cfg(all(test, unix))]
#[path = "grok_sign_in_cli_path_tests.rs"]
mod cli_path;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write mock grok login script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod script");
        path
    }

    #[tokio::test]
    async fn verbose_login_child_is_drained_without_sigpipe() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "grok-verbose",
            "#!/bin/sh\ni=0\nwhile [ \"$i\" -lt 700 ]; do\n  echo \"stdout-line-$i\"\n  echo \"stderr-line-$i\" >&2\n  i=$((i + 1))\ndone\nexit 0\n",
        );
        let flows = std::sync::Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let script_clone = script.clone();
        let _ = flows.start_with_owner(
            &goat2_contracts::ProviderInstanceId::from("grok"),
            methods(),
            Some(CredentialOwner::Goat2),
            tx,
            move |flow| async move {
                let mut env = BTreeMap::new();
                env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
                run_official_grok_login_with_timeout(
                    &script_clone,
                    &env,
                    &flow,
                    Duration::from_secs(10),
                )
                .await
            },
        );
        let mut final_phase = ProviderAuthPhase::Idle;
        while let Some(state) = rx.recv().await {
            final_phase = state.phase;
            if matches!(
                final_phase,
                ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
            ) {
                break;
            }
        }
        assert_eq!(
            final_phase,
            ProviderAuthPhase::Succeeded,
            "verbose login child (>512 lines) must be drained without SIGPIPE"
        );
    }

    #[tokio::test]
    async fn hanging_login_child_after_pipe_close_is_killed_on_timeout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "grok-hang",
            "#!/bin/sh\nexec 1>&- 2>&-\nsleep 15\nexit 0\n",
        );
        let flows = std::sync::Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let script_clone = script.clone();
        let started = std::time::Instant::now();
        let _ = flows.start_with_owner(
            &goat2_contracts::ProviderInstanceId::from("grok"),
            methods(),
            Some(CredentialOwner::Goat2),
            tx,
            move |flow| async move {
                let mut env = BTreeMap::new();
                env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
                run_official_grok_login_with_timeout(
                    &script_clone,
                    &env,
                    &flow,
                    Duration::from_millis(250),
                )
                .await
            },
        );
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
        let elapsed = started.elapsed();
        let state = final_state.expect("timeout must terminate sign-in flow");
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
        assert!(
            elapsed < Duration::from_secs(5),
            "hanging child was not killed promptly on timeout ({elapsed:?})"
        );
    }

    fn mkfifo(path: &Path) {
        let cpath = std::ffi::CString::new(path.display().to_string()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
    }

    /// Wave 10 P2-2: timeout kills not only `grok login` itself, but also grandchildren in its
    /// process group.
    #[tokio::test]
    async fn timeout_kills_grandchild_process_group() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ready = dir.path().join("ready");
        let held = dir.path().join("held");
        mkfifo(&ready);
        mkfifo(&held);
        let script = write_script(
            dir.path(),
            "grok-grandchild",
            &format!(
                "#!/bin/sh\nsh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' &\nexec sleep 1000\n",
                held.display(),
                ready.display(),
            ),
        );
        let reader_task = {
            let held = held.clone();
            tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
        };
        let pid_task = {
            let ready = ready.clone();
            tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
        };
        let flows = std::sync::Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let script_clone = script.clone();
        let _ = flows.start_with_owner(
            &goat2_contracts::ProviderInstanceId::from("grok"),
            methods(),
            Some(CredentialOwner::Goat2),
            tx,
            move |flow| async move {
                let mut env = BTreeMap::new();
                env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
                run_official_grok_login_with_timeout(
                    &script_clone,
                    &env,
                    &flow,
                    Duration::from_millis(400),
                )
                .await
            },
        );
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
        let state = final_state.expect("timeout must end sign-in flow");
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
        if tokio::time::timeout(Duration::from_secs(2), gone)
            .await
            .is_err()
        {
            // SAFETY: clean up leaked grandchild so the blocked reader returns.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("grok login grandchild {pid} survived timeout");
        }
    }

    /// Wave 10 P2-2: huge lines (with or without newlines) are bounded before allocation, excess
    /// bytes are discarded until `\n`, and subsequent lines are still parsed normally.
    #[tokio::test]
    async fn read_capped_line_bounds_huge_no_newline_and_resumes_next_line() {
        let mut input = vec![b'x'; 256 * 1024];
        input.push(b'\n');
        input.extend_from_slice(b"https://accounts.x.ai/device?user_code=ABCD-1234\r\n");
        let mut reader = tokio::io::BufReader::with_capacity(4096, input.as_slice());
        let first = read_capped_line(&mut reader, 4096)
            .await
            .unwrap()
            .expect("first line");
        assert_eq!(first.len(), 4096);
        assert!(first.bytes().all(|b| b == b'x'));
        let second = read_capped_line(&mut reader, 4096)
            .await
            .unwrap()
            .expect("second line");
        assert_eq!(second, "https://accounts.x.ai/device?user_code=ABCD-1234");
        assert!(read_capped_line(&mut reader, 4096).await.unwrap().is_none());

        // Huge line with NO trailing newline at all (EOF terminated).
        let huge_no_nl = vec![b'z'; 256 * 1024];
        let mut reader = tokio::io::BufReader::with_capacity(4096, huge_no_nl.as_slice());
        let line = read_capped_line(&mut reader, 4096)
            .await
            .unwrap()
            .expect("eof line");
        assert_eq!(line.len(), 4096);
        assert!(read_capped_line(&mut reader, 4096).await.unwrap().is_none());
    }

    /// Wave 10 P2-2 end-to-end: a `grok login` child emitting a huge no-newline prefix line, a
    /// sign-in link, and >512 trailing lines (exercising the fixed 4 KiB drain) succeeds cleanly.
    #[tokio::test]
    async fn huge_stdout_line_is_bounded_and_login_captures_link() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = write_script(
            dir.path(),
            "grok-huge-line",
            "#!/bin/sh\nhead -c 262144 /dev/zero | tr '\\0' x\nprintf '\\n'\necho 'Open https://accounts.x.ai/device?user_code=WXYZ-9876'\ni=0\nwhile [ \"$i\" -lt 600 ]; do\n  echo \"tail-$i\"\n  i=$((i + 1))\ndone\nhead -c 65536 /dev/zero | tr '\\0' y\nexit 0\n",
        );
        let flows = std::sync::Arc::new(crate::sign_in::SignInFlows::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let script_clone = script.clone();
        let _ = flows.start_with_owner(
            &goat2_contracts::ProviderInstanceId::from("grok"),
            methods(),
            Some(CredentialOwner::Goat2),
            tx,
            move |flow| async move {
                let mut env = BTreeMap::new();
                env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
                run_official_grok_login_with_timeout(
                    &script_clone,
                    &env,
                    &flow,
                    Duration::from_secs(10),
                )
                .await
            },
        );
        let mut saw_url = false;
        let mut final_phase = ProviderAuthPhase::Idle;
        while let Some(state) = rx.recv().await {
            if state
                .authorization_url
                .as_deref()
                .is_some_and(|u| u.contains("accounts.x.ai/device"))
            {
                saw_url = true;
            }
            final_phase = state.phase;
            if matches!(
                final_phase,
                ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
            ) {
                break;
            }
        }
        assert!(saw_url, "login URL after huge line must still be captured");
        assert_eq!(final_phase, ProviderAuthPhase::Succeeded);
    }

    /// The host's runtime variables (its token, data dir, port, Electron's node switch) never
    /// reach `grok login`; the person's own environment does.
    #[test]
    fn grok_login_env_drops_the_host_runtime_variables() {
        let env = inherited_login_env([
            ("PATH".to_owned(), "/usr/bin".to_owned()),
            ("HOME".to_owned(), "/home/person".to_owned()),
            ("GOAT2_HOST_TOKEN".to_owned(), "host-secret".to_owned()),
            ("GOAT2_DATA_DIR".to_owned(), "/data".to_owned()),
            ("GOAT2_HOST_PORT".to_owned(), "4100".to_owned()),
            ("ELECTRON_RUN_AS_NODE".to_owned(), "1".to_owned()),
        ]);
        let names: Vec<&str> = env.keys().map(String::as_str).collect();
        assert_eq!(names, ["HOME", "PATH"]);
    }
}
