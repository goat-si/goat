//! Launch and handshake: tool fallback hints, skill read roots, the agent launch, start and
//! handshake failures, replayed session updates and sign-in links.

use super::*;

/// Grok tool-search discovery hint, sent only to a flavor with [AcpFlavor::tool_search].
pub(super) const GOAT_ACP_SEARCH_TOOL_HINT: &str =
    "With tool search (Grok), `search_tool` finds `goat_describe` and `goat_call`.";

/// The standalone bridge call hint, sent when `$GOAT_ACP_MCP_CALL` is configured.
pub const GOAT_ACP_BRIDGE_CALL_HINT: &str = "Without GOAT tools, run `\"$GOAT_ACP_MCP_CALL\" acp-mcp-call <path> '<json>'`; in Windows PowerShell, `'{}' | & $env:GOAT_ACP_MCP_CALL acp-mcp-call <path> -` with non-ASCII as `\\uXXXX`.";

/// v1 `GOAT_ACP_TOOL_FALLBACK` (`packages/provider-core/src/server/orchestrationInstructions.ts:59-60`),
/// adapted for GOAT 2's native `goat2-acp-mcp-bridge` CLI (`$GOAT_ACP_MCP_CALL`): what a Grok
/// session with the bridge gets. v1 sent it to every ACP agent; GOAT 2 sends the `search_tool`
/// sentence only to agents with tool search.
pub const GOAT_ACP_TOOL_FALLBACK: &str = "With tool search (Grok), `search_tool` finds `goat_describe` and `goat_call`. Without GOAT tools, run `\"$GOAT_ACP_MCP_CALL\" acp-mcp-call <path> '<json>'`; in Windows PowerShell, `'{}' | & $env:GOAT_ACP_MCP_CALL acp-mcp-call <path> -` with non-ASCII as `\\uXXXX`.";

pub(super) fn references_goat_orchestration(text: &str) -> bool {
    text.contains("## GOAT orchestration") || text.contains("goat_describe")
}

/// The tool hint for one session: [GOAT_ACP_SEARCH_TOOL_HINT] when the agent has tool search,
/// [GOAT_ACP_BRIDGE_CALL_HINT] when `$GOAT_ACP_MCP_CALL` is configured, both joined (equal to
/// [GOAT_ACP_TOOL_FALLBACK]) when both hold, and None when neither does.
pub(super) fn acp_tool_hint(has_tool_search: bool, has_bridge_call: bool) -> Option<String> {
    match (has_tool_search, has_bridge_call) {
        (true, true) => Some(format!(
            "{GOAT_ACP_SEARCH_TOOL_HINT} {GOAT_ACP_BRIDGE_CALL_HINT}"
        )),
        (true, false) => Some(GOAT_ACP_SEARCH_TOOL_HINT.to_owned()),
        (false, true) => Some(GOAT_ACP_BRIDGE_CALL_HINT.to_owned()),
        (false, false) => None,
    }
}

/// True when the agent's shell/tool runtime inherits `$GOAT_ACP_MCP_CALL` from the spawned ACP
/// bridge child environment. Aside executes tools inside Aside's own background daemon / browser
/// process rather than as children of `aside-acp`, so `$GOAT_ACP_MCP_CALL` is unreachable there.
pub(super) fn driver_inherits_bridge_call_env(driver: &str) -> bool {
    driver != "aside"
}

/// [with_acp_tool_fallback] gated by whether `driver` inherits `$GOAT_ACP_MCP_CALL`.
pub(super) fn with_acp_tool_fallback_for_driver(
    driver: &str,
    append: Option<String>,
    preamble: Option<String>,
    has_mcp: bool,
    has_tool_search: bool,
    has_bridge_call: bool,
) -> (Option<String>, Option<String>) {
    with_acp_tool_fallback(
        append,
        preamble,
        has_mcp,
        has_tool_search,
        has_bridge_call && driver_inherits_bridge_call_env(driver),
    )
}

/// Append [acp_tool_hint] to ACP instructions when GOAT MCP is active and the session carries
/// GOAT orchestration instructions. Each sentence is deduplicated on its own: instructions that
/// already name `search_tool` skip the search hint, ones that name `acp-mcp-call` skip the
/// bridge hint.
pub(super) fn with_acp_tool_fallback(
    append: Option<String>,
    preamble: Option<String>,
    has_mcp: bool,
    has_tool_search: bool,
    has_bridge_call: bool,
) -> (Option<String>, Option<String>) {
    if !has_mcp {
        return (append, preamble);
    }
    let mentions = |needle: &str| {
        append.as_deref().is_some_and(|t| t.contains(needle))
            || preamble.as_deref().is_some_and(|t| t.contains(needle))
    };
    let Some(hint) = acp_tool_hint(
        has_tool_search && !mentions("search_tool"),
        has_bridge_call && !mentions("acp-mcp-call"),
    ) else {
        return (append, preamble);
    };
    if let Some(text) = append {
        if references_goat_orchestration(&text) {
            return (Some(format!("{text}\n\n{hint}")), preamble);
        }
        return (Some(text), preamble);
    }
    if let Some(text) = preamble {
        if references_goat_orchestration(&text) {
            return (None, Some(format!("{text}\n\n{hint}")));
        }
        return (None, Some(text));
    }
    (None, None)
}

/// Collect deduplicated, existing read-only skill directories from `SessionSkills` for ACP
/// client filesystem reads (`fs/read_text_file`).
///
/// Includes `skills.skill_dirs` in order, plus parent directories of materialized built-in skill
/// files (`screen_code_skill_path`, `browser_skill_path`, `computer_use_skill_path`) when not
/// already covered by an earlier root.
pub(super) fn collect_skill_read_roots(skills: &goat2_engine_api::SessionSkills) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut canonical_roots: Vec<PathBuf> = Vec::new();
    let mut push_dir = |dir: &std::path::Path, skip_if_covered: bool| {
        if dir.as_os_str().is_empty() || !dir.is_dir() {
            return;
        }
        let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let duplicate = if skip_if_covered {
            canonical_roots
                .iter()
                .any(|existing| canonical == *existing || canonical.starts_with(existing))
        } else {
            canonical_roots.contains(&canonical)
        };
        if !duplicate {
            roots.push(dir.to_path_buf());
            canonical_roots.push(canonical);
        }
    };
    for dir in &skills.skill_dirs {
        push_dir(dir, false);
    }
    for path in [
        skills.screen_code_skill_path.as_deref(),
        skills.browser_skill_path.as_deref(),
        skills.computer_use_skill_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(parent) = path.parent() {
            push_dir(parent, true);
        }
    }
    roots
}

/// Merge per-session readable attachment files with immutable read-only skill roots for
/// `fs/read_text_file`.
pub(super) fn readable_roots_for_client_read(
    attachments: &[PathBuf],
    skill_read_roots: &[PathBuf],
) -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(attachments.len() + skill_read_roots.len());
    roots.extend(attachments.iter().cloned());
    // Looked at for each read: the agent may write in its thread folder and put a link there.
    let own = |root: &&PathBuf| !goat2_engine_api::output_cap::is_linked_spill_dir(root);
    roots.extend(skill_read_roots.iter().filter(own).cloned());
    roots
}

/// Merge the flavor's command with the host's `SessionSpec.launch` overrides.
/// Gemini CLI's switch that trusts the workspace for one run (docs/cli/trusted-folders.md).
pub(crate) const GEMINI_TRUST_WORKSPACE_ENV: &str = "GEMINI_CLI_TRUST_WORKSPACE";

/// Merge the flavor's command with the host's `SessionSpec.launch` overrides.
pub(crate) fn launch_for(
    flavor: &dyn AcpFlavor,
    spec: &SessionSpec,
) -> Result<Launch, EngineError> {
    let mut command = flavor.launch(spec)?;
    for (name, value) in spec.skills.safe_env() {
        command.env.retain(|(n, _)| n != &name);
        command.env.push((name, value));
    }
    if let Some(over) = spec.launch() {
        if let Some(binary) = &over.binary {
            command.program = binary.clone();
        }
        if !over.args.is_empty() {
            command.args = over.args.clone();
        }
        for (name, value) in &over.env {
            command.env.retain(|(n, _)| n != name);
            command.env.push((name.clone(), value.clone()));
        }
    }
    flavor.finish_launch_for(spec, &mut command)?;
    // PERF-P0-09: Gemini CLI ignores an untrusted workspace's `.gemini/settings.json` (its MCP
    // servers included) unless this variable trusts it. GOAT never passes it on from the host's
    // own environment; only a provider instance that sets it in its launch environment keeps it.
    if !command
        .env
        .iter()
        .any(|(name, _)| name == GEMINI_TRUST_WORKSPACE_ENV)
    {
        command
            .env_remove
            .push(GEMINI_TRUST_WORKSPACE_ENV.to_owned());
    }
    let mut launch = Launch::new(command.program).without_host_identity();
    launch.args = command.args.into_iter().map(Into::into).collect();
    launch.cwd = Some(PathBuf::from(&spec.engine.cwd));
    launch.remove_env(command.env_remove);
    launch.env_set = command
        .env
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    Ok(launch)
}

#[cfg(test)]
pub(super) fn handshake_error(
    step: &str,
    error: agent_client_protocol::Error,
    stderr: &str,
    extra_secrets: &[String],
) -> EngineError {
    handshake_error_with_exit(step, error, stderr, None, extra_secrets)
}

/// T3Code #48917: when the child process exits before `step` (`initialize`, `authenticate`,
/// `session setup`) completes, surface the process exit status explicitly alongside the last
/// stderr lines instead of a generic transport EOF/interrupt error.
pub(super) fn handshake_error_with_exit(
    step: &str,
    error: agent_client_protocol::Error,
    stderr: &str,
    exit_status: Option<&str>,
    extra_secrets: &[String],
) -> EngineError {
    let tail: String = stderr
        .lines()
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    let head = match exit_status.map(str::trim).filter(|s| !s.is_empty()) {
        Some(status) => format!("{step}: agent exited before {step} completed ({status}): {error}"),
        None => format!("{step}: {error}"),
    };
    let raw = if tail.is_empty() {
        head
    } else {
        format!("{head}\n{tail}")
    };
    EngineError::StartFailed(crate::stderr::redact_extra_secrets(&raw, extra_secrets))
}

/// P0-01.8: a start whose instructions the send gate refused; nothing with them was written.
pub(super) fn refused() -> EngineError {
    EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into())
}

pub(super) fn is_refusal(error: &EngineError) -> bool {
    matches!(error, EngineError::NotAllowed(reason) if is_send_refused(reason))
}

/// A failed start, with the initialize result when the agent got that far.
pub(crate) struct StartFailure {
    pub error: EngineError,
    /// The executable selected for this attempt, if any, for the probe's binary path.
    pub(crate) program: Option<PathBuf>,
    pub init: Option<InitializeInfo>,
    /// What the agent emitted before failing (sign-in URLs); None when it never started.
    pub events: Option<mpsc::UnboundedReceiver<EngineEvent>>,
    /// True when the failure was a transient transport/process/stale-lock error eligible for a
    /// bounded retry on flavors that opt in (e.g. Antigravity). Never true for auth-required,
    /// invalid configuration, unsupported protocol, or version refusals.
    pub retryable: bool,
    /// A spawn failure or a confirmed, silent exit before any ACP exchange. This
    /// is deliberately narrower than the flavor's same-program retry policy.
    pub(super) try_next_program: bool,
}

impl StartFailure {
    pub(super) fn new(
        error: EngineError,
        init: Option<InitializeInfo>,
        events: mpsc::UnboundedReceiver<EngineEvent>,
    ) -> Self {
        Self {
            error,
            program: None,
            init,
            events: Some(events),
            retryable: false,
            try_next_program: false,
        }
    }

    pub(super) fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }
}

impl From<EngineError> for StartFailure {
    fn from(error: EngineError) -> Self {
        Self {
            error,
            program: None,
            init: None,
            events: None,
            retryable: false,
            try_next_program: false,
        }
    }
}

impl HandshakeFailure {
    pub(super) fn permanent(error: EngineError) -> Self {
        Self {
            error,
            retryable: false,
        }
    }

    pub(super) fn transient(error: EngineError) -> Self {
        Self {
            error,
            retryable: true,
        }
    }
}

impl From<EngineError> for HandshakeFailure {
    fn from(error: EngineError) -> Self {
        Self::permanent(error)
    }
}

/// True when a `session/update` notification explicitly marks itself as historical replay
/// (`_meta.isReplay: true`, `update._meta.isReplay: true`, or `update.isReplay: true`).
pub(super) fn session_update_is_replay(params: &Value) -> bool {
    let is_true = |v: Option<&Value>| v == Some(&Value::Bool(true));
    if is_true(params.get("_meta").and_then(|m| m.get("isReplay"))) {
        return true;
    }
    if let Some(update) = params.get("update")
        && (is_true(update.get("isReplay"))
            || is_true(update.get("_meta").and_then(|m| m.get("isReplay"))))
    {
        return true;
    }
    false
}

/// Startup metadata updates that legitimately arrive before the first `session/prompt` turn
/// or while `session/load` is in flight. Everything else before the first turn or while
/// `session/load` is in flight is historical replay and must be dropped.
pub(super) fn is_startup_metadata_update(params: &Value) -> bool {
    matches!(
        params
            .get("update")
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(Value::as_str),
        Some(
            "current_mode_update"
                | "config_option_update"
                | "available_commands_update"
                | "usage_update"
                | "session_info_update"
        )
    )
}

/// True when a `session/update` notification must be suppressed: always for explicit replay
/// frames, and for non-metadata updates while `session/load` is in flight or before the first
/// live turn starts.
pub(super) fn should_drop_session_update(params: &Value, pre_turn: bool) -> bool {
    session_update_is_replay(params) || (pre_turn && !is_startup_metadata_update(params))
}

pub(super) struct LoadingSessionGuard<'a> {
    flag: &'a AtomicBool,
}

impl<'a> LoadingSessionGuard<'a> {
    pub(super) fn enter(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self { flag }
    }
}

impl Drop for LoadingSessionGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

/// True when a `session/resume` or `session/load` error indicates the persisted session id is
/// stale or missing (e.g. after a hard process kill or account re-login), so opening a fresh
/// session can recover cleanly instead of trapping the thread. Requires session-specific wording
/// so missing models, files, or credentials are never misclassified as a stale session.
pub(super) fn is_stale_session_error(error: &agent_client_protocol::Error) -> bool {
    if is_auth_required(error) || error.code == agent_client_protocol::ErrorCode::METHOD_NOT_FOUND {
        return false;
    }
    let msg = error.message.to_ascii_lowercase();
    msg.contains("session not found")
        || msg.contains("no such session")
        || msg.contains("unknown session")
        || msg.contains("invalid session")
        || msg.contains("session expired")
        || msg.contains("session does not exist")
        || (msg.contains("session")
            && (msg.contains("not found") || msg.contains("does not exist")))
}

/// How a probe's start failure names an agent that wants a sign-in.
pub(crate) const AUTH_REQUIRED_PREFIX: &str = "authentication required";

/// The sign-in links a failed start sent (session-scoped `AuthRequired` with a URL), in order.
/// Link-less sign-in notices are left out: the host would let one replace the link.
pub(super) fn signin_links(
    events: Option<mpsc::UnboundedReceiver<EngineEvent>>,
) -> Vec<EngineEvent> {
    let Some(mut events) = events else {
        return Vec::new();
    };
    let mut links = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let EngineEvent::AuthRequired {
            url: Some(url),
            message,
            ..
        } = event
        {
            // The agent that asked is gone, so there is nothing to answer.
            links.push(EngineEvent::AuthRequired {
                turn_id: None,
                url: Some(url),
                message,
                key: None,
            });
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aside_suppresses_unreachable_bridge_call_hint_while_other_drivers_keep_it() {
        let orchestration = "## GOAT orchestration\n\nFind GOAT paths with `goat_describe`.";

        // Aside daemon does not inherit aside-acp child env vars: omit `$GOAT_ACP_MCP_CALL` hint
        // on both append_system_prompt and first_message_preamble paths.
        assert!(!driver_inherits_bridge_call_env("aside"));
        let (aside_append, aside_preamble) = with_acp_tool_fallback_for_driver(
            "aside",
            Some(orchestration.into()),
            None,
            true,
            false,
            true,
        );
        assert_eq!(aside_append.as_deref(), Some(orchestration));
        assert!(aside_preamble.is_none());

        let (aside_append2, aside_preamble2) = with_acp_tool_fallback_for_driver(
            "aside",
            None,
            Some(orchestration.into()),
            true,
            false,
            true,
        );
        assert!(aside_append2.is_none());
        assert_eq!(aside_preamble2.as_deref(), Some(orchestration));

        // Other ACP drivers inherit the child environment and retain the bridge call hint.
        for driver in ["grok", "antigravity", "fx", "acpRegistry"] {
            assert!(driver_inherits_bridge_call_env(driver), "{driver}");
            let (append, _) = with_acp_tool_fallback_for_driver(
                driver,
                Some(orchestration.into()),
                None,
                true,
                driver == "grok",
                true,
            );
            let text = append.expect("append");
            assert!(
                text.contains(GOAT_ACP_BRIDGE_CALL_HINT),
                "{driver} must keep bridge call hint: {text}"
            );
        }
    }
}
