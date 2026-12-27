//! One-shot structured text generation through `codex exec` (v1 CodexTextGeneration.ts `runCodexJson`,
//! :440-713 at 916b5ccc1b2): the prompt on stdin, the answer's JSON Schema in a file
//! (`--output-schema`), the last message read back from `--output-last-message`. The call runs
//! ephemeral, read-only and without the person's MCP servers, plugins, apps or hooks (a user's
//! tool could act on the prompt). The OpenCodex route, memory and channel-reception parts of v1's
//! runner are not carried (GOAT 2 has none of them yet).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_engine_api::vault_fence::{HostFolder, ProgramFence, active};
use goat2_engine_api::{
    EngineError, ProviderTarget, TextCompletionIsolation, TextGenerationRequest,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::engine::fence::{self, Purpose};
use crate::engine::{CodexEngineOptions, instance_layout, instance_options, materialize};
use crate::home_layout::Redactor;
use crate::process::{ChildProcess, Launch};

mod launch_args;
use launch_args::{NO_PLUGIN_ARGS, mcp_server_off_flags, mcp_servers_off};
pub use launch_args::{exec_launch_args, mcp_list_launch_args};

/// v1 `DEFAULT_TEXT_GENERATION_REASONING_EFFORT` (packages/contracts/src/model.ts:137).
pub const DEFAULT_REASONING_EFFORT: &str = "low";
/// v1 `CODEX_MCP_LIST_TIMEOUT_MS` (CodexTextGeneration.ts:80).
const MCP_LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// v1 reads at most 8 MiB of a process's output (CodexTextGeneration.ts `readStreamAsString`).
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
/// The first Codex whose tools the isolated call was checked against (every bundled model, with a config.toml
/// that turns every feature on). An older one may ignore a setting that it does not know.
const ISOLATED_SINCE: &str = "0.180.0";
const ISOLATED_FEATURES_OFF: [&str; 9] = [
    "shell_tool",
    "unified_exec",
    "connectors",
    "plugins",
    "apps",
    "hooks",
    "codex_hooks",
    "multi_agent",
    "multi_agent_v2",
];
/// Every other feature that gives the model a tool. Codex adds and removes these between versions and refuses
/// a name it does not know, so the call disables the ones that codex features list shows as on.
const TOOL_FEATURES: [&str; 15] = [
    "code_mode",
    "code_mode_only",
    "current_time_reminder",
    "deferred_executor",
    "executor_capability_discovery_v2",
    "goals",
    "host_skills_read",
    "image_generation",
    "multi_env_copy_file",
    "pathless_host_skills",
    "request_permissions_tool",
    "send_message_to_user_async",
    "token_budget",
    "tool_suggest",
    "view_image",
];
const WEB_SEARCH: (&str, &str) = ("web_search", "\"disabled\"");
/// Codex runs the person's notify program after each turn.
const NOTIFY: (&str, &str) = ("notify", "[]");
const ASK_USER: (&str, &str) = ("tools.experimental_request_user_input.enabled", "false");
const MODEL_CATALOG: &str = "model_catalog_json";

/// What the isolated call turns off beyond a plain one.
struct Isolation {
    /// Codex's own model catalog without the tools that a model's entry adds ([catalog_without_tools]).
    catalog: PathBuf,
    /// The [TOOL_FEATURES] that are on.
    features: Vec<String>,
}

/// The arguments of one codex exec, up to the files it reads and writes.
fn exec_command(
    launch_args: &[String],
    mcp: &[String],
    model: &str,
    effort: &str,
    isolation: Option<&Isolation>,
) -> Vec<String> {
    // A launch-arg mcp_servers={...} table replaces ours and can re-enable dotted names (:578).
    let sets_mcp_table = launch_args.iter().any(|a| {
        a.find("mcp_servers")
            .is_some_and(|i| a[i + "mcp_servers".len()..].trim_start().starts_with('='))
    });
    let mcp_off = mcp_servers_off(mcp);
    let mut args: Vec<String> = vec!["exec".into()];
    // Before launch args: a later table would replace servers their -c flags define.
    if let Some(off) = &mcp_off {
        args.extend(["--config".into(), off.clone()]);
    }
    args.extend(launch_args.iter().cloned());
    args.extend(NO_PLUGIN_ARGS.iter().map(|a| a.to_string()));
    if let (Some(off), true) = (&mcp_off, sets_mcp_table) {
        args.extend(["--config".into(), off.clone()]);
    }
    // After launch args, so a launch arg's enabled=true cannot turn a server back on.
    args.extend(mcp_server_off_flags(mcp));
    args.extend(
        [
            "--ephemeral",
            "--skip-git-repo-check",
            "-s",
            "read-only",
            "--model",
        ]
        .map(String::from),
    );
    args.push(model.to_owned());
    let mut set = |setting: String| args.extend(["--config".into(), setting]);
    set(format!("model_reasoning_effort=\"{effort}\""));
    set("features.codex_hooks=false".into());
    set("features.hooks=false".into());
    if let Some(isolation) = isolation {
        for feature in ISOLATED_FEATURES_OFF {
            set(format!("features.{feature}=false"));
        }
        for (key, value) in [WEB_SEARCH, NOTIFY, ASK_USER] {
            set(format!("{key}={value}"));
        }
        // A JSON string of a path is also a TOML basic string.
        let catalog = serde_json::Value::String(isolation.catalog.to_string_lossy().into_owned());
        set(format!("{MODEL_CATALOG}={catalog}"));
        for feature in &isolation.features {
            args.extend(["--disable".into(), feature.clone()]);
        }
    }
    args
}

/// A setting given as -c, --config, or with its value in the same word.
fn inline_setting(word: &str) -> Option<&str> {
    let short = || word.strip_prefix("-c").filter(|_| !word.starts_with("--"));
    let value = word.strip_prefix("--config=").or_else(short)?;
    let value = value.strip_prefix('=').unwrap_or(value);
    (!value.is_empty()).then_some(value)
}

/// Whether an instance's launch arguments leave the call without tools. Only what is known to add none passes,
/// also when [exec_launch_args] would drop it: the person asked for something else than such a call.
fn launch_args_add_no_tool(args: &[String]) -> bool {
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let harmless = match word {
            "--oss" | "--strict-config" => true,
            "-c" | "--config" => words.next().is_some_and(setting_adds_no_tool),
            "-s" | "--sandbox" => words.next() == Some("read-only"),
            "--disable" | "--local-provider" | "--listen" => words.next().is_some(),
            _ => {
                ["--disable=", "--local-provider=", "--listen="]
                    .iter()
                    .any(|flag| word.starts_with(flag))
                    || word == "--sandbox=read-only"
                    || inline_setting(word).is_some_and(setting_adds_no_tool)
            }
        };
        if !harmless {
            return false;
        }
    }
    true
}

fn setting_adds_no_tool(setting: &str) -> bool {
    /// How the model is reached and how it thinks.
    const HARMLESS: [&str; 14] = [
        "chatgpt_base_url",
        "cli_auth_credentials_store",
        "forced_chatgpt_workspace_id",
        "forced_login_method",
        "hide_agent_reasoning",
        "model",
        "model_catalog_json",
        "model_context_window",
        "model_provider",
        "model_reasoning_effort",
        "model_reasoning_summary",
        "model_verbosity",
        "openai_base_url",
        "service_tier",
    ];
    let Some((key, value)) = setting.split_once('=') else {
        return false;
    };
    let (key, value) = (key.trim(), value.trim());
    if key.starts_with("features.") {
        return value == "false";
    }
    if [WEB_SEARCH, NOTIFY, ("sandbox_mode", "\"read-only\"")].contains(&(key, value)) {
        return true;
    }
    // A provider's entry can name a program that signs in.
    let provider = key == "model_providers" || key.starts_with("model_providers.");
    HARMLESS.contains(&key) || (provider && !setting.contains("command"))
}

/// What a codex exec with args can reach, when Codex reports the MCP servers mcp and has the tool features
/// features on. Codex takes the last value of a setting, and a table replaces the entries before it.
fn isolation_of_args(
    args: &[String],
    mcp: &[String],
    features: &[String],
    private_empty_cwd: bool,
) -> TextCompletionIsolation {
    let mut settings = std::collections::HashMap::new();
    let mut disabled = std::collections::HashSet::new();
    let (mut sandbox, mut unproven) = (None, false);
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let setting = match word {
            "-c" | "--config" => words.next(),
            _ => inline_setting(word),
        };
        if let Some((key, value)) = setting.and_then(|setting| setting.split_once('=')) {
            settings.insert(key.trim(), value.trim());
            continue;
        }
        match word {
            "-s" => sandbox = words.next(),
            "--disable" => disabled.extend(words.next()),
            _ => match word.strip_prefix("--disable=") {
                Some(feature) => disabled.extend([feature]),
                None => {
                    unproven |= ["--enable", "--profile", "-p"]
                        .iter()
                        .any(|flag| word.starts_with(flag));
                }
            },
        }
    }
    let is = |(key, value): (&str, &str)| settings.get(key) == Some(&value);
    let off = |feature: &str| {
        disabled.contains(feature) || is((format!("features.{feature}").as_str(), "false"))
    };
    // Without the reduced catalog a model's entry can add a shell, a patch tool and subagents.
    let own_catalog = !settings.contains_key(MODEL_CATALOG);
    let mut tools: Vec<String> = ISOLATED_FEATURES_OFF
        .into_iter()
        .chain(features.iter().map(String::as_str))
        .filter(|feature| !off(feature))
        .map(str::to_owned)
        .collect();
    for (open, name) in [
        (!is(WEB_SEARCH), "web_search"),
        (!is(ASK_USER), "request_user_input"),
        (own_catalog, "<model catalog>"),
        (unproven, "<launch arguments>"),
    ] {
        if open {
            tools.push(name.into());
        }
    }
    let shell = unproven || own_catalog || !off("shell_tool") || !off("unified_exec");
    let servers_off = match mcp_servers_off(mcp) {
        Some(table) => table.split_once('=').is_some_and(is),
        None => !settings.contains_key("mcp_servers"),
    };
    let server_set = |(key, value): (&&str, &&str)| {
        key.starts_with("mcp_servers.") && !(key.ends_with(".enabled") && *value == "false")
    };
    TextCompletionIsolation {
        mcp_servers: !servers_off
            || settings.iter().any(server_set)
            || ["apps", "connectors", "plugins"].iter().any(|f| !off(f)),
        file_access: shell
            || sandbox != Some("read-only")
            || features.iter().any(|feature| !off(feature)),
        shell,
        hooks: !is(NOTIFY) || !off("hooks") || !off("codex_hooks"),
        private_empty_cwd,
        tools,
    }
}

/// [goat2_engine_api::EngineFactory::text_completion_isolation] for Codex: the call [run] would make for this
/// instance now, or None when its launch arguments may bring a tool back.
pub fn completion_isolation(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
) -> Option<TextCompletionIsolation> {
    let instance = instance_options(options, target.launch.as_ref());
    let launch_args = launch_words(&instance, Path::new(""));
    if !launch_args_add_no_tool(&launch_args) {
        return None;
    }
    let isolation = Isolation {
        catalog: PathBuf::from("catalog.json"),
        features: TOOL_FEATURES.map(String::from).to_vec(),
    };
    let args = exec_command(
        &exec_launch_args(&launch_args),
        &[],
        "",
        DEFAULT_REASONING_EFFORT,
        Some(&isolation),
    );
    Some(isolation_of_args(&args, &[], &isolation.features, true))
        .filter(TextCompletionIsolation::is_tool_free)
}

fn launch_words(instance: &CodexEngineOptions, cwd: &Path) -> Vec<String> {
    crate::launch_control::config_form(&instance.extra_args, cwd)
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn not_isolated(why: &str) -> EngineError {
    EngineError::Unsupported(format!("Codex cannot answer without tools here: {why}"))
}

/// Codex's model catalog with nothing in a model's entry that adds a tool: a model can come with code mode, its
/// own patch tool or subagents, whatever the features say. None when text is no catalog.
fn catalog_without_tools(text: &str) -> Option<serde_json::Value> {
    use serde_json::{Value, json};
    let mut catalog: Value = serde_json::from_str(text).ok()?;
    let models = catalog.get_mut("models")?.as_array_mut()?;
    if models.is_empty() {
        return None;
    }
    for model in models {
        let model = model.as_object_mut()?;
        for key in [
            "tool_mode",
            "multi_agent_version",
            "multi_agent_reasoning_effort",
        ] {
            model.remove(key);
        }
        model.insert("apply_patch_tool_type".into(), Value::Null);
        model.insert("experimental_supported_tools".into(), json!([]));
        model.insert("shell_type".into(), json!("disabled"));
        model.insert("supports_search_tool".into(), json!(false));
    }
    Some(catalog)
}

/// The names of [TOOL_FEATURES] that a line of codex features list shows as on.
fn tool_features_on(listed: &str) -> Vec<String> {
    let on = listed.lines().filter_map(|line| {
        let name = line.split_whitespace().next()?;
        (line.trim_end().ends_with("true") && TOOL_FEATURES.contains(&name))
            .then(|| name.to_owned())
    });
    on.collect()
}

/// What one short command of this Codex prints, or None when it fails.
async fn printed(base: &Launch, args: &[String]) -> Option<String> {
    let mut launch = base.clone();
    launch.args.extend(args.iter().map(OsString::from));
    let run = async {
        let mut child = ChildProcess::start(&launch).await.ok()?;
        child.take_stdin();
        let stdout = read_stdout(&mut child).await;
        let status = child.wait().await;
        child.terminate_group().await;
        status?.success().then_some(stdout)
    };
    tokio::time::timeout(MCP_LIST_TIMEOUT, run).await.ok()?
}

/// Asks this Codex what it has to turn off. Nothing of the request is sent for that.
async fn isolate(
    instance: &CodexEngineOptions,
    candidate: &Launch,
    exec_args: &[String],
    scratch: &Path,
) -> Result<Isolation, EngineError> {
    let cwd = candidate.cwd.as_deref().unwrap_or(scratch);
    let version = crate::probe::cli_version(instance, &candidate.program, cwd, None).await;
    let version = version.ok().flatten();
    if !version.is_some_and(|v| crate::subagent_config::at_least(&v, ISOLATED_SINCE)) {
        return Err(not_isolated("it is too old"));
    }
    let mut list = mcp_list_launch_args(exec_args);
    list.extend(["features", "list"].map(String::from));
    let listed = printed(candidate, &list).await;
    // Every Codex has features, so an answer without one is not a list of them.
    let listed = listed
        .filter(|listed| listed.lines().any(|line| line.trim_end().ends_with("true")))
        .ok_or_else(|| not_isolated("it does not list its features"))?;
    let models = printed(
        candidate,
        &["debug", "models", "--bundled"].map(String::from),
    )
    .await;
    let models = models
        .as_deref()
        .and_then(catalog_without_tools)
        .ok_or_else(|| not_isolated("it does not list its models"))?;
    let catalog = scratch.join("codex-models.json");
    std::fs::write(&catalog, models.to_string())
        .map_err(|e| EngineError::StartFailed(format!("Failed to write a temporary file: {e}")))?;
    Ok(Isolation {
        catalog,
        features: tool_features_on(&listed),
    })
}

/// A new empty folder inside folder, for the program to run in.
fn work_folder(folder: &Path) -> Result<PathBuf, EngineError> {
    let work = folder.join("work");
    std::fs::create_dir(&work)
        .map_err(|e| EngineError::StartFailed(format!("Failed to make a folder: {e}")))?;
    Ok(work)
}

/// A private folder for the schema and the answer, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn create() -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // A random part, so another user cannot pre-create the name in a shared temp folder.
        use std::hash::{BuildHasher, Hasher};
        let mut random = std::collections::hash_map::RandomState::new().build_hasher();
        random.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
        // Not a name of a [HostFolder], because Codex may run behind the fence and reads this.
        let name = format!("goat2-text-{}-{:016x}", std::process::id(), random.finish());
        let dir = std::env::temp_dir().join(name);
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = std::fs::DirBuilder::new();
        builder.create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The child's stdout, at most [MAX_OUTPUT] bytes.
async fn read_stdout(child: &mut ChildProcess) -> String {
    read_all(child.take_stdout()).await
}

/// A pipe's contents, at most [MAX_OUTPUT] bytes.
async fn read_all(stdout: Option<tokio::process::ChildStdout>) -> String {
    let Some(stdout) = stdout else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let _ = stdout.take(MAX_OUTPUT).read_to_end(&mut bytes).await;
    String::from_utf8_lossy(&bytes).into_owned()
}

/// v1 `listEnabledMcpServers` (:380-438): the names of the person's enabled MCP servers, so the
/// call can turn them off. A launch failure is distinct from a CLI without MCP discovery.
/// Never reuse one installation's server settings on another.
enum McpList {
    Servers(Vec<String>),
    StartFailed(String),
    Unavailable,
}

async fn enabled_mcp_servers(base: &Launch, exec_args: &[String]) -> McpList {
    let mut launch = base.clone();
    launch.args.extend(
        mcp_list_launch_args(exec_args)
            .into_iter()
            .map(OsString::from),
    );
    launch
        .args
        .extend(NO_PLUGIN_ARGS.iter().map(OsString::from));
    launch
        .args
        .extend(["mcp", "list", "--json"].map(OsString::from));
    let run = async {
        let mut child = match ChildProcess::start(&launch).await {
            Ok(child) => child,
            Err(error) => return McpList::StartFailed(launch.spawn_error_detail(&error)),
        };
        child.take_stdin();
        let stdout = read_stdout(&mut child).await;
        let status = child.wait().await;
        child.terminate_group().await;
        let Some(status) = status else {
            return McpList::Unavailable;
        };
        if !status.success() {
            let stderr = child.stderr_tail();
            // Node's optional platform package can be missing even when the shim itself spawns.
            // Only recognize runtime startup errors here; ordinary MCP errors retain v1 behavior.
            if stderr.contains("Missing optional dependency @openai/codex-")
                || stderr.contains("Cannot find module")
                || stderr.lines().any(|line| line.starts_with("Node.js v"))
                || matches!(status.code(), Some(126 | 127))
            {
                let cause = stderr
                    .lines()
                    .find_map(crate::program_fallback::dependency_error)
                    .unwrap_or("Codex launcher exited during startup");
                return McpList::StartFailed(cause.to_owned());
            }
            return McpList::Unavailable;
        }
        #[derive(serde::Deserialize)]
        struct Server {
            name: String,
            enabled: bool,
        }
        let Ok(servers): Result<Vec<Server>, _> = serde_json::from_str(&stdout) else {
            return McpList::Unavailable;
        };
        McpList::Servers(
            servers
                .into_iter()
                .filter(|s| s.enabled)
                .map(|s| s.name)
                .collect(),
        )
    };
    tokio::time::timeout(MCP_LIST_TIMEOUT, run)
        .await
        .unwrap_or(McpList::Unavailable)
}

/// [goat2_engine_api::EngineFactory::generate_text] for Codex.
pub async fn generate(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    request: TextGenerationRequest,
) -> Result<serde_json::Value, EngineError> {
    generate_with(options, target, request, false).await
}

/// [goat2_engine_api::EngineFactory::generate_text_isolated] for Codex: in an empty folder of its own, with the
/// arguments checked by [isolation_of_args] right before the prompt goes out.
pub async fn generate_isolated(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    request: TextGenerationRequest,
) -> Result<serde_json::Value, EngineError> {
    generate_with(options, target, request, true).await
}

async fn generate_with(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    request: TextGenerationRequest,
    isolated: bool,
) -> Result<serde_json::Value, EngineError> {
    let layout = instance_layout(options, Some(target));
    if let Some(layout) = &layout {
        materialize(layout).map_err(EngineError::StartFailed)?;
    }
    let redact = Redactor::for_layout(layout.as_ref());
    let timeout = request.timeout;
    tokio::time::timeout(
        timeout,
        run(options, target, layout.as_ref(), &redact, request, isolated),
    )
    .await
    .unwrap_or_else(|_| {
        Err(EngineError::Transport(
            "Codex CLI request timed out.".into(),
        ))
    })
}

async fn run(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    layout: Option<&crate::home_layout::HomeLayout>,
    redact: &Redactor,
    request: TextGenerationRequest,
    isolated: bool,
) -> Result<serde_json::Value, EngineError> {
    let instance = instance_options(options, target.launch.as_ref());
    let launch_args = launch_words(&instance, &request.cwd);
    if isolated && !launch_args_add_no_tool(&launch_args) {
        return Err(not_isolated("its launch arguments may add tools"));
    }
    let scratch_failed =
        |e| EngineError::StartFailed(format!("Failed to write a temporary file: {e}"));
    // v1 codexAppServerEnvironment, then the instance's CODEX_HOME (:513-516).
    let mut base = Launch::new(&instance.program)
        .without_host_identity()
        .without_unrelated_provider_credentials(&["OPENAI_API_KEY", "CODEX_API_KEY"]);
    let mut made = None;
    base.cwd = Some(if isolated {
        let scratch = Scratch::create().map_err(scratch_failed)?;
        work_folder(&made.insert(scratch).0)?
    } else {
        request.cwd.clone()
    });
    // v1 forceKillAfter: "1 second".
    base.kill_grace = Duration::from_secs(1);
    base.env_set.push((
        "CODEX_INTERNAL_ORIGINATOR_OVERRIDE".into(),
        crate::protocol::client::CODEX_ORIGINATOR.into(),
    ));
    base.env_set.extend(instance.env_set.iter().cloned());
    if let Some(home) = layout.and_then(crate::home_layout::HomeLayout::codex_home) {
        base.env_set
            .push(("CODEX_HOME".into(), home.as_os_str().to_owned()));
    }
    fence::set(&mut base, options, Some(target), Purpose::Text)
        .map_err(EngineError::StartFailed)?;
    let own_folder = match active() {
        Some(_) if matches!(base.fence, ProgramFence::Unfenced { .. }) => {
            // Agents write to the project folder, and the program would read its settings there.
            let made = tokio::task::spawn_blocking(|| HostFolder::new("goat2-codex-text-")).await;
            let made = made.map_err(std::io::Error::other).and_then(|made| made);
            let made = made
                .map_err(|e| EngineError::StartFailed(format!("Failed to make a folder: {e}")))?;
            base.cwd = Some(if isolated {
                work_folder(made.path())?
            } else {
                made.path().to_path_buf()
            });
            Some(made)
        }
        _ => None,
    };
    let exec_args = exec_launch_args(&launch_args);

    // Without a folder of its own it runs behind the fence, when there is one, and sees only an ordinary folder.
    let scratch = match &own_folder {
        Some(folder) => folder.path(),
        None => {
            let scratch = match made.take() {
                Some(scratch) => scratch,
                None => Scratch::create().map_err(scratch_failed)?,
            };
            &made.insert(scratch).0
        }
    };
    let schema_path = scratch.join("codex-schema.json");
    let output_path = scratch.join("codex-output.json");
    let schema = serde_json::to_vec(&request.output_schema).map_err(|e| {
        EngineError::StartFailed(format!("Failed to encode the output schema: {e}"))
    })?;
    std::fs::write(&schema_path, schema)
        .and_then(|_| std::fs::write(&output_path, b""))
        .map_err(|e| EngineError::StartFailed(format!("Failed to write a temporary file: {e}")))?;

    let effort = request
        .reasoning_effort
        .as_deref()
        .unwrap_or(DEFAULT_REASONING_EFFORT);
    let mut attempts = crate::program_fallback::ProgramAttempts::new(&base);
    let (status, stdout, stderr) = loop {
        let Some(candidate) = attempts.next() else {
            unreachable!("first attempt always exists")
        };
        let mcp = match enabled_mcp_servers(&candidate, &exec_args).await {
            McpList::Servers(servers) => servers,
            McpList::Unavailable if isolated => {
                return Err(not_isolated("it does not list its MCP servers"));
            }
            // An older CLI may lack mcp list. Only check its version on a failed
            // discovery with another candidate available, before writing any prompt.
            McpList::Unavailable
                if !attempts.skipped()
                    && (!attempts.has_more()
                        || matches!(
                            crate::probe::cli_version(
                                &instance,
                                &candidate.program,
                                &request.cwd,
                                None
                            )
                            .await,
                            Ok(Some(_))
                        )) =>
            {
                Vec::new()
            }
            failure => {
                let cause = match failure {
                    McpList::StartFailed(detail) => redact.diagnostic(&detail),
                    _ => "MCP discovery failed on fallback Codex".to_string(),
                };
                if crate::program_fallback::dependency_error(&cause).is_some() {
                    attempts.closed(Some(&cause));
                } else {
                    attempts.failed("could not start MCP discovery");
                }
                if attempts.has_more() {
                    continue;
                }
                return Err(EngineError::StartFailed(format!(
                    "Unable to start Codex for MCP discovery: {cause}.{}",
                    attempts.tried_suffix()
                )));
            }
        };
        let isolation = if isolated {
            Some(isolate(&instance, &candidate, &exec_args, scratch).await?)
        } else {
            None
        };
        let args = exec_command(&exec_args, &mcp, &request.model, effort, isolation.as_ref());
        if let Some(isolation) = &isolation {
            let private = candidate.cwd.as_deref() == Some(&scratch.join("work"));
            if !isolation_of_args(&args, &mcp, &isolation.features, private).is_tool_free() {
                return Err(not_isolated("its settings leave a tool on"));
            }
        }
        let mut launch = candidate;
        launch.args.extend(args.into_iter().map(OsString::from));
        launch.args.extend([
            OsString::from("--output-schema"),
            schema_path.clone().into_os_string(),
            OsString::from("--output-last-message"),
            output_path.clone().into_os_string(),
            OsString::from("-"),
        ]);

        let mut child = match ChildProcess::start(&launch).await {
            Ok(child) => child,
            Err(e) => {
                attempts.failed("could not start");
                if attempts.has_more() {
                    continue;
                }
                return Err(EngineError::StartFailed(redact.diagnostic(&format!(
                    "Failed to spawn Codex CLI process: {e}{}",
                    attempts.tried_suffix()
                ))));
            }
        };
        // Read concurrently while writing so a full output pipe cannot deadlock the child.
        let stdin = child.take_stdin();
        let stdout_pipe = child.take_stdout();
        let write = async {
            if let Some(mut stdin) = stdin {
                let _ = stdin.write_all(request.prompt.as_bytes()).await;
                let _ = stdin.shutdown().await;
            }
        };
        let (_, stdout) = tokio::join!(write, read_all(stdout_pipe));
        let status = child.wait().await;
        child.terminate_group().await;
        let stderr = child.stderr_tail();
        let status = status
            .ok_or_else(|| EngineError::Transport("Failed to read Codex CLI exit code".into()))?;
        if status.success() {
            attempts.started();
        }
        break (status, stdout, stderr);
    };
    if !status.success() {
        // Owner rule for this crate: Codex's stderr (which can echo the prompt or the answer) never
        // reaches an error; it goes scrubbed to the host's local diagnostics log and the error
        // names it by id (engine.rs diagnostic_ref, as session start and exit do). v1 put the
        // stderr in the message (CodexTextGeneration.ts:648-660).
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        let details = crate::engine::diagnostic_ref(
            options,
            redact,
            request
                .thread_id
                .as_ref()
                .map_or(target.instance_id.as_str(), |id| id.as_str()),
            "text_generation",
            detail,
        );
        let message = match status.code() {
            Some(code) => format!("Codex CLI command failed (status {code}){details}"),
            None => format!("Codex CLI command failed{details}"),
        };
        return Err(EngineError::Transport(message));
    }
    read_answer(&output_path)
}

fn read_answer(path: &Path) -> Result<serde_json::Value, EngineError> {
    let text = std::fs::read_to_string(path)
        .map_err(|_| EngineError::Transport("Failed to read Codex output file.".into()))?;
    serde_json::from_str(&text)
        .map_err(|_| EngineError::Transport("Codex returned invalid structured output.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codex may run behind the fence, which hides whatever has the name of a folder of GOAT's helpers.
    #[test]
    fn its_folder_has_no_name_that_the_fence_hides() {
        let scratch = Scratch::create().unwrap();
        let hidden = goat2_engine_api::vault_fence::host_folder_names();
        assert!(!hidden.is_empty());
        let own = scratch.0.to_str().unwrap();
        let is_hidden = |name: &PathBuf| own.starts_with(name.to_str().unwrap());
        assert!(!hidden.iter().any(is_hidden), "{own}");
    }

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn exec_keeps_v1s_launch_flags_and_drops_tool_feature_enables() {
        let args = s(&[
            "--config",
            "model=\"o3\"",
            "-ckey=1",
            "--profile",
            "work",
            "--oss",
            "--strict-config",
            "--local-provider",
            "lmstudio",
            "--enable",
            "plugins",
            "--enable=hooks",
            "--enable",
            "web_search",
            "--yolo",
            "--listen",
            "x",
        ]);
        assert_eq!(
            exec_launch_args(&args),
            s(&[
                "--config",
                "model=\"o3\"",
                "-c=key=1",
                "--profile",
                "work",
                "--oss",
                "--strict-config",
                "--local-provider",
                "lmstudio",
                "--enable",
                "web_search",
            ])
        );
        // mcp list takes neither --oss nor --local-provider, and keeps hooks enables.
        assert_eq!(
            mcp_list_launch_args(&s(&[
                "--oss",
                "--local-provider",
                "x",
                "--enable=hooks",
                "--enable",
                "apps"
            ])),
            s(&["--enable=hooks"])
        );
    }

    #[test]
    fn mcp_servers_are_turned_off_by_table_and_by_flag_where_codex_can_parse_the_name() {
        let names = s(&["github", "my.server"]);
        assert_eq!(
            mcp_servers_off(&names).unwrap(),
            r#"mcp_servers={"github"={enabled=false},"my.server"={enabled=false}}"#
        );
        assert_eq!(
            mcp_server_off_flags(&names),
            s(&["--config", "mcp_servers.github.enabled=false"])
        );
        assert_eq!(mcp_servers_off(&[]), None);
    }
}
