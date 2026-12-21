//! Which `grok` program and `GROK_HOME` Media Studio runs, and its install and sign-in probe.
//!
//! Media Studio follows GOAT's Grok provider (`goat2_engine_acp::agents::grok_slots`): when the
//! default `grok` instance's active slot (`<data_dir>/auth/grok-unified`, or
//! `<data_dir>/auth/grok-legacy-sub` when "Use legacy Grok subscription" is on) holds a sign-in,
//! every probe and generation pins `GROK_HOME` to that slot (with the provider's env hygiene and
//! Private Inference variables). Otherwise it falls back to the CLI's own home (an inherited
//! `GROK_HOME`, else `~/.grok`), so a terminal `grok login` keeps working.
//!
//! The probe runs `grok models`, the same non-interactive check the provider uses: it prints the
//! login state and model slugs without starting an agent turn. `grok whoami` is not a `grok`
//! subcommand; the CLI took it as a prompt, ran a turn and left a session in `~/.grok/sessions`
//! (#6207), so it is never run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::MediaCliAuthState;
use goat2_engine_acp::agents::grok_slots::{
    GROK_AUTH_PATH_ENV, GROK_HOME_ENV, GROK_PRIVATE_ENDPOINT_ENV, GROK_PRIVATE_INFERENCE_ENV,
    GrokAuthSlot, GrokSlotStore, SCRUBBED_ENV_NAMES, persisted_slot_config, scrub_and_pin_env_map,
};
use goat2_engine_acp::probe::grok::parse_grok_models_cli_output;
use goat2_engine_api::process::{
    is_host_identity_env_key, is_mcp_auth_env_key, is_provider_auth_env_key,
    unrelated_provider_auth_env_keys,
};

use crate::byos::grok_cli::{GROK_STRIPPED_ENV_PREFIXES, GROK_STRIPPED_ENV_VARS};
use crate::byos::{ByosCliRunner, CliCommandSpec};

/// The Grok provider instance whose sign-in Media Studio uses.
pub const GROK_MEDIA_INSTANCE_ID: &str = "grok";
/// Whole budget for the `grok models` probe, a recheck included (inside the 2.4s probe budget).
const GROK_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// A recheck is only worth starting with at least this much of the budget left.
const GROK_RECHECK_MIN: Duration = Duration::from_millis(250);
const GROK_DISABLE_AUTOUPDATER_ENV: &str = "GROK_DISABLE_AUTOUPDATER";
/// The provider credentials a `grok` child may inherit (as the Grok provider's own launch).
const GROK_ALLOWED_AUTH_ENV: &[&str] = &["XAI_API_KEY", "GROK_API_KEY"];

/// Where the `grok` CLI keeps the account Media Studio runs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrokHomeSource {
    /// GOAT's isolated slot home of the default Grok provider instance.
    ActiveSlot(GrokAuthSlot),
    /// The CLI's own home: an inherited `GROK_HOME`, else `~/.grok`.
    CliDefault,
}

/// The program, home and environment every Media Studio `grok` call uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrokCliLaunch {
    pub program: String,
    pub home_source: GrokHomeSource,
    /// Pinned `GROK_HOME` (the slot home, or an explicit CLI home; None: the CLI's own).
    pub grok_home: Option<PathBuf>,
    env_set: BTreeMap<String, String>,
    env_remove: Vec<String>,
    /// The chosen home holds an `auth.json` (presence only; its content is never read here).
    auth_on_disk: bool,
    /// The legacy slot holds GOAT 2's own xAI sign-in, which `grok models` may not report.
    legacy_xai_signed_in: bool,
}

impl GrokCliLaunch {
    /// Resolve the launch for the default Grok instance under `data_dir`. `cli_home` overrides
    /// the CLI's own home used without a signed-in slot (None: inherited `GROK_HOME`, else
    /// `~/.grok`).
    pub fn resolve(data_dir: &Path, cli_home: Option<&Path>) -> Self {
        let config = persisted_slot_config(data_dir, GROK_MEDIA_INSTANCE_ID).unwrap_or_default();
        let store = GrokSlotStore::under_data_dir(data_dir);
        let status = store.slot_status(config.active_slot, GROK_MEDIA_INSTANCE_ID);
        // The slot is handed to the CLI only as the provider would use it: a real, owner-only
        // home (`ensure_slot_home`) whose `auth.json`, if any, is no symlink.
        let slot_usable = status.signed_in
            && !std::fs::symlink_metadata(&status.auth_path)
                .is_ok_and(|meta| meta.file_type().is_symlink())
            && store
                .ensure_slot_home(config.active_slot, GROK_MEDIA_INSTANCE_ID)
                .is_ok();
        if slot_usable {
            let mut env_set = BTreeMap::new();
            scrub_and_pin_env_map(&mut env_set, &status.grok_home, &config);
            let mut env_remove: Vec<String> =
                SCRUBBED_ENV_NAMES.iter().map(|s| (*s).to_owned()).collect();
            for name in [GROK_PRIVATE_INFERENCE_ENV, GROK_PRIVATE_ENDPOINT_ENV] {
                if !env_set.contains_key(name) {
                    env_remove.push(name.to_owned());
                }
            }
            let program = match (config.active_slot, &config.legacy_binary_path) {
                (GrokAuthSlot::LegacySub, Some(pinned)) => pinned.to_string_lossy().into_owned(),
                _ => "grok".to_owned(),
            };
            return Self {
                program,
                home_source: GrokHomeSource::ActiveSlot(config.active_slot),
                grok_home: Some(status.grok_home.clone()),
                env_set,
                env_remove,
                auth_on_disk: status.has_auth_file,
                legacy_xai_signed_in: config.active_slot == GrokAuthSlot::LegacySub
                    && status.xai_signed_in,
            };
        }
        // An explicit CLI home is the one the CLI runs with; otherwise the CLI picks its own.
        let mut env_set = BTreeMap::new();
        let mut env_remove = Vec::new();
        if let Some(home) = cli_home {
            env_set.insert(
                GROK_HOME_ENV.to_owned(),
                home.to_string_lossy().into_owned(),
            );
            env_remove.push(GROK_AUTH_PATH_ENV.to_owned());
        }
        Self {
            program: "grok".to_owned(),
            home_source: GrokHomeSource::CliDefault,
            grok_home: cli_home.map(Path::to_path_buf),
            env_set,
            env_remove,
            auth_on_disk: cli_home
                .map(Path::to_path_buf)
                .or_else(cli_default_home)
                .is_some_and(|home| auth_file_present(&home)),
            legacy_xai_signed_in: false,
        }
    }

    /// The effective `GROK_HOME` for this launch: the pinned slot/CLI home, else inherited
    /// `GROK_HOME`, else `~/.grok`.
    pub(crate) fn effective_grok_home(&self) -> Option<PathBuf> {
        self.grok_home.clone().or_else(cli_default_home)
    }

    /// The `sessions` subdirectory under this launch's effective `GROK_HOME` where `grok` CLI
    /// (>= 1.0.116) may save generated media outputs.
    pub(crate) fn sessions_dir(&self) -> Option<PathBuf> {
        self.effective_grok_home().map(|home| home.join("sessions"))
    }

    /// A bounded, non-interactive `grok` invocation with this launch's program and environment
    /// over the provider-wide proxy scrubbing. Like the Grok provider's launch, the child keeps no
    /// inherited host identity, MCP credentials or other providers' keys (only xAI / Grok keys).
    pub(crate) fn command(
        &self,
        args: Vec<String>,
        cwd: Option<PathBuf>,
        timeout: Duration,
    ) -> CliCommandSpec {
        let mut env_remove: Vec<String> = GROK_STRIPPED_ENV_VARS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        for name in &self.env_remove {
            if !env_remove.contains(name) {
                env_remove.push(name.clone());
            }
        }
        let mut scrub = |name: &str| {
            if !env_remove.iter().any(|n| n == name) {
                env_remove.push(name.to_owned());
            }
        };
        for key in unrelated_provider_auth_env_keys(GROK_ALLOWED_AUTH_ENV) {
            scrub(key);
        }
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if is_host_identity_env_key(&name)
                || is_mcp_auth_env_key(&name)
                || (is_provider_auth_env_key(&name)
                    && !GROK_ALLOWED_AUTH_ENV
                        .iter()
                        .any(|allowed| allowed.eq_ignore_ascii_case(&name)))
            {
                scrub(&name);
            }
        }
        CliCommandSpec {
            program: self.program.clone(),
            args,
            cwd,
            env_remove,
            env_remove_prefixes: GROK_STRIPPED_ENV_PREFIXES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            env_set: self.env_set.clone(),
            timeout,
        }
    }
}

/// The CLI's own home: a non-empty inherited `GROK_HOME`, else `~/.grok`.
fn cli_default_home() -> Option<PathBuf> {
    std::env::var_os(GROK_HOME_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::byos::user_home_dir().map(|home| home.join(".grok")))
}

/// A non-empty regular `auth.json` (no symlink) sits in `home`. Metadata only: no token is read.
fn auth_file_present(home: &Path) -> bool {
    std::fs::symlink_metadata(home.join("auth.json"))
        .is_ok_and(|meta| meta.file_type().is_file() && meta.len() > 0)
}

/// Whether the `grok` CLI Media Studio would run is installed and signed in.
///
/// `grok models` decides when it answers; a "not logged in" answer is checked once more while
/// the budget lasts, because an expired access token prints it and is then refreshed by that same
/// process (as the provider's own probe does). Without an answer (timeout, failure, unknown
/// output) the sign-in found on disk decides.
pub async fn probe(runner: &dyn ByosCliRunner, launch: &GrokCliLaunch) -> MediaCliAuthState {
    if runner.which(&launch.program).is_none() {
        return MediaCliAuthState::NotInstalled;
    }
    let deadline = Instant::now() + GROK_PROBE_TIMEOUT;
    let signed_in = match models_login_state(runner, launch, GROK_PROBE_TIMEOUT).await {
        Some(true) => true,
        Some(false) if launch.legacy_xai_signed_in => true,
        Some(false) => {
            let left = deadline.saturating_duration_since(Instant::now());
            launch.auth_on_disk
                && left >= GROK_RECHECK_MIN
                && models_login_state(runner, launch, left).await == Some(true)
        }
        None => launch.auth_on_disk || launch.legacy_xai_signed_in,
    };
    if signed_in {
        MediaCliAuthState::SignedIn
    } else {
        MediaCliAuthState::NotSignedIn
    }
}

/// Run `grok models` once: Some(login state) from a clean exit that states it, else None.
async fn models_login_state(
    runner: &dyn ByosCliRunner,
    launch: &GrokCliLaunch,
    timeout: Duration,
) -> Option<bool> {
    let mut spec = launch.command(vec!["models".to_owned()], None, timeout);
    spec.env_set
        .insert(GROK_DISABLE_AUTOUPDATER_ENV.to_owned(), "1".to_owned());
    let out = runner.run(spec).await.ok()?;
    if !out.success() {
        return None;
    }
    parse_grok_models_cli_output(&format!("{}\n{}", out.stdout, out.stderr)).authenticated
}

fn is_safe_grok_model_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 128
        && !slug.starts_with('-')
        && !slug.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Discover a valid model slug from `grok models` instead of hardcoding `-m auto` (which `grok`
/// 1.0.116+ rejects with `unknown model id`). Prefers `"auto"` only if the CLI explicitly lists
/// it, else the `(default)` model, else the first listed model. Returns `None` if `grok models`
/// fails or prints no models, in which case callers omit `-m` so `grok` uses its own default.
pub(crate) async fn resolve_model(
    runner: &dyn ByosCliRunner,
    launch: &GrokCliLaunch,
) -> Option<String> {
    let mut spec = launch.command(vec!["models".to_owned()], None, GROK_PROBE_TIMEOUT);
    spec.env_set
        .insert(GROK_DISABLE_AUTOUPDATER_ENV.to_owned(), "1".to_owned());
    let out = runner.run(spec).await.ok()?;
    if !out.success() {
        return None;
    }
    let parsed = parse_grok_models_cli_output(&format!("{}\n{}", out.stdout, out.stderr));
    let candidates: Vec<_> = parsed
        .models
        .into_iter()
        .filter(|m| is_safe_grok_model_slug(&m.slug))
        .collect();
    if let Some(auto) = candidates
        .iter()
        .find(|m| m.slug.eq_ignore_ascii_case("auto"))
    {
        return Some(auto.slug.clone());
    }
    if let Some(default) = candidates.iter().find(|m| m.is_default == Some(true)) {
        return Some(default.slug.clone());
    }
    candidates.into_iter().next().map(|m| m.slug)
}

/// Extract the most actionable error snippet from CLI stderr/stdout after secret redaction.
/// Prefers the last `Error:` / `Fatal:` line over leading `warning:` lines so truncation never
/// hides the actual failure reason behind warnings.
pub(crate) fn extract_primary_error_snippet(raw: &str, max_chars: usize) -> String {
    let safe = goat2_secret_redaction::redact_text(raw);
    let lines: Vec<&str> = safe
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let is_error_line = |line: &str| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("error:") || lower.starts_with("fatal:")
    };
    let is_warning_line = |line: &str| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("warning:") || lower.starts_with("warn:")
    };
    let chosen = lines
        .iter()
        .rev()
        .find(|line| is_error_line(line))
        .or_else(|| lines.iter().rev().find(|line| !is_warning_line(line)))
        .copied()
        .unwrap_or_else(|| safe.trim());
    chosen.chars().take(max_chars).collect()
}

#[cfg(test)]
#[path = "grok_launch_tests.rs"]
mod tests;
