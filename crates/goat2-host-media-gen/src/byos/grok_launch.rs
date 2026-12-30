//! Pin probes and generation to the default provider's signed-in Grok slot,
//! including legacy subscriptions and Private Inference settings. Otherwise use the CLI's own login.
//! Probe with `grok models` because the CLI treats `whoami` as a prompt and starts a turn.
//! Never read token contents or log account emails during the probe.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::{
    MediaCliAuthState, MediaKind, MediaModelCapability, MediaOperation, MediaRouteKind,
};
use goat2_engine_acp::agents::grok_slots::{
    GROK_AUTH_PATH_ENV, GROK_HOME_ENV, GROK_PRIVATE_ENDPOINT_ENV, GROK_PRIVATE_INFERENCE_ENV,
    GrokAuthSlot, GrokSlotStore, SCRUBBED_ENV_NAMES, persisted_slot_config, scrub_and_pin_env_map,
};
use goat2_engine_acp::probe::grok::parse_grok_models_cli_output;
use goat2_engine_api::process::{
    is_host_identity_env_key, is_mcp_auth_env_key, is_provider_auth_env_key,
    unrelated_provider_auth_env_keys,
};
use serde_json::{Map, Value};

use crate::byos::grok_cli::{GROK_STRIPPED_ENV_PREFIXES, GROK_STRIPPED_ENV_VARS};
use crate::byos::{ByosCliRunner, CliCommandSpec, contains_http_status_code};
use crate::error::MediaGenError;
use crate::inputs::read_confined_file_under_root;
use crate::providers::ProviderMediaOutput;

pub const GROK_MEDIA_INSTANCE_ID: &str = "grok";
/// Whole budget for the `grok models` probe, a recheck included (inside the 2.4s probe budget).
const GROK_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const GROK_RECHECK_MIN: Duration = Duration::from_millis(250);
const GROK_DISABLE_AUTOUPDATER_ENV: &str = "GROK_DISABLE_AUTOUPDATER";
const GROK_SANDBOX_FLAGS: &[&str] = &[
    "--sandbox",
    "enabled",
    "--permission-mode",
    "acceptEdits",
    "--disable-web-search",
    "--no-subagents",
    "--no-memory",
    "--no-plan",
    "--max-turns",
    "4",
    "--deny",
    "Shell(*)",
    "--disallowed-tools",
    "Shell,Execute,Delete,Task",
    "--output-format",
    "stream-json",
    "-p",
];
/// The provider credentials a `grok` child may inherit (as the Grok provider's own launch).
const GROK_ALLOWED_AUTH_ENV: &[&str] = &["XAI_API_KEY", "GROK_API_KEY"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GrokMediaKind {
    Image,
    Video,
}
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
    /// Without a signed-in slot, `cli_home` overrides the CLI's default home.
    pub fn resolve(data_dir: &Path, cli_home: Option<&Path>) -> Self {
        let config = persisted_slot_config(data_dir, GROK_MEDIA_INSTANCE_ID).unwrap_or_default();
        let store = GrokSlotStore::under_data_dir(data_dir);
        let status = store.slot_status(config.active_slot, GROK_MEDIA_INSTANCE_ID);
        // Require a private slot home and reject symlinks at auth.json.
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

    /// Prefer the pinned home, then inherited `GROK_HOME`, then `~/.grok`.
    pub(crate) fn effective_grok_home(&self) -> Option<PathBuf> {
        self.grok_home.clone().or_else(cli_default_home)
    }

    /// Grok may save media under the active home's `sessions` directory.
    pub(crate) fn sessions_dir(&self) -> Option<PathBuf> {
        self.effective_grok_home().map(|home| home.join("sessions"))
    }

    /// Strip proxy overrides, host identity, MCP credentials and other providers' keys.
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

    /// Build a sandboxed `grok -p` command for non-interactive media generation inside `workdir`.
    pub(crate) async fn sandboxed_prompt_command(
        &self,
        runner: &dyn ByosCliRunner,
        workdir: &Path,
        prompt: String,
        timeout: Duration,
    ) -> CliCommandSpec {
        let mut args = vec!["--cwd".to_owned(), workdir.display().to_string()];
        if let Some(model) = resolve_model(runner, self).await {
            args.extend(["-m".to_owned(), model]);
        }
        args.extend(GROK_SANDBOX_FLAGS.iter().map(|s| (*s).to_owned()));
        args.push(prompt);
        self.command(args, Some(workdir.to_path_buf()), timeout)
    }

    pub(crate) fn read_reported_media(
        &self,
        workdir: &Path,
        reported_path: &str,
        max_bytes: usize,
        sniff: fn(&[u8]) -> Option<&'static str>,
    ) -> Option<(Vec<u8>, &'static str)> {
        read_reported_media_under_root(workdir, reported_path, max_bytes, sniff).or_else(|| {
            self.sessions_dir().as_deref().and_then(|root| {
                read_reported_media_under_root(root, reported_path, max_bytes, sniff)
            })
        })
    }
}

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

/// A negative probe may refresh an expired token. Recheck once within budget
/// if credentials exist. Honor legacy xAI sign-in and use disk state on inconclusive probes.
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

/// Use `auto` only if listed, then prefer the marked default or first model.
/// Omit `-m` if discovery fails so Grok chooses its default.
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

/// Prefer the last redacted error so leading warnings cannot crowd it out.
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

/// Walk NDJSON events from `grok --output-format stream-json`, extracting top-level `error` /
/// `result` errors and dispatching each event and `tool_call` payload to caller callbacks.
pub(crate) fn visit_grok_stream_events(
    stdout: &str,
    mut on_event: impl FnMut(&Value),
    mut on_tool_call: impl FnMut(&Map<String, Value>),
) -> (Option<String>, bool) {
    let mut result_error = None;
    let mut saw_json_events = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        saw_json_events = true;
        on_event(&val);
        match val.get("type").and_then(Value::as_str) {
            Some("error") => {
                if let Some(msg) = val
                    .get("error")
                    .and_then(|e| {
                        e.as_str()
                            .or_else(|| e.get("message").and_then(Value::as_str))
                    })
                    .or_else(|| val.get("message").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    result_error = Some(msg.to_owned());
                }
            }
            Some("result") => {
                if val.get("is_error").and_then(Value::as_bool) == Some(true)
                    && let Some(msg) = val
                        .get("result")
                        .or_else(|| val.get("error"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    result_error = Some(msg.to_owned());
                }
            }
            Some("tool_call") => {
                if let Some(tc) = val.get("tool_call").and_then(Value::as_object) {
                    on_tool_call(tc);
                }
            }
            _ => {}
        }
    }
    (result_error, saw_json_events)
}

/// Probe a tool result object and its common nested containers (`success`, `output`, `result`,
/// `video`, and `<container>.video`).
pub(crate) fn find_in_result_containers<T>(
    result: &Map<String, Value>,
    f: impl Fn(&Map<String, Value>) -> Option<T>,
) -> Option<T> {
    if let Some(v) = f(result) {
        return Some(v);
    }
    for container in ["success", "output", "result", "video"] {
        if let Some(obj) = result.get(container).and_then(Value::as_object) {
            if let Some(v) = f(obj) {
                return Some(v);
            }
            if let Some(video_obj) = obj.get("video").and_then(Value::as_object)
                && let Some(v) = f(video_obj)
            {
                return Some(v);
            }
        }
    }
    None
}

pub(crate) fn extract_str_from_result(
    result: &Map<String, Value>,
    keys: &[&str],
) -> Option<String> {
    find_in_result_containers(result, |obj| {
        keys.iter().find_map(|key| {
            obj.get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
    })
}

pub(crate) fn extract_error_from_result(result: &Map<String, Value>) -> Option<String> {
    let err = result.get("error")?;
    if let Some(s) = err.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_owned());
    }
    if let Some(obj) = err.as_object()
        && let Some(msg) = obj
            .get("message")
            .or_else(|| obj.get("error"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(msg.to_owned());
    }
    if let Some(arr) = err.as_array() {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(text) = item
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .or_else(|| item.get("text").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                parts.push(text.to_owned());
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(" "));
        }
    }
    None
}

pub(crate) fn is_safe_output_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 255
        && seg != "."
        && seg != ".."
        && !seg.starts_with('.')
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.bytes().any(|b| b == 0 || b < 0x20)
}

pub(crate) fn is_non_symlink_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.file_type().is_dir() && !meta.file_type().is_symlink())
}

pub(crate) fn rel_posix(workdir: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(workdir).ok()?;
    let joined = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/");
    (!joined.is_empty()).then_some(joined)
}

pub(crate) fn read_reported_media_under_root(
    root: &Path,
    reported_path: &str,
    max_bytes: usize,
    sniff: fn(&[u8]) -> Option<&'static str>,
) -> Option<(Vec<u8>, &'static str)> {
    if !is_non_symlink_dir(root) {
        return None;
    }
    let candidate = Path::new(reported_path);
    let rel = if candidate.is_absolute() {
        let canon_root = std::fs::canonicalize(root).ok()?;
        candidate
            .strip_prefix(root)
            .or_else(|_| candidate.strip_prefix(&canon_root))
            .ok()?
    } else {
        candidate
    };
    let mut segments = Vec::new();
    for comp in rel.components() {
        match comp {
            std::path::Component::Normal(seg) => {
                let s = seg.to_str()?;
                if !is_safe_output_segment(s) {
                    return None;
                }
                segments.push(s.to_owned());
            }
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    if segments.is_empty() {
        return None;
    }
    let bytes = read_confined_file_under_root(root, &segments, max_bytes).ok()?;
    let mime = sniff(&bytes)?;
    Some((bytes, mime))
}

/// Classify errors strictly from structured error channels (`tool_error`, `result_error`,
/// `stderr`, or plain non-JSON `stdout`), avoiding false positives on `stream-json` metadata or
/// echoed user prompts.
pub(crate) fn classify_grok_media_error(
    kind: GrokMediaKind,
    stderr: &str,
    stdout: &str,
    tool_error: Option<&str>,
    result_error: Option<&str>,
    saw_json_events: bool,
) -> MediaGenError {
    let (noun, tool_name) = match kind {
        GrokMediaKind::Image => ("image", "GenerateImage"),
        GrokMediaKind::Video => ("video", "GenerateVideo"),
    };
    let plain_stdout = if saw_json_events { "" } else { stdout };
    let combined = format!(
        "{}\n{}\n{}\n{}",
        tool_error.unwrap_or_default(),
        result_error.unwrap_or_default(),
        stderr,
        plain_stdout
    );
    let lower = combined.to_ascii_lowercase();
    if lower.contains("not logged in")
        || lower.contains("unauthorized")
        || lower.contains("login required")
        || lower.contains("authentication")
        || lower.contains("unauthenticated")
    {
        return MediaGenError::AuthMissing(
            "Grok CLI is not signed in. Run `grok login` and try again.".into(),
        );
    }
    if contains_http_status_code(&lower, "429")
        || lower.contains("too many requests")
        || lower.contains("out of usage")
        || lower.contains("usage limit")
        || lower.contains("increase your limit")
        || lower.contains("quota")
        || lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("resource_exhausted")
    {
        return MediaGenError::QuotaExceeded(
            "Grok CLI quota or usage limit was exceeded. Check `grok usage`, try again later, or choose another provider."
                .into(),
        );
    }
    let safety_blocked = lower.contains("safety")
        || lower.contains("moderation")
        || match kind {
            GrokMediaKind::Image => lower.contains("content_policy"),
            GrokMediaKind::Video => lower.contains("content policy"),
        };
    if safety_blocked {
        return MediaGenError::SafetyBlocked(format!(
            "Grok CLI declined the {noun} request under content policy."
        ));
    }
    if kind == GrokMediaKind::Video {
        if lower.contains("not available for this account")
            || lower.contains("access required")
            || lower.contains("disabled in private inference")
            || lower.contains("this grok build cannot make them")
        {
            return MediaGenError::UnsupportedCapability(
                "Grok CLI video generation is not enabled for this Grok account or build. Check your Grok subscription or choose another provider."
                    .into(),
            );
        }
        if contains_http_status_code(&lower, "504") || lower.contains("timed out") {
            return MediaGenError::Timeout(
                "Grok CLI video generation timed out upstream. Check `grok usage` before retrying."
                    .into(),
            );
        }
    }
    if let Some(err) = tool_error.map(str::trim).filter(|s| !s.is_empty()) {
        let safe = goat2_secret_redaction::redact_text(err);
        let snippet: String = safe.chars().take(200).collect();
        return MediaGenError::Provider(format!(
            "Grok CLI upstream {tool_name} tool returned an error ({snippet}). Check `grok usage` / subscription availability or try another provider."
        ));
    }
    if let Some(err) = result_error.map(str::trim).filter(|s| !s.is_empty()) {
        let safe = goat2_secret_redaction::redact_text(err);
        let snippet: String = safe.chars().take(240).collect();
        return MediaGenError::Provider(format!("Grok CLI {noun} generation failed: {snippet}"));
    }
    let default_msg = match kind {
        GrokMediaKind::Image => "Grok CLI completed without producing a generated image file.",
        GrokMediaKind::Video => "Grok CLI completed without producing a generated video file.",
    };
    let raw = if !stderr.trim().is_empty() {
        stderr.trim()
    } else if !plain_stdout.trim().is_empty() {
        plain_stdout.trim()
    } else {
        default_msg
    };
    let snippet = extract_primary_error_snippet(raw, 200);
    MediaGenError::Provider(format!("Grok CLI {noun} generation failed: {snippet}"))
}

pub(crate) fn media_output(
    bytes: Vec<u8>,
    mime: &str,
    duration_ms: Option<u32>,
) -> ProviderMediaOutput {
    ProviderMediaOutput {
        bytes,
        mime_hint: mime.to_owned(),
        revised_prompt: None,
        duration_ms,
        has_audio: None,
    }
}

pub(crate) fn base_capability(
    model_id: &str,
    display_name: &str,
    kind: MediaKind,
    operations: Vec<MediaOperation>,
    configured: bool,
    max_reference_images: u8,
    aspect_ratios: &[&str],
) -> MediaModelCapability {
    MediaModelCapability {
        output_formats: Vec::new(),
        qualities: Vec::new(),
        output_sizes: Vec::new(),
        output_sizes_approximate: false,
        provider: crate::byos::grok_cli::GROK_CLI_PROVIDER.to_owned(),
        model_id: model_id.to_owned(),
        display_name: display_name.to_owned(),
        kind,
        operations,
        configured,
        route_kind: Some(MediaRouteKind::ByosCli),
        route_detail: Some("grok CLI".to_owned()),
        required_secret_name: None,
        max_reference_images,
        supports_transparent_background: false,
        supports_mask: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        supports_audio: false,
        supports_video_edit: false,
        supports_video_extend: false,
        aspect_ratios: aspect_ratios.iter().map(|s| (*s).to_owned()).collect(),
        resolutions: Vec::new(),
        durations_seconds: Vec::new(),
        r2v_max_resolution: None,
    }
}

#[cfg(test)]
#[path = "grok_launch_tests.rs"]
mod tests;
