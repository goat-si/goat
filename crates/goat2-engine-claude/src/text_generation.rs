//! One-shot structured text generation through `claude -p` (v1 `ClaudeTextGeneration.ts`
//! `runClaudeJson` at `916b5ccc1b2`): the prompt on stdin, the answer's strict JSON Schema in
//! `--json-schema`, `--output-format json`, `--tools ""`, `--disable-slash-commands`,
//! `--permission-mode dontAsk`, `--no-session-persistence` (with legacy retry if the CLI rejects
//! the flag), `--strict-mcp-config` (unless `managed-mcp.json` exists), and private `--settings`
//! with `disableAllHooks: true`, running in an empty private working directory.
//!
//! Error messages follow `EngineFactory::generate_text` rules: fixed text only, never quoting
//! the prompt, model output, stderr, credentials, `cwd`, or home paths.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_engine_api::vault_fence::HostFolder;
use goat2_engine_api::{EngineError, ProviderTarget, TextGenerationRequest};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::engine::{ClaudeEngineOptions, instance_launch};
use crate::launch::LaunchOptions;
use crate::process::{ChildProcess, Launch};

/// v1 reads at most 8 MiB of stdout (`ClaudeTextGeneration.ts:258`).
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
/// v1 `NO_SESSION_PERSISTENCE` (`ClaudeTextGeneration.ts:105-107`).
const NO_SESSION_PERSISTENCE: &str = "--no-session-persistence";
const NO_SESSION_PERSISTENCE_REJECTED: &str = "error: unknown option '--no-session-persistence'";

/// Private temp folder holding `settings.json` and an empty `work/` cwd; removed on drop.
struct Scratch(HostFolder);

impl Scratch {
    fn create() -> std::io::Result<Self> {
        let dir = HostFolder::new("goat2-claude-text-")?;
        let work = dir.path().join("work");
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&work)?;
        Ok(Self(dir))
    }

    fn work_dir(&self) -> PathBuf {
        self.0.path().join("work")
    }

    fn write_private_settings(&self, contents: &[u8]) -> std::io::Result<PathBuf> {
        let path = self.0.path().join("settings.json");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        let mut file = opts.open(&path)?;
        file.write_all(contents)?;
        file.flush()?;
        Ok(path)
    }
}

/// v1 `hasClaudeManagedMcpConfig` (`provider/Drivers/ClaudeHome.ts:91-101`).
pub(crate) fn has_managed_mcp_config() -> bool {
    let path = if cfg!(target_os = "macos") {
        Path::new("/Library/Application Support/ClaudeCode/managed-mcp.json")
    } else if cfg!(windows) {
        Path::new(r"C:\Program Files\ClaudeCode\managed-mcp.json")
    } else {
        Path::new("/etc/claude-code/managed-mcp.json")
    };
    path.exists()
}

/// Extract any `--settings` JSON object from the instance's launch arguments so provider routing
/// overrides survive while `disableAllHooks: true` is enforced on top.
fn launch_arg_settings(args: &[String], cwd: &Path) -> Result<Map<String, Value>, EngineError> {
    let mut merged = Map::new();
    let mut index = 0;
    while index < args.len() {
        let word = &args[index];
        index += 1;
        let raw = if let Some(value) = word.strip_prefix("--settings=") {
            Some(value)
        } else if word == "--settings" {
            let value = args.get(index).map(String::as_str);
            if value.is_some() {
                index += 1;
            }
            value
        } else {
            None
        };
        let Some(raw) = raw else {
            continue;
        };
        let trimmed = raw.trim();
        let parsed: Option<Value> = if trimmed.starts_with('{') {
            serde_json::from_str(trimmed).ok()
        } else if trimmed.is_empty() {
            None
        } else {
            let path = resolve_path(cwd, trimmed);
            crate::project_mcp::read_regular_file_capped(
                &path,
                crate::project_mcp::MAX_APPROVAL_FILE_BYTES,
            )
            .and_then(|text| serde_json::from_str(&text).ok())
        };
        match parsed {
            Some(Value::Object(map)) => merged.extend(map),
            _ => {
                return Err(EngineError::StartFailed(
                    "Claude could not read the --settings launch argument as a JSON object.".into(),
                ));
            }
        }
    }
    Ok(merged)
}

fn resolve_path(cwd: &Path, path: &str) -> PathBuf {
    crate::launch::parse::resolve_path(&cwd.to_string_lossy(), path)
}

/// Read at most [MAX_OUTPUT] bytes from stdout.
async fn read_all(stdout: Option<tokio::process::ChildStdout>) -> String {
    let Some(stdout) = stdout else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let _ = stdout.take(MAX_OUTPUT).read_to_end(&mut bytes).await;
    String::from_utf8_lossy(&bytes).into_owned()
}

/// v1 `hasClaudeToolAttempt` (`ClaudeTextGeneration.ts:120-162`): allows only Claude's built-in
/// non-executable `StructuredOutput` tool pair used to deliver `--json-schema` responses.
fn has_tool_attempt(messages: &[&Value]) -> bool {
    let mut structured_calls: HashSet<String> = HashSet::new();
    for message in messages {
        if message
            .get("permission_denials")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty())
        {
            return true;
        }
        let msg_type = message.get("type").and_then(Value::as_str).unwrap_or("");
        let subtype = message.get("subtype").and_then(Value::as_str).unwrap_or("");
        if matches!(msg_type, "tool_use" | "tool_result" | "permission_request")
            || matches!(subtype, "permission_denied" | "permission_denial")
        {
            return true;
        }
        let content_blocks = message
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .chain(
                message
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            );
        for block in content_blocks {
            let Some(block_type) = block.get("type").and_then(Value::as_str) else {
                continue;
            };
            if block_type == "tool_use" {
                let name = block.get("name").and_then(Value::as_str);
                let id = block.get("id").and_then(Value::as_str);
                if msg_type != "assistant"
                    || name != Some("StructuredOutput")
                    || id.is_none_or(|id| id.is_empty() || structured_calls.contains(id))
                {
                    return true;
                }
                if let Some(id) = id {
                    structured_calls.insert(id.to_owned());
                }
            } else if block_type == "tool_result" {
                let tool_use_id = block.get("tool_use_id").and_then(Value::as_str);
                let is_error = block.get("is_error").and_then(Value::as_bool);
                if msg_type != "user"
                    || is_error.is_some_and(|e| e)
                    || tool_use_id.is_none_or(|id| !structured_calls.remove(id))
                {
                    return true;
                }
            }
        }
    }
    !structured_calls.is_empty()
}

/// Parse Claude's `--output-format json` stdout into the structured output value.
fn parse_claude_output(stdout: &str) -> Result<Value, EngineError> {
    let parsed: Value = serde_json::from_str(stdout.trim()).map_err(|_| {
        EngineError::Transport("Claude CLI returned unexpected output format.".into())
    })?;
    let messages: Vec<&Value> = match &parsed {
        Value::Object(_) => vec![&parsed],
        Value::Array(items) => items.iter().filter(|v| v.is_object()).collect(),
        _ => {
            return Err(EngineError::Transport(
                "Claude CLI returned unexpected output format.".into(),
            ));
        }
    };
    if messages.is_empty() {
        return Err(EngineError::Transport(
            "Claude CLI returned unexpected output format.".into(),
        ));
    }
    if has_tool_attempt(&messages) {
        return Err(EngineError::Transport(
            "Claude attempted a tool or permission request during text generation.".into(),
        ));
    }
    let envelope = if parsed.is_object() {
        Some(&parsed)
    } else {
        messages
            .iter()
            .rev()
            .copied()
            .find(|m| m.get("type").and_then(Value::as_str) == Some("result"))
    };
    let Some(envelope) = envelope else {
        return Err(EngineError::Transport(
            "Claude returned invalid structured output.".into(),
        ));
    };
    if envelope.get("is_error").and_then(Value::as_bool) == Some(true)
        && !envelope
            .get("stop_reason")
            .and_then(Value::as_str)
            .is_some_and(goat2_engine_api::is_policy_refusal)
    {
        return Err(EngineError::Transport("Claude CLI command failed.".into()));
    }
    let stop_reason = envelope.get("stop_reason").and_then(Value::as_str);
    match envelope.get("structured_output") {
        Some(value) if !value.is_null() => Ok(value.clone()),
        _ if stop_reason.is_some_and(goat2_engine_api::is_policy_refusal) => {
            Err(EngineError::Refused {
                reason: goat2_engine_api::RefusalReason::Policy,
                message: goat2_engine_api::policy_refusal_message("Claude"),
            })
        }
        _ => Err(EngineError::Transport(
            "Claude returned invalid structured output.".into(),
        )),
    }
}

struct AttemptOutput {
    stdout: String,
    stderr: String,
    code: Option<i32>,
    success: bool,
}

/// Disallowed tools for one-shot structured text generation: blocks subagents and all MCP tools
/// (including built-in MCP tools excluded from `--strict-mcp-config` on newer Claude CLI releases)
/// while leaving Claude's internal `StructuredOutput` delivery intact.
const TEXT_GEN_DISALLOWED_TOOLS: &str = "Agent,Task,mcp__*";
const TEXT_GEN_DISABLE_BUILTIN_MCP_ENV: [(&str, &str); 3] = [
    ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
    ("CLAUDE_CODE_AUTO_CONNECT_IDE", "0"),
    ("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1"),
];

fn enforce_text_generation_settings(settings: &mut Map<String, Value>) {
    settings.insert("disableAllHooks".into(), json!(true));
    let mut permissions = match settings.remove("permissions") {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let mut deny = match permissions.remove("deny") {
        Some(Value::Array(rules)) => rules,
        _ => Vec::new(),
    };
    if !deny.iter().any(|v| v.as_str() == Some("mcp__*")) {
        deny.push(json!("mcp__*"));
    }
    permissions.insert("deny".into(), Value::Array(deny));
    settings.insert("permissions".into(), Value::Object(permissions));

    let mut env_obj = match settings.remove("env") {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    for (k, v) in TEXT_GEN_DISABLE_BUILTIN_MCP_ENV {
        env_obj.insert(k.to_string(), json!(v));
    }
    settings.insert("env".into(), Value::Object(env_obj));
}

/// The arguments of one `claude -p` text-generation attempt. [isolation_of_args] reads the same
/// list back, so what the Artifacts AI bridge is told is what the CLI is given.
fn attempt_args(
    settings_path: &Path,
    schema_json: &str,
    request: &TextGenerationRequest,
    no_session_persistence: bool,
    managed_mcp_config: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "-p".into(),
        "--output-format".into(),
        "json".into(),
        "--json-schema".into(),
        schema_json.into(),
    ];
    let model = request.model.trim();
    if !model.is_empty() {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = request
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty() && !e.eq_ignore_ascii_case("default"))
    {
        args.extend(["--effort".into(), effort.into()]);
    }
    args.extend([
        "--settings".into(),
        settings_path.as_os_str().to_owned(),
        "--tools".into(),
        "".into(),
        "--disable-slash-commands".into(),
        "--disallowedTools".into(),
        TEXT_GEN_DISALLOWED_TOOLS.into(),
    ]);
    if no_session_persistence {
        args.push(NO_SESSION_PERSISTENCE.into());
    }
    if !managed_mcp_config {
        args.extend([
            "--mcp-config".into(),
            crate::launch::EMPTY_MCP_CONFIG_JSON.into(),
            "--strict-mcp-config".into(),
        ]);
    }
    args.extend(["--permission-mode".into(), "dontAsk".into()]);
    args
}

/// Parse every tool pattern passed via `--disallowedTools` / `--disallowed-tools` (both space and
/// `=` forms, across repeated occurrences). Stops consuming if the next word is another `--` flag.
fn disallowed_tool_patterns(words: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < words.len() {
        let word = &words[idx];
        idx += 1;
        let raw = if let Some(val) = word
            .strip_prefix("--disallowedTools=")
            .or_else(|| word.strip_prefix("--disallowed-tools="))
        {
            Some(val)
        } else if word == "--disallowedTools" || word == "--disallowed-tools" {
            match words.get(idx) {
                Some(next) if !next.starts_with("--") => {
                    idx += 1;
                    Some(next.as_str())
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(raw) = raw {
            out.extend(
                raw.split([',', ' '])
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned),
            );
        }
    }
    out
}

/// Returns `true` only when `raw` parses as an explicit empty MCP config JSON object
/// (`{"mcpServers":{}}`) with no extra keys.
fn is_explicit_empty_mcp_config(raw: &str) -> bool {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(raw.trim()) else {
        return false;
    };
    root.len() == 1
        && root
            .get("mcpServers")
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
}

/// Returns `true` if any `--mcp-config` argument is missing a value, points to a file, contains
/// malformed JSON, or declares any server/extra key (fail-closed). Explicit empty
/// `--mcp-config '{"mcpServers":{}}'` arguments are permitted.
fn has_non_empty_mcp_config(words: &[String]) -> bool {
    let mut idx = 0;
    while idx < words.len() {
        let word = &words[idx];
        idx += 1;
        if let Some(val) = word.strip_prefix("--mcp-config=") {
            if !is_explicit_empty_mcp_config(val) {
                return true;
            }
            while let Some(next) = words.get(idx) {
                if next.starts_with('-') {
                    break;
                }
                idx += 1;
                if !is_explicit_empty_mcp_config(next) {
                    return true;
                }
            }
        } else if word == "--mcp-config" {
            let mut saw_value = false;
            while let Some(next) = words.get(idx) {
                if next.starts_with('-') {
                    break;
                }
                idx += 1;
                saw_value = true;
                if !is_explicit_empty_mcp_config(next) {
                    return true;
                }
            }
            if !saw_value {
                return true;
            }
        }
    }
    false
}

/// What a text-generation launch with `args` can reach (GOAT Artifacts P3). Tools come from the
/// `--tools` value (comma or space separated; an empty value is none, a missing flag is Claude's
/// full default set); MCP servers load unless `--strict-mcp-config` is present with either no
/// `--mcp-config` or only explicit empty `--mcp-config '{"mcpServers":{}}'` AND `--disallowedTools`
/// blocks `mcp__*` (closing built-in MCP tools excluded from `--strict-mcp-config` on newer CLI
/// releases); files and commands are reachable only through tools. Hooks are off because [run]
/// always writes `disableAllHooks: true` into the private settings it passes, and the working
/// directory is [Scratch]'s new empty `work/` folder.
pub(crate) fn isolation_of_args(args: &[OsString]) -> goat2_engine_api::TextCompletionIsolation {
    let words: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let tools: Vec<String> = match words.iter().position(|w| w == "--tools") {
        Some(i) => words
            .get(i + 1)
            .map(|value| {
                value
                    .split([',', ' '])
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        None => vec!["<default>".to_owned()],
    };
    let has = |flag: &str| {
        words
            .iter()
            .any(|w| w == flag || w.starts_with(&format!("{flag}=")))
    };
    let blocks_all_mcp = disallowed_tool_patterns(&words)
        .iter()
        .any(|pattern| pattern == "mcp__*");
    let tool_access = !tools.is_empty();
    goat2_engine_api::TextCompletionIsolation {
        mcp_servers: !has("--strict-mcp-config")
            || has_non_empty_mcp_config(&words)
            || !blocks_all_mcp,
        file_access: tool_access || has("--add-dir"),
        shell: tool_access,
        hooks: false,
        private_empty_cwd: true,
        tools,
    }
}

/// [goat2_engine_api::EngineFactory::text_completion_isolation] for Claude Code: the argument list
/// [run]'s first attempt would use on this machine now (a managed MCP configuration that appears
/// later turns the answer to `mcp_servers: true`).
pub fn completion_isolation() -> goat2_engine_api::TextCompletionIsolation {
    let request = TextGenerationRequest {
        thread_id: None,
        model: String::new(),
        reasoning_effort: None,
        prompt: String::new(),
        output_schema: Value::Null,
        cwd: PathBuf::new(),
        timeout: Duration::ZERO,
    };
    isolation_of_args(&attempt_args(
        Path::new("settings.json"),
        "{}",
        &request,
        true,
        has_managed_mcp_config(),
    ))
}

/// How one attempt launches: [NO_SESSION_PERSISTENCE] or not, whether a managed MCP config
/// exists, and whether the launch must prove it is tool-free ([admit_launch]).
#[derive(Clone, Copy)]
struct AttemptFlags {
    no_session_persistence: bool,
    managed_mcp_config: bool,
    require_isolation: bool,
}

async fn run_attempt(
    launch_opts: &LaunchOptions,
    work_dir: &Path,
    settings_path: &Path,
    schema_json: &str,
    request: &TextGenerationRequest,
    flags: AttemptFlags,
) -> Result<AttemptOutput, EngineError> {
    let args = attempt_args(
        settings_path,
        schema_json,
        request,
        flags.no_session_persistence,
        flags.managed_mcp_config,
    );
    admit_launch(&args, flags.require_isolation)?;

    let mut launch = Launch::new(&launch_opts.binary);
    launch.args = args;
    launch.cwd = Some(work_dir.to_path_buf());
    launch.nice = launch_opts.nice;
    // v1 forceKillAfter: "1 second".
    launch.kill_grace = Duration::from_secs(1);
    let (removed, env_overrides) = crate::probe::cli_env(launch_opts);
    launch.env_remove = removed;
    launch.env_remove_prefixes = crate::launch::REMOVED_ENV_PREFIXES
        .map(String::from)
        .to_vec();
    launch.env_set.push((
        "CLAUDE_CODE_ENTRYPOINT".into(),
        crate::launch::CLAUDE_ENTRYPOINT.into(),
    ));
    launch.env_set.extend(
        env_overrides
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );
    for (k, v) in TEXT_GEN_DISABLE_BUILTIN_MCP_ENV {
        launch.env_set.push((OsString::from(k), OsString::from(v)));
    }

    crate::fence::finish_args(&mut launch.args);
    let not_started = |_| EngineError::StartFailed("Failed to spawn Claude CLI process.".into());
    launch.fence = crate::fence::kind(launch_opts).await.map_err(not_started)?;
    let mut child = ChildProcess::start(&launch).await.map_err(not_started)?;
    let stdin = child.take_stdin();
    let stdout_pipe = child.take_stdout();
    let mut stderr_closed = child.stderr_closed();
    let write = async {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(request.prompt.as_bytes()).await;
            let _ = stdin.shutdown().await;
        }
    };
    let (_, stdout) = tokio::join!(write, read_all(stdout_pipe));
    let status = child.wait().await;
    child.terminate_group().await;
    // Wait briefly for the stderr reader task to drain after exit so retry detection sees it.
    let _ = tokio::time::timeout(
        Duration::from_millis(250),
        stderr_closed.wait_for(|closed| *closed),
    )
    .await;
    let stderr = child.stderr_tail();

    let status = status
        .ok_or_else(|| EngineError::Transport("Failed to read Claude CLI exit code.".into()))?;
    Ok(AttemptOutput {
        stdout,
        stderr,
        code: status.code(),
        success: status.success(),
    })
}

/// [goat2_engine_api::EngineFactory::generate_text] for Claude Code.
pub async fn generate(
    options: &ClaudeEngineOptions,
    target: &ProviderTarget,
    request: TextGenerationRequest,
) -> Result<Value, EngineError> {
    generate_with(options, target, request, false).await
}

/// [goat2_engine_api::EngineFactory::generate_text_isolated] for Claude Code: every attempt's
/// argument list is checked with [isolation_of_args] right before its process starts.
pub async fn generate_isolated(
    options: &ClaudeEngineOptions,
    target: &ProviderTarget,
    request: TextGenerationRequest,
) -> Result<Value, EngineError> {
    generate_with(options, target, request, true).await
}

/// Refuses an isolated attempt whose own arguments are not tool-free (a managed MCP config that
/// appeared after admission, say), before anything starts.
fn admit_launch(args: &[OsString], require_isolation: bool) -> Result<(), EngineError> {
    if require_isolation && !isolation_of_args(args).is_tool_free() {
        return Err(EngineError::Unsupported(
            "Claude CLI cannot answer without tools on this machine.".into(),
        ));
    }
    Ok(())
}

async fn generate_with(
    options: &ClaudeEngineOptions,
    target: &ProviderTarget,
    request: TextGenerationRequest,
    require_isolation: bool,
) -> Result<Value, EngineError> {
    let timeout = request.timeout;
    tokio::time::timeout(timeout, run(options, target, request, require_isolation))
        .await
        .unwrap_or_else(|_| {
            Err(EngineError::Transport(
                "Claude CLI request timed out.".into(),
            ))
        })
}

async fn run(
    options: &ClaudeEngineOptions,
    target: &ProviderTarget,
    request: TextGenerationRequest,
    require_isolation: bool,
) -> Result<Value, EngineError> {
    let (mut launch_opts, _) = instance_launch(&options.launch, Some(target));
    let schema_json = serde_json::to_string(&request.output_schema).map_err(|_| {
        EngineError::StartFailed("Failed to encode structured output schema.".into())
    })?;
    let mut settings = launch_arg_settings(&launch_opts.launch_args, &request.cwd)?;
    enforce_text_generation_settings(&mut settings);
    let settings_bytes = serde_json::to_vec(&Value::Object(settings))
        .map_err(|_| EngineError::StartFailed("Failed to encode Claude CLI settings.".into()))?;

    let scratch = Scratch::create().map_err(|_| {
        EngineError::StartFailed("Failed to prepare private Claude settings.".into())
    })?;
    let settings_path = scratch
        .write_private_settings(&settings_bytes)
        .map_err(|_| {
            EngineError::StartFailed("Failed to prepare private Claude settings.".into())
        })?;
    let work_dir = scratch.work_dir();
    let managed_mcp_config = has_managed_mcp_config();

    crate::probe::preflight(&mut launch_opts)
        .await
        .map_err(EngineError::StartFailed)?;
    let first = run_attempt(
        &launch_opts,
        &work_dir,
        &settings_path,
        &schema_json,
        &request,
        AttemptFlags {
            no_session_persistence: true,
            managed_mcp_config,
            require_isolation,
        },
    )
    .await?;

    let output = if !first.success
        && first
            .stderr
            .lines()
            .any(|line| line.trim_end_matches('\r') == NO_SESSION_PERSISTENCE_REJECTED)
    {
        run_attempt(
            &launch_opts,
            &work_dir,
            &settings_path,
            &schema_json,
            &request,
            AttemptFlags {
                no_session_persistence: false,
                managed_mcp_config,
                require_isolation,
            },
        )
        .await?
    } else {
        first
    };

    drop(scratch);

    if !output.success {
        if let Some(cause) = goat2_engine_api::cli::node_startup_cause(&output.stderr) {
            return Err(EngineError::Transport(format!(
                "Claude CLI failed: {cause}"
            )));
        }
        let message = match output.code {
            Some(code) => format!("Claude CLI command failed (status {code})."),
            None => "Claude CLI command failed.".into(),
        };
        return Err(EngineError::Transport(message));
    }

    parse_claude_output(&output.stdout)
}

#[cfg(test)]
#[path = "text_generation_tests.rs"]
mod tests;
