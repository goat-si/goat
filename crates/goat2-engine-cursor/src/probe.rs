//! The Cursor CLI probe: `--version`, `status --format json`, and once that confirms a sign-in the
//! parameterized model catalog of `cursor-agent acp` ([catalog]) next to the account's usage. A CLI
//! without the JSON status or the catalog is read from its text output (`status`,
//! `--list-models`). [skills] lists a workspace's skills.

use std::io;
use std::time::Duration;

use goat2_contracts::{
    ProviderAuthSource, ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus,
    ServerProviderModel, ServerProviderState,
};
use goat2_engine_api::{ProbeUsageUpdate, ProviderTarget};
use goat2_engine_sdk::process::{ChildProcess, Launch};
use tokio::io::AsyncReadExt;

use crate::args::instance_command;

mod catalog;
pub(crate) mod skills;

/// Extract a version token from output such as `cursor-agent 1.2.3`.
pub fn parse_version(output: &str) -> Option<String> {
    output.split_whitespace().find_map(|token| {
        let token = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.');
        let version = token.strip_prefix('v').unwrap_or(token);
        // A version is exposed in provider metadata. Never include an arbitrary
        // suffix from a launcher diagnostic, even after a valid major.minor.
        let dotted = version.len() <= 64
            && version.contains('.')
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
        (dotted || goat2_engine_api::cli::is_cursor_version(version)).then(|| version.to_owned())
    })
}

/// Return the recognized status and optional account email. Unknown text is never treated as
/// proof of authentication.
pub fn parse_status(output: &str) -> (ServerProviderAuthStatus, Option<String>) {
    for line in output.lines().map(str::trim) {
        let lower = line.to_ascii_lowercase();
        if lower.contains("not logged in")
            || lower.contains("not signed in")
            || lower.contains("logged out")
        {
            return (ServerProviderAuthStatus::Unauthenticated, None);
        }
        // "Logged in as a@b" with or without a leading check mark; ASCII lowering keeps byte offsets.
        for marker in ["logged in as ", "signed in as "] {
            if let Some(at) = lower.find(marker) {
                let account = line[at + marker.len()..].trim();
                let email = (!account.is_empty()).then(|| account.to_owned());
                return (ServerProviderAuthStatus::Authenticated, email);
            }
        }
    }
    (ServerProviderAuthStatus::Unknown, None)
}

/// The answer of `status --format json`, or None when the output is no such answer (a CLI from
/// before the option). A half sign-in or a failed check is Unknown: neither proves an account.
fn parse_status_json(output: &str) -> Option<(ServerProviderAuthStatus, Option<String>)> {
    let json = output.get(output.find('{')?..=output.rfind('}')?)?;
    let answer: serde_json::Value = serde_json::from_str(json).ok()?;
    Some(match answer.get("status")?.as_str()? {
        "authenticated" => {
            let email = answer
                .pointer("/userInfo/email")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|email| !email.is_empty())
                .map(str::to_owned);
            (ServerProviderAuthStatus::Authenticated, email)
        }
        "unauthenticated" => (ServerProviderAuthStatus::Unauthenticated, None),
        _ => (ServerProviderAuthStatus::Unknown, None),
    })
}

/// The first release GOAT supports without a warning.
const MINIMUM_VERSION: &str = "2026.10.21";

/// What to say about a CLI older than [MINIMUM_VERSION]. Cursor's versions are calendar dates with
/// an optional build hash (`2026.12.23-045d656`). Any other version says nothing about its age.
fn upgrade_guidance(version: &str) -> Option<String> {
    let date = version.split('-').next()?;
    let digits = |range: std::ops::Range<usize>| {
        date.get(range)
            .is_some_and(|part| part.bytes().all(|b| b.is_ascii_digit()))
    };
    let calendar =
        date.len() == 10 && date.starts_with("20") && digits(0..4) && digits(5..7) && digits(8..10);
    // Dates of one width with leading zeros order as text.
    (calendar && date < MINIMUM_VERSION).then(|| {
        format!(
            "Cursor CLI {date} is older than {MINIMUM_VERSION}. Update it with cursor-agent update or Cursor's installer: {}",
            crate::INSTALL_DOCS_URL
        )
    })
}

/// Parse `<id> - <label>` rows, ignoring headings and preserving default markers.
pub fn parse_models(output: &str) -> Vec<ServerProviderModel> {
    output
        .lines()
        .filter_map(|line| {
            let (slug, label) = line.trim().split_once(" - ")?;
            let slug = slug.trim();
            let mut label = label.trim().to_owned();
            if slug.is_empty() || slug.chars().any(char::is_whitespace) || label.is_empty() {
                return None;
            }
            let mut default = false;
            loop {
                let lower = label.to_ascii_lowercase();
                if lower.ends_with("(default)") {
                    default = true;
                    label.truncate(label.len() - "(default)".len());
                } else if lower.ends_with("(current)") {
                    label.truncate(label.len() - "(current)".len());
                } else {
                    break;
                }
                label = label.trim_end().to_owned();
            }
            if label.is_empty() {
                return None;
            }
            Some(ServerProviderModel {
                slug: slug.to_owned(),
                name: label,
                short_name: None,
                sub_provider: None,
                aliases: None,
                badge: None,
                is_custom: false,
                is_default: default.then_some(true),
                is_legacy: None,
                supports_text_generation: None,
                capabilities: None,
            })
        })
        .collect()
}

/// The longest stdout a probe command may print.
const MAX_OUTPUT: u64 = 1024 * 1024;
/// The probe's answer when there is no `cursor-agent`: where to get it ([crate::INSTALL_DOCS_URL]). The
/// in-app install (Settings > Providers) runs Cursor's POSIX installer, so it is named on macOS and Linux only.
#[cfg(unix)]
const NOT_INSTALLED: &str = "Cursor CLI (cursor-agent) is not installed. Install it from Settings > Providers or with Cursor's installer: https://cursor.com/cli";
#[cfg(not(unix))]
const NOT_INSTALLED: &str = "Cursor CLI (cursor-agent) is not installed. Install it with Cursor's installer: https://cursor.com/cli";
const STATUS_TIMEOUT: Duration = Duration::from_secs(15);
/// Both ways to list models together. [CATALOG_TIMEOUT] leaves the text listing a fair share.
const MODELS_TIMEOUT: Duration = Duration::from_secs(20);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(10);
const SIGN_IN_MESSAGE: &str = "Sign in with Cursor or add CURSOR_API_KEY in provider settings.";
/// What the probe says when the configured program is the unified Grok Build binary.
pub const GROK_MESSAGE: &str =
    "This program is Grok Build, not the Cursor CLI. Point the Cursor provider at cursor-agent.";
/// What the probe says when the Cursor program is the same unified binary as `grok` on this machine
/// (one canonical path or SHA-256, crate::unified). Read after "Cursor can't start:" in the app.
pub const UNIFIED_GROK_MESSAGE: &str = "The Cursor program is unified with Grok Build (the same binary as grok on this machine). Use the Grok Build provider, or install the standalone Cursor CLI (cursor-agent) for Cursor.";

/// Run a short CLI command to its end: exit success and bounded stdout and stderr. The process
/// group is ended when it runs over `timeout`; a spawn error comes back as it is (NotFound means
/// not installed).
pub(crate) async fn run(launch: &Launch, timeout: Duration) -> io::Result<(bool, String, String)> {
    let mut child = ChildProcess::spawn(launch)?;
    drop(child.take_stdin());
    let Some(stdout) = child.take_stdout() else {
        child.terminate_group().await;
        return Err(io::Error::other("stdout unavailable"));
    };
    let mut bytes = Vec::new();
    let read_and_wait = async {
        stdout.take(MAX_OUTPUT).read_to_end(&mut bytes).await?;
        child.wait().await
    };
    match tokio::time::timeout(timeout, read_and_wait).await {
        Ok(Ok(status)) => {
            child.shutdown().await;
            Ok((
                status.success(),
                String::from_utf8_lossy(&bytes).into_owned(),
                child.stderr_tail(),
            ))
        }
        Ok(Err(error)) => {
            child.terminate_group().await;
            Err(error)
        }
        Err(_) => {
            child.terminate_group().await;
            Err(io::Error::new(io::ErrorKind::TimedOut, "command timed out"))
        }
    }
}

fn auth(status: ServerProviderAuthStatus) -> ServerProviderAuth {
    ServerProviderAuth {
        status,
        login_state: None,
        source: None,
        plan_tier: None,
        plan_required: None,
        expired: None,
        uses_gemini_api: None,
        uses_stored_gemini_key: None,
        auth_type: None,
        label: None,
        email: None,
        action: None,
        can_logout: None,
        subscription_sharing: None,
        profile_id: None,
        workspace_id: None,
        endpoint: None,
    }
}

struct Outcome {
    installed: bool,
    version: Option<String>,
    binary_path: Option<String>,
    status: ServerProviderState,
    auth: ServerProviderAuth,
    models: Vec<ServerProviderModel>,
    message: Option<String>,
    usage: ProbeUsageUpdate,
}

impl Outcome {
    fn failed(installed: bool, version: Option<String>, message: impl Into<String>) -> Self {
        Self {
            installed,
            version,
            binary_path: None,
            status: ServerProviderState::Error,
            auth: auth(ServerProviderAuthStatus::Unknown),
            models: Vec::new(),
            message: Some(message.into()),
            usage: ProbeUsageUpdate::Unchanged,
        }
    }

    fn into_result(self, checked_at: String) -> ProviderProbeResult {
        let live = !self.models.is_empty();
        ProviderProbeResult {
            installed: self.installed,
            version: self.version,
            installed_version: None,
            cli: None,
            binary_path: self.binary_path,
            status: self.status,
            auth: self.auth,
            provider_sources: None,
            models: self.models,
            catalog_freshness: live.then_some(goat2_contracts::CatalogFreshness::Live),
            catalog_fetched_at: live.then(|| checked_at.clone()),
            slash_commands: None,
            skills: None,
            checked_at,
            message: self.message,
        }
    }
}

/// Whether the instance runs with an API key: its launch environment's, else the host's the child
/// inherits, unless the instance points at another backend (crate::stored_sign_in::Scope).
pub(crate) fn uses_api_key(target: &ProviderTarget) -> bool {
    crate::stored_sign_in::Scope::from_env(target, None)
        .api_key
        .is_some()
}

/// A probe command with the instance's credential scope: the host's key or token removed for
/// another backend, GOAT's stored sign-in as `CURSOR_API_KEY`.
fn scoped(mut launch: Launch, scope: &crate::stored_sign_in::Scope) -> Launch {
    launch
        .env_remove
        .extend(scope.remove.iter().map(std::ffi::OsString::from));
    if let Some((name, value)) = scope.child_env() {
        launch.env_set.retain(|(n, _)| n != name);
        launch.env_set.push((name.into(), value.into()));
    }
    launch
}

/// Install, version, sign-in state and models of one instance, from the CLI's own commands. The
/// shared ACP probe is not used for Cursor: it serves Grok, fx, Antigravity and registry agents and
/// has no `cursor` driver.
pub async fn probe(target: &ProviderTarget) -> ProviderProbeResult {
    probe_with(target, None).await
}

/// [probe] that also knows GOAT's stored browser sign-ins under `data_dir` (crate::stored_sign_in).
pub async fn probe_with(
    target: &ProviderTarget,
    data_dir: Option<&std::path::Path>,
) -> ProviderProbeResult {
    let checked_at = goat2_engine_api::now_rfc3339();
    let usage = std::future::ready(ProbeUsageUpdate::Unchanged.into());
    probe_outcome(target, data_dir, usage)
        .await
        .into_result(checked_at)
}

/// [probe_with] and the account's usage, which gets at most `usage_timeout`.
pub(crate) async fn probe_and_usage(
    target: &ProviderTarget,
    data_dir: Option<&std::path::Path>,
    usage_timeout: Duration,
) -> (ProviderProbeResult, ProbeUsageUpdate) {
    let checked_at = goat2_engine_api::now_rfc3339();
    let usage = crate::usage::read(target, data_dir, &checked_at, usage_timeout);
    let mut outcome = probe_outcome(target, data_dir, usage).await;
    let usage = std::mem::replace(&mut outcome.usage, ProbeUsageUpdate::Unchanged);
    (outcome.into_result(checked_at), usage)
}

fn version_failure(kind: io::ErrorKind) -> Outcome {
    match kind {
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => {
            Outcome::failed(false, None, NOT_INSTALLED)
        }
        // A slow CLI is still installed. Reporting it missing switches off managed instances.
        io::ErrorKind::TimedOut => {
            let mut outcome = Outcome::failed(
                true,
                None,
                "Cursor CLI was slow to respond. GOAT will check again.",
            );
            outcome.status = ServerProviderState::Warning;
            // Unknown auth on a warning otherwise becomes "logged out" in the host manifest.
            outcome.auth.login_state = Some(goat2_contracts::ProviderLoginState::Error);
            outcome
        }
        _ => Outcome::failed(
            true,
            None,
            "Cursor CLI (cursor-agent) could not be started.",
        ),
    }
}

fn scoped_status(
    status: ServerProviderAuthStatus,
    has_credential: bool,
) -> ServerProviderAuthStatus {
    if status == ServerProviderAuthStatus::Unknown && has_credential {
        ServerProviderAuthStatus::Authenticated
    } else {
        status
    }
}

/// The sign-in state, structured where the CLI can. Both commands share one deadline.
async fn read_status(json: &Launch, text: &Launch) -> (ServerProviderAuthStatus, Option<String>) {
    let read = async {
        if let Ok((_, output, _)) = run(json, STATUS_TIMEOUT).await {
            if let Some(answer) = parse_status_json(&output) {
                return answer;
            }
            // A CLI that ignores the option answers in text already.
            let answer = parse_status(&output);
            if answer.0 != ServerProviderAuthStatus::Unknown {
                return answer;
            }
        }
        match run(text, STATUS_TIMEOUT).await {
            Ok((_, output, _)) => parse_status(&output),
            Err(_) => (ServerProviderAuthStatus::Unknown, None),
        }
    };
    tokio::time::timeout(STATUS_TIMEOUT, read)
        .await
        .unwrap_or((ServerProviderAuthStatus::Unknown, None))
}

/// The models of a signed-in instance: the parameterized catalog, else the text listing.
async fn read_models(acp: &Launch, listing: &Launch) -> Vec<ServerProviderModel> {
    let deadline = tokio::time::Instant::now() + MODELS_TIMEOUT;
    let models = catalog::discover(acp, CATALOG_TIMEOUT).await;
    if !models.is_empty() {
        return models;
    }
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    match run(listing, left).await {
        Ok((true, text, _)) => parse_models(&text),
        _ => Vec::new(),
    }
}

/// `usage` is read only for an account that is not signed out. A rejected sign-in goes to no command
/// after `status`, and models are asked for only once the sign-in is confirmed.
async fn probe_outcome(
    target: &ProviderTarget,
    data_dir: Option<&std::path::Path>,
    usage: impl Future<Output = crate::usage::Reading>,
) -> Outcome {
    let (target, version) = match crate::selection::select(target).await {
        Ok(selected) => selected,
        Err(crate::selection::Failure::Launch(kind)) => return version_failure(kind),
        Err(crate::selection::Failure::Authentication) => {
            return Outcome::failed(true, None, crate::selection::VERSION_AUTH);
        }
        Err(crate::selection::Failure::Rejected(message)) => {
            return Outcome::failed(true, None, message);
        }
        Err(crate::selection::Failure::Grok { program, version }) => {
            // Only hash a rejected Grok binary when no working candidate followed it.
            let mut launch = crate::args::base_launch(target.launch.as_ref(), None);
            launch.program = program;
            let message = if crate::unified::launch_shares_grok_build_binary(&launch).await {
                UNIFIED_GROK_MESSAGE
            } else {
                GROK_MESSAGE
            };
            return Outcome::failed(true, version, message);
        }
    };
    let binary_path = target
        .launch
        .as_ref()
        .and_then(|launch| launch.binary.as_ref())
        .and_then(|path| path.to_str())
        .map(str::to_owned);
    let scope = crate::stored_sign_in::Scope::from_env(&target, data_dir);
    let command = |name: &str| instance_command(&target, name).map(|launch| scoped(launch, &scope));
    let (Ok(status_launch), Ok(models_launch), Ok(mut acp_launch)) =
        (command("status"), command("--list-models"), command("acp"))
    else {
        return Outcome::failed(
            true,
            version,
            "Cursor's private config folder for this instance could not be prepared.",
        );
    };
    let json_launch = status_launch.clone().arg("--format").arg("json");
    // The arguments of a session. No session opens here, so no folder needs trust.
    let instance_args = target.launch.as_ref().map(|launch| launch.args.as_slice());
    acp_launch.args = crate::args::acp_args(instance_args.unwrap_or_default(), false)
        .into_iter()
        .map(Into::into)
        .collect();
    let (status, email) = read_status(&json_launch, &status_launch).await;
    let api_key = scope.api_key.is_some();
    // GOAT's stored sign-in is checked like an API key: cursor-agent gets it as CURSOR_API_KEY.
    let stored = scope.stored.as_ref();
    let status = scoped_status(
        status,
        api_key || stored.is_some() || scope.auth_token.is_some(),
    );
    let mut account = auth(status);
    if status == ServerProviderAuthStatus::Unauthenticated {
        account.can_logout = Some(false);
        let message = if api_key {
            "Cursor rejected the API key. Replace CURSOR_API_KEY and try again."
        } else if stored.is_some() {
            "Cursor rejected the saved sign-in. Sign in again."
        } else {
            SIGN_IN_MESSAGE
        };
        return Outcome {
            binary_path,
            auth: account,
            usage: ProbeUsageUpdate::Clear,
            ..Outcome::failed(true, version, message)
        };
    }
    let (models, reading) = if status == ServerProviderAuthStatus::Authenticated {
        account.auth_type = Some(if api_key { "api-key" } else { "browser" }.into());
        account.source = Some(if api_key {
            ProviderAuthSource::ByokApiKey
        } else {
            ProviderAuthSource::SubscriptionOauth
        });
        account.label = Some(
            if api_key {
                "Cursor API key"
            } else {
                "Cursor account"
            }
            .into(),
        );
        account.email = stored.and_then(|s| s.email.clone()).or(email);
        account.can_logout = Some(!api_key);
        tokio::join!(read_models(&acp_launch, &models_launch), usage)
    } else {
        (Vec::new(), usage.await)
    };
    account.plan_tier = reading.plan_tier;
    let outdated = version.as_deref().and_then(upgrade_guidance);
    let (status, message) = if outdated.is_some() {
        (ServerProviderState::Warning, outdated)
    } else if status != ServerProviderAuthStatus::Authenticated {
        (
            ServerProviderState::Warning,
            Some("Cursor sign-in state is unknown.".to_owned()),
        )
    } else if models.is_empty() {
        (
            ServerProviderState::Warning,
            Some("Cursor model discovery returned no models.".to_owned()),
        )
    } else {
        (ServerProviderState::Ready, None)
    };
    Outcome {
        binary_path,
        installed: true,
        version,
        status,
        auth: account,
        models,
        message,
        usage: reading.usage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_timeout_keeps_cursor_installed() {
        let probe = version_failure(io::ErrorKind::TimedOut).into_result(String::new());
        assert!(probe.installed);
        assert_eq!(probe.version, None);
        assert_eq!(probe.cli, None);
        assert_eq!(probe.status, ServerProviderState::Warning);
        assert_eq!(
            probe.auth.login_state,
            Some(goat2_contracts::ProviderLoginState::Error)
        );
        assert!(probe.message.unwrap().contains("check again"));
        assert!(version_failure(io::ErrorKind::Other).installed);
        for kind in [io::ErrorKind::NotFound, io::ErrorKind::PermissionDenied] {
            assert!(!version_failure(kind).installed);
        }
    }

    #[test]
    fn credentials_only_resolve_unknown_cursor_status() {
        use ServerProviderAuthStatus::*;
        let status = |text, credential| scoped_status(parse_status(text).0, credential);
        assert_eq!(status("Not logged in", true), Unauthenticated);
        assert_eq!(status("Not logged in", false), Unauthenticated);
        assert_eq!(status("connection failed", true), Authenticated);
        assert_eq!(status("connection failed", false), Unknown);
        assert_eq!(status("Logged in as user", true), Authenticated);
    }

    #[test]
    fn parses_cli_variants_without_guessing_authentication() {
        assert_eq!(parse_version("cursor-agent v1.2.3\n"), Some("1.2.3".into()));
        assert_eq!(parse_version("cursor-agent unknown"), None);
        assert_eq!(
            parse_status("Logged in as a@example.test"),
            (
                ServerProviderAuthStatus::Authenticated,
                Some("a@example.test".into())
            )
        );
        assert_eq!(
            parse_status(
                "✓ Logged in as b@example.test
"
            ),
            (
                ServerProviderAuthStatus::Authenticated,
                Some("b@example.test".into())
            )
        );
        assert_eq!(
            parse_status("Not logged in"),
            (ServerProviderAuthStatus::Unauthenticated, None)
        );
        assert_eq!(
            parse_status("connection failed"),
            (ServerProviderAuthStatus::Unknown, None)
        );
        let models = parse_models(
            "Available models:\nclaude-4 - Claude 4 (current) (default)\ngpt-5 - GPT 5\n",
        );
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "Claude 4");
        assert_eq!(models[0].is_default, Some(true));
        assert_eq!(models[1].slug, "gpt-5");
    }
}

#[cfg(all(test, unix))]
#[path = "probe/live_tests.rs"]
mod live_tests;
