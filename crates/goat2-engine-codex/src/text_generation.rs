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
use goat2_engine_api::{EngineError, ProviderTarget, TextGenerationRequest};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::engine::fence::{self, Purpose};
use crate::engine::{CodexEngineOptions, instance_layout, instance_options, materialize};
use crate::home_layout::Redactor;
use crate::process::{ChildProcess, Launch};

/// v1 `DEFAULT_TEXT_GENERATION_REASONING_EFFORT` (packages/contracts/src/model.ts:137).
pub const DEFAULT_REASONING_EFFORT: &str = "low";
/// v1 `CODEX_MCP_LIST_TIMEOUT_MS` (CodexTextGeneration.ts:80).
const MCP_LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// v1 reads at most 8 MiB of a process's output (CodexTextGeneration.ts `readStreamAsString`).
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
/// v1 `CODEX_NO_PLUGIN_ARGS` (:83-90): trailing overrides, because `--disable` loses to a user's
/// `-c` flags; Codex also reads the legacy connectors key for apps.
const NO_PLUGIN_ARGS: [&str; 6] = [
    "--config",
    "features.connectors=false",
    "--config",
    "features.plugins=false",
    "--config",
    "features.apps=false",
];

/// v1 `filterLaunchArgs` (provider/codexLaunchArgs.ts:29-50): the launch arguments `codex exec`
/// (`exec` true) or `codex mcp list` take: config, feature and profile flags with their values,
/// and for exec also `--strict-config`, `--oss` and `--local-provider`.
fn filter_launch_args(args: &[String], exec: bool) -> Vec<String> {
    const VALUE_FLAGS: [&str; 6] = ["--config", "-c", "--enable", "--disable", "--profile", "-p"];
    const INLINE: [&str; 6] = [
        "--config=",
        "-c=",
        "--enable=",
        "--disable=",
        "--profile=",
        "-p=",
    ];
    let mut kept = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let raw = &args[index];
        // v1 /^(-[cp])(?=[^=])/ -> "$1=": "-ckey=v" reads as "-c=key=v".
        let arg = match raw.strip_prefix("-c").or_else(|| raw.strip_prefix("-p")) {
            Some(rest) if !rest.is_empty() && !rest.starts_with('=') && !raw.starts_with("--") => {
                format!("{}={rest}", &raw[..2])
            }
            _ => raw.clone(),
        };
        if exec && (arg == "--strict-config" || arg == "--oss") {
            kept.push(arg);
        } else if VALUE_FLAGS.contains(&arg.as_str()) || (exec && arg == "--local-provider") {
            if let Some(value) = args.get(index + 1).filter(|v| !v.starts_with('-')) {
                kept.extend([arg, value.clone()]);
                index += 1;
            }
        } else if INLINE.iter().any(|p| arg.starts_with(p))
            || (exec && arg.starts_with("--local-provider="))
        {
            kept.push(arg);
        }
        index += 1;
    }
    kept
}

/// v1 `omitFeatureEnables` (:58-64): drops `--enable <feature>` / `--enable=<feature>` for `features`.
fn omit_feature_enables(args: &[String], features: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if let Some(feature) = arg.strip_prefix("--enable=") {
            if !features.contains(&feature) {
                out.push(arg.clone());
            }
        } else if arg == "--enable"
            && args
                .get(index + 1)
                .is_some_and(|f| features.contains(&f.as_str()))
        {
            index += 1;
        } else {
            out.push(arg.clone());
        }
        index += 1;
    }
    out
}

const MCP_DISABLED_FEATURES: [&str; 3] = ["apps", "connectors", "plugins"];
const EXEC_DISABLED_FEATURES: [&str; 5] = ["apps", "connectors", "plugins", "hooks", "codex_hooks"];

/// v1 `codexExecLaunchArgs` (:66-69).
pub fn exec_launch_args(launch_args: &[String]) -> Vec<String> {
    omit_feature_enables(
        &filter_launch_args(launch_args, true),
        &EXEC_DISABLED_FEATURES,
    )
}

/// v1 `codexMcpListLaunchArgs` (:71-72).
pub fn mcp_list_launch_args(args: &[String]) -> Vec<String> {
    omit_feature_enables(&filter_launch_args(args, false), &MCP_DISABLED_FEATURES)
}

/// v1 `codexMcpServersOff` (:96-101): `mcp_servers={}` merges instead of replacing, so each
/// named entry is disabled; names are quoted (dotted names).
fn mcp_servers_off(names: &[String]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let entries: Vec<String> = names
        .iter()
        .map(|name| {
            format!(
                "{}={{enabled=false}}",
                serde_json::to_string(name).unwrap_or_default()
            )
        })
        .collect();
    Some(format!("mcp_servers={{{}}}", entries.join(",")))
}

/// v1 `codexMcpServerOffFlags` (:103-106): Codex splits -c keys at the first "=" and on every
/// dot, so only names without either take a dotted flag.
fn mcp_server_off_flags(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|name| !name.contains('.') && !name.contains('='))
        .flat_map(|name| {
            [
                "--config".to_owned(),
                format!("mcp_servers.{name}.enabled=false"),
            ]
        })
        .collect()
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
    let layout = instance_layout(options, Some(target));
    if let Some(layout) = &layout {
        materialize(layout).map_err(EngineError::StartFailed)?;
    }
    let redact = Redactor::for_layout(layout.as_ref());
    let timeout = request.timeout;
    tokio::time::timeout(
        timeout,
        run(options, target, layout.as_ref(), &redact, request),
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
) -> Result<serde_json::Value, EngineError> {
    let instance = instance_options(options, target.launch.as_ref());
    // v1 codexAppServerEnvironment, then the instance's CODEX_HOME (:513-516).
    let mut base = Launch::new(&instance.program)
        .without_host_identity()
        .without_unrelated_provider_credentials(&["OPENAI_API_KEY", "CODEX_API_KEY"]);
    base.cwd = Some(request.cwd.clone());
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
            base.cwd = Some(made.path().to_path_buf());
            Some(made)
        }
        _ => None,
    };
    let launch_args: Vec<String> =
        crate::launch_control::config_form(&instance.extra_args, &request.cwd)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
    let exec_args = exec_launch_args(&launch_args);
    // A launch-arg mcp_servers={...} table replaces ours and can re-enable dotted names (:578).
    let sets_mcp_table = exec_args.iter().any(|a| {
        a.find("mcp_servers")
            .is_some_and(|i| a[i + "mcp_servers".len()..].trim_start().starts_with('='))
    });

    // Without a folder of its own it runs behind the fence, when there is one, and sees only an ordinary folder.
    let made;
    let scratch = match &own_folder {
        Some(folder) => folder.path(),
        None => {
            made = Scratch::create().map_err(|e| {
                EngineError::StartFailed(format!("Failed to write a temporary file: {e}"))
            })?;
            &made.0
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
        let mcp_off = mcp_servers_off(&mcp);
        let mut args: Vec<String> = vec!["exec".into()];
        // Before launch args: a later table would replace servers their -c flags define.
        if let Some(off) = &mcp_off {
            args.extend(["--config".into(), off.clone()]);
        }
        args.extend(exec_args.iter().cloned());
        args.extend(NO_PLUGIN_ARGS.iter().map(|a| a.to_string()));
        if let (Some(off), true) = (&mcp_off, sets_mcp_table) {
            args.extend(["--config".into(), off.clone()]);
        }
        // After launch args, so a launch arg's enabled=true cannot turn a server back on.
        args.extend(mcp_server_off_flags(&mcp));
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
        args.push(request.model.clone());
        args.extend([
            "--config".into(),
            format!("model_reasoning_effort=\"{effort}\""),
        ]);
        args.extend(
            [
                "--config",
                "features.codex_hooks=false",
                "--config",
                "features.hooks=false",
            ]
            .map(String::from),
        );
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
