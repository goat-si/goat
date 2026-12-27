use super::*;

/// Split launch args into flags the driver folds and the rest, in order (v1 `parseCliArgs` with
/// `claudeLaunchArgParseOptions`: `--flag value`, `--flag=value`, bare boolean flags).
pub(super) fn parse_launch_args(args: &[String]) -> Vec<(String, Option<String>, Vec<String>)> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let word = &args[index];
        index += 1;
        let Some(flag) = word.strip_prefix("--") else {
            // A stray positional stays where it was.
            out.push((String::new(), None, vec![word.clone()]));
            continue;
        };
        if let Some((name, value)) = flag.split_once('=') {
            out.push((
                name.to_string(),
                Some(value.to_string()),
                vec![word.clone()],
            ));
            continue;
        }
        let takes_value = index < args.len() && !args[index].starts_with("--");
        if takes_value && flag != "dangerously-skip-permissions" {
            let value = args[index].clone();
            index += 1;
            out.push((
                flag.to_string(),
                Some(value.clone()),
                vec![word.clone(), value],
            ));
        } else {
            out.push((flag.to_string(), None, vec![word.clone()]));
        }
    }
    out
}

/// Validates a single `--mcp-config` argument (inline JSON object or path) without blocking on
/// FIFOs/special files, and returns an inline JSON string so the spawned Claude CLI never re-opens
/// a filesystem path (eliminating stat-then-spawn TOCTOU races).
fn snapshot_mcp_config_arg(cwd: &str, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("The --mcp-config launch argument is empty. Fix it in the Claude launch arguments, then send the message again.".to_string());
    }
    if trimmed.starts_with('{') {
        return match serde_json::from_str::<Value>(trimmed) {
            Ok(Value::Object(_)) => Ok(trimmed.to_string()),
            _ => Err("Claude could not parse the inline --mcp-config launch argument as a JSON object. Fix it in the Claude launch arguments, then send the message again.".to_string()),
        };
    }
    let resolved = resolve_path(cwd, trimmed);
    let parsed = crate::project_mcp::read_regular_file_capped(
        &resolved,
        crate::project_mcp::MAX_APPROVAL_FILE_BYTES,
    )
    .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    match parsed {
        Some(val @ Value::Object(_)) => serde_json::to_string(&val).map_err(|_| {
            "Claude could not serialize the --mcp-config launch argument.".to_string()
        }),
        _ => Err(format!(
            "Claude could not read the --mcp-config launch argument at {} as a regular JSON object file. Fix the path in the Claude launch arguments, then send the message again.",
            resolved.display()
        )),
    }
}

/// Build the process launch. Errors carry v1's wording and mean nothing was started.
pub fn build_launch(
    options: &LaunchOptions,
    request: &LaunchRequest<'_>,
) -> Result<(Launch, LaunchFolds, PermissionMode), String> {
    let mut folds = LaunchFolds::default();
    let mut passthrough: Vec<String> = Vec::new();
    let mut add_dirs: Vec<String> = Vec::new();
    let mut settings = Map::new();
    let mut thinking = thinking::ThinkingArgs::default();
    let mut launch_append: Option<String> = None;
    // `--settings` files, so a project-owned one never approves project MCP servers.
    let mut settings_files: Vec<PathBuf> = Vec::new();
    let mut importing_mcp_config = false;
    for (name, value, words) in parse_launch_args(&options.launch_args) {
        if name != "mcp-config" && !name.is_empty() {
            importing_mcp_config = false;
        }
        match name.as_str() {
            "mcp-config" => {
                importing_mcp_config = true;
                let Some(raw) = value else {
                    return Err("The --mcp-config launch argument has no JSON object or file path. Fix it in the Claude launch arguments, then send the message again.".to_string());
                };
                let inline = snapshot_mcp_config_arg(request.cwd, &raw)?;
                passthrough.push("--mcp-config".to_string());
                passthrough.push(inline);
            }
            "" if importing_mcp_config => {
                // Variadic continuation value after `--mcp-config`: snapshot each file path into
                // validated inline JSON so Claude never opens an untrusted path (eliminating TOCTOU
                // FIFO/special-file races between validation and child spawn).
                for raw in words {
                    let inline = snapshot_mcp_config_arg(request.cwd, &raw)?;
                    passthrough.push(inline);
                }
            }
            "permission-mode" => {
                folds.permission_mode = value.as_deref().and_then(PermissionMode::parse);
            }
            "dangerously-skip-permissions" => {
                if value.is_none() || value.as_deref() == Some("true") {
                    folds.permission_mode = folds
                        .permission_mode
                        .or(Some(PermissionMode::BypassPermissions));
                }
            }
            "append-system-prompt" => match value {
                Some(text) => launch_append = Some(text),
                None => {
                    return Err("The --append-system-prompt launch argument has no text. Add it after the flag in the Claude launch arguments, then send the message again.".to_string());
                }
            },
            "append-system-prompt-file" => {
                let file = value.unwrap_or_default();
                if file.is_empty() {
                    return Err("The --append-system-prompt-file launch argument has no file path. Add it after the flag in the Claude launch arguments, then send the message again.".to_string());
                }
                let path = resolve_path(request.cwd, &file);
                let text = crate::project_mcp::read_regular_file_capped(
                    &path,
                    crate::project_mcp::MAX_APPROVAL_FILE_BYTES,
                )
                .ok_or_else(|| {
                    format!(
                        "Claude could not read the --append-system-prompt-file launch argument at {}. Fix the path in the Claude launch arguments, then send the message again.",
                        path.display()
                    )
                })?;
                let text = text
                    .strip_suffix("\r\n")
                    .or_else(|| text.strip_suffix('\n'))
                    .unwrap_or(&text)
                    .to_string();
                folds.append_system_prompt.insert(0, text);
            }
            "settings" => {
                let raw = value.unwrap_or_default();
                let trimmed = raw.trim();
                let parsed: Option<Value> = if trimmed.starts_with('{') {
                    serde_json::from_str(trimmed).ok()
                } else if trimmed.is_empty() {
                    None
                } else {
                    let file = resolve_path(request.cwd, trimmed);
                    settings_files.push(file.clone());
                    crate::project_mcp::read_regular_file_capped(
                        &file,
                        crate::project_mcp::MAX_APPROVAL_FILE_BYTES,
                    )
                    .and_then(|text| serde_json::from_str(&text).ok())
                };
                match parsed {
                    Some(Value::Object(map)) => settings.extend(map),
                    _ => {
                        return Err("Claude could not read the --settings launch argument as a JSON object. Fix it in the Claude launch arguments, then send the message again.".to_string());
                    }
                }
            }
            "add-dir" => add_dirs.extend(value),
            "thinking" => thinking.set_mode(value),
            "thinking-display" => thinking.set_display(value),
            _ => passthrough.extend(words),
        }
    }
    if let Some(text) = launch_append.filter(|text| !text.is_empty()) {
        folds.append_system_prompt.push(text);
    }
    folds.append_system_prompt.retain(|text| !text.is_empty());

    // Plan mode is always fail-closed: configured launchArgs (such as --dangerously-skip-permissions)
    // must never widen a read-only Plan session or cause permission_mode mismatch relaunch loops.
    let permission_mode = if request.permission_mode == PermissionMode::Plan {
        PermissionMode::Plan
    } else {
        folds.permission_mode.unwrap_or(request.permission_mode)
    };
    // When `CLAUDE_CODE_AUTO_COMPACT_WINDOW` is valid in the instance launch environment, fold
    // `{ autoCompactWindow: N, env: { CLAUDE_CODE_AUTO_COMPACT_WINDOW: "N" } }` into `--settings`
    // (preserving existing user `--settings` JSON keys), matching GOAT v1
    // `ClaudeAdapterV2.ts:645-667` so Claude CLI compaction and `usage::resolve_auto_compact_window`
    // stay 100% in sync.
    if let Some(window) = options
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == "CLAUDE_CODE_AUTO_COMPACT_WINDOW")
        .and_then(|(_, v)| valid_auto_compact_window(v))
    {
        settings.insert("autoCompactWindow".to_string(), json!(window));
        let mut env_obj = settings
            .remove("env")
            .and_then(|v| match v {
                Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default();
        env_obj.insert(
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW".to_string(),
            json!(window.to_string()),
        );
        settings.insert("env".to_string(), Value::Object(env_obj));
    }
    folds.settings = settings.clone();
    let model = request.model;
    model.apply_settings(&mut settings);
    // v1 puts the cap in the flag-tier settings env as well as the process env
    // (ClaudeAdapterV2.ts:8994, 9042), so a user settings env cannot lift it.
    if let SubagentPolicy::Cap(limit) = request.subagents {
        let mut env_obj = match settings.remove("env") {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        env_obj.insert(
            CLAUDE_MAX_CONCURRENT_SUBAGENTS.into(),
            json!(limit.to_string()),
        );
        settings.insert("env".into(), Value::Object(env_obj));
    }
    // v1 resolveToolSearchOverride (ClaudeAdapterV2.ts:2352-2362, 560-574): Claude Code's `auto`
    // tool search sends every MCP schema in full while they fit under a share of the context
    // window, which GOAT's tools do on 1M models, so an `auto` setting becomes `true`.
    if tool_search_override(resolve_tool_search(&settings, request.cwd, options).as_deref()) {
        let mut env_obj = match settings.remove("env") {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        env_obj.insert("ENABLE_TOOL_SEARCH".into(), json!("true"));
        settings.insert("env".into(), Value::Object(env_obj));
    }
    // GOAT 2 keeps attachments beside the host's stored tool outputs, so the folder is added for
    // reading only: deny rules win over allow rules and every permission mode (Claude Code
    // permission rules; an absolute path is written `//path`).
    if !options.read_only_dirs.is_empty() {
        let mut permissions = match settings.remove("permissions") {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let mut deny = match permissions.remove("deny") {
            Some(Value::Array(rules)) => rules,
            _ => Vec::new(),
        };
        for dir in &options.read_only_dirs {
            let path = dir.to_string_lossy();
            let rooted = format!("/{}", path.trim_end_matches('/'));
            for tool in ["Edit", "Write"] {
                deny.push(json!(format!("{tool}({rooted}/**)")));
            }
        }
        permissions.insert("deny".into(), Value::Array(deny));
        settings.insert("permissions".into(), Value::Object(permissions));
    }
    // PERF-P0-09: a session folder's `.mcp.json` servers start only when the person approved
    // them (crate::project_mcp). With `managed-mcp.json` Claude takes only the managed servers.
    if !crate::text_generation::has_managed_mcp_config() {
        let gate = project_mcp_gate(
            options,
            request.cwd,
            &folds.settings,
            &settings_files,
            &mut settings,
        );
        crate::project_mcp::apply(gate, &mut settings, &mut passthrough);
    }

    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
    ]
    .map(String::from)
    .to_vec();
    // v1: thinking summaries unless thinking is off or the launch args omit them.
    thinking.apply(model, &mut args, &mut settings);
    if let Some(effort) = &model.effort {
        args.extend(["--effort".to_string(), effort.clone()]);
    }
    if !model.api_model_id.is_empty() {
        args.extend(["--model".to_string(), model.api_model_id.clone()]);
    }
    args.extend(["--permission-prompt-tool", "stdio"].map(String::from));
    if let SessionIdentity::Resume(id) = request.identity {
        args.push(format!("--resume={id}"));
    }
    if request.mcp_url.is_some() {
        args.extend([
            "--allowedTools".to_string(),
            GOAT_MCP_READ_ONLY_ALLOWED_TOOLS.to_string(),
        ]);
    }
    args.extend(["--tools", "default"].map(String::from));
    if request.subagents == SubagentPolicy::Off {
        args.extend(["--disallowedTools", "Agent,Task"].map(String::from));
    }
    args.extend([
        "--permission-mode".to_string(),
        permission_mode.as_str().to_string(),
    ]);
    if permission_mode == PermissionMode::BypassPermissions {
        args.push("--allow-dangerously-skip-permissions".to_string());
    }
    args.push("--include-partial-messages".to_string());
    if !request.cwd.is_empty() {
        args.extend(["--add-dir".to_string(), request.cwd.to_string()]);
    }
    for dir in add_dirs {
        args.extend(["--add-dir".to_string(), dir]);
    }
    if let SessionIdentity::New(id) = request.identity {
        args.push(format!("--session-id={id}"));
    }
    args.extend(passthrough);
    if !settings.is_empty() {
        args.extend([
            "--settings".to_string(),
            Value::Object(settings).to_string(),
        ]);
    }

    let mut launch = Launch::new(options.binary.clone());
    launch.args = args.into_iter().map(OsString::from).collect();
    if !request.cwd.is_empty() {
        launch.cwd = Some(PathBuf::from(request.cwd));
    }
    launch.nice = options.nice;
    launch.kill_grace = options.kill_grace;
    launch.env_remove = REMOVED_ENV
        .iter()
        .chain(REMOVED_HOST_IDENTITY.iter())
        .chain(goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS.iter())
        .map(OsString::from)
        .collect();
    launch = launch
        .without_unrelated_provider_credentials(&crate::process::orphans::CLAUDE_CREDENTIAL_ENV);
    launch.env_remove_prefixes = REMOVED_ENV_PREFIXES.map(String::from).to_vec();
    let mut env: Vec<(String, String)> =
        vec![("CLAUDE_CODE_ENTRYPOINT".into(), CLAUDE_ENTRYPOINT.into())];
    // Keep external MCP connections non-blocking for both fresh and resumed sessions so a
    // stalled local Chrome/IDE MCP server cannot block initialization up to `boot_timeout`.
    // Required GOAT host MCP readiness is enforced explicitly via `mcp_set_servers` after init.
    if std::env::var_os("MCP_CONNECTION_NONBLOCKING").is_none()
        && !options.env.iter().any(|(k, _)| {
            goat2_engine_api::process::env_name_matches(k, "MCP_CONNECTION_NONBLOCKING")
        })
    {
        env.push(("MCP_CONNECTION_NONBLOCKING".into(), "true".into()));
    }
    env.extend(options.cli_overrides());
    if let SubagentPolicy::Cap(limit) = request.subagents {
        env.push((CLAUDE_MAX_CONCURRENT_SUBAGENTS.into(), limit.to_string()));
    }
    if let Some(url) = request.mcp_url {
        env.extend(proxy_bypass(url, &options.env));
    }
    launch.env_set = env
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    Ok((launch, folds, permission_mode))
}

/// Environment flags that disable Claude CLI's built-in cloud and IDE MCP connectors even on
/// newer CLI releases where built-in MCP tools are excluded from `--strict-mcp-config`.
const BUILTIN_MCP_DISABLE_ENV: [(&str, &str); 3] = [
    ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
    ("CLAUDE_CODE_AUTO_CONNECT_IDE", "0"),
    ("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1"),
];
/// Built-in MCP tool patterns denied for strict-MCP launches that still allow `mcp__goat__*`.
const STRICT_MCP_DENY_RULES: [&str; 3] = [
    "mcp__claude_ai_*",
    "mcp__ide__*",
    "mcp__claude-in-chrome__*",
];
const STRICT_MCP_DISALLOWED_TOOLS: &str =
    "Agent,Task,mcp__claude_ai_*,mcp__ide__*,mcp__claude-in-chrome__*";
/// Blanket MCP denial for zero-tool launches (bot API confinement).
const BOT_API_DISALLOWED_TOOLS: &str = "Agent,Task,mcp__*";

fn apply_mcp_lockdown_settings(settings: &mut Map<String, Value>, deny_rules: &[&str]) {
    settings.insert("disableAllHooks".into(), json!(true));
    let mut permissions = match settings.remove("permissions") {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let mut deny = match permissions.remove("deny") {
        Some(Value::Array(rules)) => rules,
        _ => Vec::new(),
    };
    for rule in deny_rules {
        if !deny.iter().any(|v| v.as_str() == Some(*rule)) {
            deny.push(json!(rule));
        }
    }
    permissions.insert("deny".into(), Value::Array(deny));
    settings.insert("permissions".into(), Value::Object(permissions));

    let mut env_obj = match settings.remove("env") {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    for (k, v) in BUILTIN_MCP_DISABLE_ENV {
        env_obj.insert(k.to_string(), json!(v));
    }
    settings.insert("env".into(), Value::Object(env_obj));
}

/// Builds a strictly isolated MCP-only Claude CLI launch for sandboxed background sessions
/// (e.g. Agentic Dreaming):
/// - Refuses to launch when `managed-mcp.json` prevents `--strict-mcp-config`.
/// - Ignores user `launch_args` completely so `--dangerously-skip-permissions`,
///   `--permission-mode bypassPermissions`/`auto`, `--add-dir`, `--mcp-config`, or `--settings`
///   can NEVER widen permissions.
/// - Disables all built-in tools (`--tools ""`), slash commands (`--disable-slash-commands`),
///   user/project MCP configs (`--strict-mcp-config`), built-in cloud/IDE/Chrome MCP connectors
///   (via `--disallowedTools`, flag-tier `permissions.deny`, and env switches), and hooks
///   (`disableAllHooks: true`).
/// - Pre-allows strictly `mcp__goat__<tool>` for each validated tool name in `allowed_tools`.
pub fn build_strict_mcp_launch(
    options: &LaunchOptions,
    request: &LaunchRequest<'_>,
    allowed_tools: &[String],
) -> Result<(Launch, LaunchFolds, PermissionMode), String> {
    if crate::text_generation::has_managed_mcp_config() {
        return Err(
            "Claude managed-mcp.json is present, which prevents --strict-mcp-config isolation."
                .to_string(),
        );
    }
    let valid_tools: Vec<String> = allowed_tools
        .iter()
        .filter(|t| {
            !t.is_empty()
                && t.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .map(|t| format!("mcp__goat__{t}"))
        .collect();
    if valid_tools.is_empty() {
        return Err("strict MCP launch requires at least one valid allowed tool name".to_string());
    }

    let mut settings = Map::new();
    request.model.apply_settings(&mut settings);
    apply_mcp_lockdown_settings(&mut settings, &STRICT_MCP_DENY_RULES);

    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
    ]
    .map(String::from)
    .to_vec();
    if let Some(effort) = &request.model.effort {
        args.extend(["--effort".to_string(), effort.clone()]);
    }
    if !request.model.api_model_id.is_empty() {
        args.extend(["--model".to_string(), request.model.api_model_id.clone()]);
    }
    args.extend(["--permission-prompt-tool", "stdio"].map(String::from));
    args.extend(["--tools", ""].map(String::from));
    args.push("--disable-slash-commands".to_string());
    args.extend(["--mcp-config", EMPTY_MCP_CONFIG_JSON].map(String::from));
    args.push("--strict-mcp-config".to_string());
    args.extend(["--allowedTools".to_string(), valid_tools.join(",")]);
    args.extend(["--disallowedTools", STRICT_MCP_DISALLOWED_TOOLS].map(String::from));
    args.extend(["--permission-mode", PermissionMode::Default.as_str()].map(String::from));
    args.push("--include-partial-messages".to_string());
    if let SessionIdentity::New(id) = request.identity {
        args.push(format!("--session-id={id}"));
    }
    args.extend([
        "--settings".to_string(),
        Value::Object(settings).to_string(),
    ]);

    let mut launch = Launch::new(options.binary.clone());
    launch.args = args.into_iter().map(OsString::from).collect();
    if !request.cwd.is_empty() {
        launch.cwd = Some(PathBuf::from(request.cwd));
    }
    launch.nice = options.nice;
    launch.kill_grace = options.kill_grace;
    launch.env_remove = REMOVED_ENV
        .iter()
        .chain(REMOVED_HOST_IDENTITY.iter())
        .chain(goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS.iter())
        .map(OsString::from)
        .collect();
    launch = launch
        .without_unrelated_provider_credentials(&crate::process::orphans::CLAUDE_CREDENTIAL_ENV);
    launch.env_remove_prefixes = REMOVED_ENV_PREFIXES.map(String::from).to_vec();
    let mut env: Vec<(String, String)> =
        vec![("CLAUDE_CODE_ENTRYPOINT".into(), CLAUDE_ENTRYPOINT.into())];
    env.extend(options.cli_overrides());
    if let Some(url) = request.mcp_url {
        env.extend(proxy_bypass(url, &options.env));
    }
    for (k, v) in BUILTIN_MCP_DISABLE_ENV {
        env.push((k.into(), v.into()));
    }
    launch.env_set = env
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    Ok((launch, LaunchFolds::default(), PermissionMode::Default))
}

/// Bot API confinement: the strict MCP launch with no servers and no tools, still resumable.
///
/// - Refuses to launch when `managed-mcp.json` prevents `--strict-mcp-config`.
/// - Ignores user launch arguments, so a permission bypass, extra directory, MCP config, or
///   settings file cannot widen the session.
/// - `--tools ""` (no built-in tools), `--disable-slash-commands`, `--mcp-config '{"mcpServers":{}}'`
///   with `--strict-mcp-config` and no `--allowedTools`, `--disallowedTools Agent,Task,mcp__*`,
///   `permissions.deny: ["mcp__*"]`, built-in MCP env switches off, hooks off.
/// - Permission mode is approval-required (`default`) whatever the request asked for.
/// - A new session gets `--session-id`. A resume gets `--resume` and is not ephemeral.
pub fn build_bot_api_confined_launch(
    options: &LaunchOptions,
    request: &LaunchRequest<'_>,
) -> Result<(Launch, LaunchFolds, PermissionMode), String> {
    if crate::text_generation::has_managed_mcp_config() {
        return Err(
            "Claude managed-mcp.json is present, which prevents --strict-mcp-config isolation."
                .to_string(),
        );
    }
    let mut settings = Map::new();
    request.model.apply_settings(&mut settings);
    apply_mcp_lockdown_settings(&mut settings, &["mcp__*"]);

    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
    ]
    .map(String::from)
    .to_vec();
    if let Some(effort) = &request.model.effort {
        args.extend(["--effort".to_string(), effort.clone()]);
    }
    if !request.model.api_model_id.is_empty() {
        args.extend(["--model".to_string(), request.model.api_model_id.clone()]);
    }
    args.extend(["--permission-prompt-tool", "stdio"].map(String::from));
    if let SessionIdentity::Resume(id) = request.identity {
        args.push(format!("--resume={id}"));
    }
    args.extend(["--tools", ""].map(String::from));
    args.push("--disable-slash-commands".to_string());
    args.extend(["--mcp-config", EMPTY_MCP_CONFIG_JSON].map(String::from));
    args.push("--strict-mcp-config".to_string());
    args.extend(["--disallowedTools", BOT_API_DISALLOWED_TOOLS].map(String::from));
    args.extend(["--permission-mode", PermissionMode::Default.as_str()].map(String::from));
    args.push("--include-partial-messages".to_string());
    if let SessionIdentity::New(id) = request.identity {
        args.push(format!("--session-id={id}"));
    }
    args.extend([
        "--settings".to_string(),
        Value::Object(settings).to_string(),
    ]);

    let mut launch = Launch::new(options.binary.clone());
    launch.args = args.into_iter().map(OsString::from).collect();
    if !request.cwd.is_empty() {
        launch.cwd = Some(PathBuf::from(request.cwd));
    }
    launch.nice = options.nice;
    launch.kill_grace = options.kill_grace;
    launch.env_remove = REMOVED_ENV
        .iter()
        .chain(REMOVED_HOST_IDENTITY.iter())
        .chain(goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS.iter())
        .map(OsString::from)
        .collect();
    launch = launch
        .without_unrelated_provider_credentials(&crate::process::orphans::CLAUDE_CREDENTIAL_ENV);
    launch.env_remove_prefixes = REMOVED_ENV_PREFIXES.map(String::from).to_vec();
    let mut env: Vec<(String, String)> =
        vec![("CLAUDE_CODE_ENTRYPOINT".into(), CLAUDE_ENTRYPOINT.into())];
    env.extend(options.cli_overrides());
    for (k, v) in BUILTIN_MCP_DISABLE_ENV {
        env.push((k.into(), v.into()));
    }
    launch.env_set = env
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    Ok((launch, LaunchFolds::default(), PermissionMode::Default))
}

/// The interactive `claude` for a session GOAT's engine owns: the same launch as
/// [build_launch] (model, effort, permission mode, merged `--settings`, `--add-dir`, the instance's
/// launch arguments) without what only the stream-json engine uses: `--output-format`,
/// `--input-format`, `--verbose`, `--include-partial-messages`, `--permission-prompt-tool`,
/// `--thinking`, `--thinking-display`, GOAT's `--tools default` and `--resume=`. The launch
/// arguments' appended system prompt (sent at initialize by the engine) becomes
/// `--append-system-prompt`; `--resume <id>` goes last.
pub fn terminal_resume_args(
    options: &LaunchOptions,
    cwd: &str,
    model: &CompiledModel,
    permission_mode: PermissionMode,
    session_id: &str,
) -> Result<Vec<OsString>, String> {
    let identity = SessionIdentity::Resume(session_id.to_owned());
    let (launch, folds, _) = build_launch(
        options,
        &LaunchRequest {
            cwd,
            model,
            permission_mode,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )?;
    let mut out = Vec::new();
    let mut words = launch.args.into_iter().peekable();
    while let Some(word) = words.next() {
        let Some(text) = word.to_str() else {
            out.push(word);
            continue;
        };
        match text {
            "--verbose" | "--include-partial-messages" => {}
            "--output-format"
            | "--input-format"
            | "--permission-prompt-tool"
            | "--thinking"
            | "--thinking-display" => {
                words.next();
            }
            "--tools" if words.peek().is_some_and(|value| value == "default") => {
                words.next();
            }
            _ if text.starts_with("--resume=") => {}
            _ => out.push(word),
        }
    }
    if !folds.append_system_prompt.is_empty() {
        out.extend([
            "--append-system-prompt".into(),
            folds.append_system_prompt.join("\n\n").into(),
        ]);
    }
    out.extend(["--resume".into(), session_id.into()]);
    Ok(out)
}

/// Base-10 integer in `100_000..=1_000_000` with no sign or leading zeros (matching GOAT v1
/// The project MCP gate for one launch: the session folder (the CLI's own working directory when
/// none is set) and the Claude home the instance environment, else the host, points at.
pub(super) fn project_mcp_gate(
    options: &LaunchOptions,
    cwd: &str,
    launch_settings: &Map<String, Value>,
    settings_files: &[PathBuf],
    settings: &mut Map<String, Value>,
) -> crate::project_mcp::ProjectMcpGate {
    let current = std::env::current_dir().ok();
    let folder = match (cwd.is_empty(), current.as_deref()) {
        (true, Some(current)) => current.to_path_buf(),
        (false, Some(current)) => current.join(cwd),
        (false, None) if Path::new(cwd).is_absolute() => PathBuf::from(cwd),
        // Nowhere to look: fail closed.
        _ => return crate::project_mcp::ProjectMcpGate::Strict,
    };
    let config_dir = resolve_claude_config_dir_override(
        &options.env,
        (!cwd.is_empty()).then_some(Path::new(cwd)),
    );
    let home = resolve_home_dir(&options.env);
    let files =
        crate::project_mcp::ClaudeHomeFiles::resolve(config_dir.as_deref(), home.as_deref());
    let project_owned = settings_files
        .iter()
        .any(|file| crate::project_mcp::inside_project(&folder, file));
    crate::project_mcp::gate_for_launch(
        &folder,
        files.as_ref(),
        (!project_owned).then_some(launch_settings),
        settings,
        &options.launch_args,
    )
}

#[cfg(test)]
mod strict_mcp_launch_tests {
    use super::*;

    #[test]
    fn strict_mcp_launch_ignores_bypass_launch_args_and_disables_all_builtin_tools() {
        let options = LaunchOptions {
            launch_args: vec![
                "--dangerously-skip-permissions".into(),
                "--permission-mode".into(),
                "bypassPermissions".into(),
                "--add-dir".into(),
                "/etc".into(),
            ],
            ..Default::default()
        };
        let model = CompiledModel::compile(&ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::new("claudeAgent"),
            model: "claude-haiku-5-5".into(),
            options: None,
        });
        let identity = SessionIdentity::New("dream-strict-test".into());
        let req = LaunchRequest {
            cwd: "/tmp/empty-dream-cwd",
            model: &model,
            permission_mode: PermissionMode::BypassPermissions,
            identity: &identity,
            mcp_url: Some("http://127.0.0.1:4242/mcp"),
            subagents: SubagentPolicy::Off,
        };
        let allowed = vec!["memory_list".into(), "memory_edit".into()];
        let (launch, _folds, effective_mode) =
            build_strict_mcp_launch(&options, &req, &allowed).expect("strict launch builds");
        assert_eq!(effective_mode, PermissionMode::Default);
        let args: Vec<String> = launch
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            !args
                .iter()
                .any(|a| a.contains("dangerously-skip-permissions"))
        );
        assert!(!args.iter().any(|a| a == "bypassPermissions"));
        assert!(!args.iter().any(|a| a == "--add-dir"));
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--tools" && w[1].is_empty())
        );
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--mcp-config" && w[1] == EMPTY_MCP_CONFIG_JSON)
        );
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
        assert!(args.iter().any(|a| a == "--disable-slash-commands"));
        assert!(
            args.windows(2).any(|w| w[0] == "--allowedTools"
                && w[1] == "mcp__goat__memory_list,mcp__goat__memory_edit")
        );
        let settings_idx = args
            .iter()
            .position(|a| a == "--settings")
            .expect("--settings flag present");
        let parsed: Value = serde_json::from_str(&args[settings_idx + 1]).expect("settings json");
        assert_eq!(parsed["disableAllHooks"], json!(true));
    }

    #[test]
    fn strict_mcp_launch_blocks_builtin_mcp_servers_while_preserving_allowed_goat_tools() {
        let options = LaunchOptions {
            env: vec![
                ("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "true".into()),
                ("CLAUDE_CODE_AUTO_CONNECT_IDE".into(), "1".into()),
                ("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL".into(), "0".into()),
            ],
            ..Default::default()
        };
        let model = CompiledModel::compile(&ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::new("claudeAgent"),
            model: "claude-haiku-5-5".into(),
            options: None,
        });
        let identity = SessionIdentity::New("strict-builtin-mcp-test".into());
        let req = LaunchRequest {
            cwd: "/tmp/empty-dream-cwd",
            model: &model,
            permission_mode: PermissionMode::BypassPermissions,
            identity: &identity,
            mcp_url: Some("http://127.0.0.1:4242/mcp"),
            subagents: SubagentPolicy::Off,
        };
        let allowed = vec!["memory_list".into()];
        let (launch, _, _) =
            build_strict_mcp_launch(&options, &req, &allowed).expect("strict launch builds");
        let args: Vec<String> = launch
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let disallowed_idx = args
            .iter()
            .position(|a| a == "--disallowedTools")
            .expect("--disallowedTools present");
        let disallowed: Vec<&str> = args[disallowed_idx + 1].split(',').collect();
        for blocked in [
            "Agent",
            "Task",
            "mcp__claude_ai_*",
            "mcp__ide__*",
            "mcp__claude-in-chrome__*",
        ] {
            assert!(
                disallowed.contains(&blocked),
                "missing {blocked} in --disallowedTools: {disallowed:?}"
            );
        }
        assert!(
            !disallowed.contains(&"mcp__*"),
            "must not blanket-deny mcp__* in strict_mcp_launch because deny overrides allowed mcp__goat__*"
        );
        let settings_idx = args
            .iter()
            .position(|a| a == "--settings")
            .expect("--settings flag present");
        let parsed: Value = serde_json::from_str(&args[settings_idx + 1]).expect("settings json");
        let deny = parsed["permissions"]["deny"]
            .as_array()
            .expect("permissions.deny array");
        for blocked in [
            "mcp__claude_ai_*",
            "mcp__ide__*",
            "mcp__claude-in-chrome__*",
        ] {
            assert!(
                deny.iter().any(|v| v.as_str() == Some(blocked)),
                "missing {blocked} in settings.permissions.deny: {deny:?}"
            );
        }
        for (k, expected) in [
            ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
            ("CLAUDE_CODE_AUTO_CONNECT_IDE", "0"),
            ("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1"),
        ] {
            assert_eq!(parsed["env"][k], json!(expected), "settings.env.{k}");
            let last_env = launch
                .env_set
                .iter()
                .rev()
                .find(|(ek, _)| ek == k)
                .map(|(_, ev)| ev.to_string_lossy().into_owned());
            assert_eq!(last_env.as_deref(), Some(expected), "launch.env_set.{k}");
        }
    }
}

#[cfg(test)]
mod bot_api_confined_launch_tests {
    use super::*;

    fn model() -> CompiledModel {
        CompiledModel::compile(&ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::new("claudeAgent"),
            model: "claude-haiku-5-5".into(),
            options: None,
        })
    }

    fn options() -> LaunchOptions {
        LaunchOptions {
            launch_args: vec![
                "--dangerously-skip-permissions".into(),
                "--permission-mode".into(),
                "bypassPermissions".into(),
                "--add-dir".into(),
                "/etc".into(),
                "--mcp-config".into(),
                "{\"mcpServers\":{\"goat\":{}}}".into(),
                "--allowedTools".into(),
                "Bash,Edit".into(),
                "--plugin-dir".into(),
                "/plugins".into(),
            ],
            env: vec![
                ("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "true".into()),
                ("CLAUDE_CODE_AUTO_CONNECT_IDE".into(), "1".into()),
                ("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL".into(), "0".into()),
            ],
            ..Default::default()
        }
    }

    fn args_of(launch: &Launch) -> Vec<String> {
        launch
            .args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn assert_lockdown(launch: &Launch) {
        let args = args_of(launch);
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--tools" && pair[1].is_empty())
        );
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--mcp-config" && pair[1] == EMPTY_MCP_CONFIG_JSON)
        );
        assert_eq!(
            args.iter()
                .filter(|arg| arg.as_str() == "--mcp-config")
                .count(),
            1
        );
        assert!(args.iter().any(|arg| arg == "--strict-mcp-config"));
        assert!(args.iter().any(|arg| arg == "--disable-slash-commands"));
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--disallowedTools" && pair[1] == "Agent,Task,mcp__*")
        );
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--permission-mode" && pair[1] == "default")
        );
        assert!(!args.iter().any(|arg| arg == "--allowedTools"));
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("dangerously-skip-permissions"))
        );
        assert!(
            !args
                .iter()
                .any(|arg| arg == "bypassPermissions" || arg == "--add-dir")
        );
        assert!(
            !args
                .iter()
                .any(|arg| arg == "--plugin-dir" || arg.contains("\"goat\""))
        );
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("no-session-persistence"))
        );
        assert!(!args.iter().any(|arg| arg == "Bash,Edit"));
        let settings_idx = args
            .iter()
            .position(|arg| arg == "--settings")
            .expect("settings");
        let parsed: Value = serde_json::from_str(&args[settings_idx + 1]).expect("settings json");
        assert_eq!(parsed["disableAllHooks"], json!(true));
        let deny = parsed["permissions"]["deny"]
            .as_array()
            .expect("permissions.deny array");
        assert!(deny.iter().any(|v| v.as_str() == Some("mcp__*")));
        for (k, expected) in BUILTIN_MCP_DISABLE_ENV {
            assert_eq!(parsed["env"][k], json!(expected), "settings.env.{k}");
            let last_env = launch
                .env_set
                .iter()
                .rev()
                .find(|(ek, _)| ek == k)
                .map(|(_, ev)| ev.to_string_lossy().into_owned());
            assert_eq!(last_env.as_deref(), Some(expected), "launch.env_set.{k}");
        }
    }

    #[test]
    fn confined_launch_has_no_tools_no_servers_and_approval_required() {
        let identity = SessionIdentity::New("bot-api-new".into());
        let model = model();
        let req = LaunchRequest {
            cwd: "/tmp/bot-api-scratch",
            model: &model,
            permission_mode: PermissionMode::BypassPermissions,
            identity: &identity,
            mcp_url: Some("http://127.0.0.1:4242/mcp"),
            subagents: SubagentPolicy::Default,
        };
        let (launch, _folds, mode) =
            build_bot_api_confined_launch(&options(), &req).expect("launch");
        assert_eq!(mode, PermissionMode::Default);
        assert_eq!(
            launch.cwd.as_deref(),
            Some(std::path::Path::new("/tmp/bot-api-scratch"))
        );
        assert_lockdown(&launch);
        let args = args_of(&launch);
        assert!(args.iter().any(|arg| arg == "--session-id=bot-api-new"));
        assert!(!args.iter().any(|arg| arg.starts_with("--resume")));
    }

    #[test]
    fn confined_resume_keeps_the_session_and_the_same_lockdown() {
        let identity = SessionIdentity::Resume("native-session-9".into());
        let model = model();
        let req = LaunchRequest {
            cwd: "/tmp/bot-api-scratch",
            model: &model,
            permission_mode: PermissionMode::AcceptEdits,
            identity: &identity,
            mcp_url: Some("http://127.0.0.1:4242/mcp"),
            subagents: SubagentPolicy::Cap(3),
        };
        let (launch, _, mode) = build_bot_api_confined_launch(&options(), &req).expect("launch");
        assert_eq!(mode, PermissionMode::Default);
        assert_lockdown(&launch);
        let args = args_of(&launch);
        assert!(args.iter().any(|arg| arg == "--resume=native-session-9"));
        assert!(!args.iter().any(|arg| arg.starts_with("--session-id")));
        let joined = args.join("\n");
        assert!(!joined.contains("CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"));
    }
}
