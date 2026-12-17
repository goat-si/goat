//! The mhc launch profile. mhc loads no TypeScript extension, so GOAT reaches it through mhc's own
//! launch flags instead of `pi-goat-mcp-extension.ts`: GOAT's MCP server and the thread's external
//! servers go in one private `--mcp-config` file, which keeps the bearer token out of argv, env and
//! `ps` output (the file is readable by the same user, so the agent's shell can still read it), the
//! runtime and plan modes map to `--permission-preset` and
//! `--permission`, and the subagent limit and the computer-use ban map to one `--exclude-tools`.

use super::LAUNCH_VALUE_OPTIONS;
use goat2_contracts::RuntimeMode;
use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

/// Options GOAT sets for mhc itself: a user value would replace GOAT's MCP servers or permissions,
/// and mhc rejects GOAT's TypeScript extension.
///
/// `--no-extensions`/`-ne` is not reserved: in mhc (main 8ff736e83) it drops only discovered user
/// extensions and the global-default shims (`diff`, `files`, `prompt-url-widget`, `tps`), never a
/// builtin such as `mcp` or `permission-system` (maho-cli `src/cli/default_extensions.rs:440-449`
/// `retain_no_extensions_factories`, `src/cli/user_extensions.rs:272-275`,
/// `src/cli/extension_registry.rs:22,29,74`). `--tools`/`-t` and `--no-tools`/`-nt` are not
/// reserved either: they are the user's explicit choice of tools, even though narrowing them also
/// withholds GOAT's tools.
const RESERVED_LAUNCH_OPTIONS: &[&str] = &[
    "--mcp-config",
    "--permission",
    "--permission-preset",
    "--extension",
    "-e",
];

/// mhc's delegation tools: maho-task `TOOL_NAMES`, maho-team `TOOL_NAMES`, `workpool` and
/// `workflow`. mhc withholds a tool whose name equals an `--exclude-tools` entry, and an entry
/// ending in `*` withholds every tool whose name starts with the part before it (maho-core
/// `agent_session.rs`, checked when a tool registers). GOAT still lists each name, so the list
/// says exactly what it closes and a later mhc tool that shares a prefix is not withheld unseen.
const DELEGATION_TOOLS: &[&str] = &[
    "task",
    "task_output",
    "task_list",
    "task_resume",
    "task_cancel",
    "task_send",
    "team_create",
    "team_members",
    "team_message",
    "team_wait",
    "team_stop",
    "team_task_create",
    "team_task_list",
    "team_task_get",
    "team_task_update",
    "workpool",
    "workflow",
];

/// mhc's gateway thread tools (maho-gateway `threads.rs` `THREAD_TOOL_NAMES`, same order): they
/// start, message, hand off to and steer other mhc sessions, so they are delegation too.
const THREAD_TOOLS: &[&str] = &[
    "thread_create",
    "thread_list",
    "thread_read",
    "thread_send",
    "thread_interrupt",
    "thread_close",
    "thread_handoff",
    "thread_rename",
    "thread_set_model",
    "thread_set_reasoning",
    "thread_archive",
    "thread_report",
    "thread_outbox",
    "thread_outbox_ack",
    "thread_answer",
    "thread_bind",
    "thread_bindings",
];

/// mhc's tool that schedules future mhc runs: maho-ext-schedule `SCHEDULE_PROMPT_TOOL`, whose due
/// jobs start `mhc -p --session <session> <message>` (maho-cli `schedule_delivery.rs`).
/// `schedule_wakeup` (maho-ext-loop) only re-enters the current session's `/loop`, so it stays.
const SCHEDULE_TOOLS: &[&str] = &["schedule_prompt"];

/// mhc's computer-use tools (maho-browser), always excluded: GOAT has no computer use for mhc.
const COMPUTER_TOOLS: &[&str] = &["computer", "computer_actions"];

/// Tools that run without a prompt in every mode. `goat_describe` only reads GOAT's catalog (as
/// `GOAT_MCP_READ_ONLY_ALLOWED_TOOLS` does for Claude); mhc names MCP tools `mcp_<server>_<tool>`.
/// `todo` only records the agent's task list in the session (maho-ext-todotools `tools_todo.rs`),
/// and `tool_search` only searches the deferred-tool catalog and activates nothing
/// (maho-ext-tool-search `tool.rs`); both are in mhc's `INTERNAL_PERMISSION_TOOLS`.
const ALLOW_RULES: &str = "mcp_goat_goat_describe=allow,todo=allow,tool_search=allow";

/// Ends the session instructions mhc gets. GOAT's shared instructions name the tools as GOAT
/// serves them (`goat_describe`, `goat_call`, `goat_<resource>_<verb>`); mhc lists MCP tools as
/// `mcp_<server>_<tool>` and GOAT's server here serves no per-path tools. It names the tools only
/// for when they are listed: a user `--tools`/`--no-tools` can withhold them (see
/// [RESERVED_LAUNCH_OPTIONS]).
pub(super) const GOAT_TOOL_NOTE: &str = "## GOAT tools in mhc
When your tool list has them, GOAT's tools are `mcp_goat_goat_describe` (for `goat_describe`), `mcp_goat_goat_call` (for `goat_call`) and `mcp_goat_goat_screen_run` (for `screen.run`). There are no `goat_<resource>_<verb>` tools: call every other path with `mcp_goat_goat_call` `{path,args}`.";

/// The `--append-system-prompt` value for mhc: the host's instructions, if any, then
/// [GOAT_TOOL_NOTE]. GOAT's MCP server is attached to every mhc session, so without host
/// instructions the note alone is the value.
pub(super) fn append_system_prompt(instructions: Option<&str>) -> String {
    match instructions {
        Some(instructions) => format!("{instructions}\n\n{GOAT_TOOL_NOTE}"),
        None => GOAT_TOOL_NOTE.to_owned(),
    }
}

/// Plan mode's denials: edits, shell and eval (mhc's `edit` permission covers edit, write,
/// apply_patch and multiedit). Other tools that change something are not denied: external MCP
/// tools, `mcp_goat_goat_call`, the delegation, thread and schedule tools, and `monitor` on a
/// path fall to `read-only`'s ask, so in plan mode the user is asked and can approve them. GOAT 2
/// runs with plan mode off (goat2-host-core `HostOptions::plan_mode_enabled` is false by default)
/// and no generic mark tells which tools change something, so there is no deny-all with an allowed
/// read set.
const PLAN_DENY_RULES: &str = "edit=deny,bash=deny,eval=deny,ast_grep_replace=deny";

/// Refuse launch arguments (already normalized by [super::resolve_launch_args]) that set an
/// option GOAT controls for mhc.
pub(super) fn reject_reserved_launch_args(args: &[String]) -> Result<(), String> {
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let option = arg.split_once('=').map_or(arg, |(option, _)| option);
        if RESERVED_LAUNCH_OPTIONS.contains(&option) {
            return Err(format!(
                "mhc launch argument '{option}' is controlled by GOAT and cannot be overridden."
            ));
        }
        index += if LAUNCH_VALUE_OPTIONS.contains(&arg) {
            2
        } else {
            1
        };
    }
    Ok(())
}

/// Take every `--exclude-tools`/`-xt` out of `args` and return the rest with one merged,
/// comma-separated list: the user's names, then the delegation, thread and schedule tools when
/// native subagents are off (`native_subagent_limit == Some(0)`), then the computer tools. mhc
/// keeps only the last `--exclude-tools` it is given, so GOAT emits exactly one.
pub(super) fn merge_exclude_tools(
    args: Vec<String>,
    native_subagent_limit: Option<u32>,
) -> (Vec<String>, String) {
    let mut rest = Vec::with_capacity(args.len());
    let mut excluded: Vec<String> = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--exclude-tools" || arg == "-xt" {
            if let Some(names) = args.next() {
                excluded.extend(
                    names
                        .split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned),
                );
            }
            continue;
        }
        let takes_value = LAUNCH_VALUE_OPTIONS.contains(&arg.as_str());
        rest.push(arg);
        if takes_value && let Some(value) = args.next() {
            rest.push(value);
        }
    }
    let delegation: &[&[&str]] = if native_subagent_limit == Some(0) {
        &[DELEGATION_TOOLS, THREAD_TOOLS, SCHEDULE_TOOLS]
    } else {
        &[]
    };
    for name in delegation.iter().copied().flatten().chain(COMPUTER_TOOLS) {
        if !excluded.iter().any(|existing| existing == name) {
            excluded.push((*name).to_owned());
        }
    }
    (rest, excluded.join(","))
}

/// `--permission-preset <preset> --permission <rules>` for a GOAT runtime mode. Plan mode is
/// read-only with [PLAN_DENY_RULES] whatever the runtime mode. mhc keeps only the last
/// `--permission` it is given, so the rules travel comma-separated in one flag.
///
/// Auto maps to `read-only`, as the Pi and OmO launches map it to approval-required. mhc's `auto`
/// preset is meant as the same mode (a policy approves project reads, edits and read-only commands
/// and asks for the rest: maho-ext-permission-system `src/auto_policy.rs:175` `decide_auto`), but
/// in mhc main 8ff736e83 only that file's tests call the policy: `auto` is `*=ask` plus
/// `credential_file=ask` (`src/config.rs:76`), so it would ask even for the reads `read-only`
/// allows.
pub(super) fn permission_args(runtime_mode: &RuntimeMode, plan: bool) -> [String; 4] {
    let preset = if plan {
        "read-only"
    } else {
        match runtime_mode {
            RuntimeMode::FullAccess => "full-access",
            RuntimeMode::AutoAcceptEdits => "accept-edits",
            // Everything except read/list/grep asks, as the Pi extension's approval policy did;
            // Auto too (see above).
            RuntimeMode::ApprovalRequired | RuntimeMode::Auto | RuntimeMode::Unknown(_) => {
                "read-only"
            }
        }
    };
    let rules = if plan {
        format!("{ALLOW_RULES},{PLAN_DENY_RULES}")
    } else {
        ALLOW_RULES.to_owned()
    };
    [
        "--permission-preset".into(),
        preset.into(),
        "--permission".into(),
        rules,
    ]
}

/// The `--mcp-config` document, in the server schema of mhc's `mcp.json`: GOAT's server as `goat`
/// (bearer token in a header, `goat_describe`/`goat_call` kept as direct tools even when the GOAT
/// catalog is large enough for mhc to route MCP tools through search) and each external server
/// under its provider name. A server named like GOAT's, an empty name, or a repeated name (ASCII
/// case-insensitive) is skipped, as the Pi extension skips them.
pub(super) fn mcp_config(goat: &McpEndpoint, external: &[ResolvedExternalMcpServer]) -> Value {
    let mut servers = Map::new();
    let mut seen = HashSet::from(["goat".to_owned()]);
    for server in external
        .iter()
        .filter(|server| !server.is_reserved_goat_name())
    {
        let name = server.provider_name.trim();
        if name.is_empty() || !seen.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let entry = match &server.transport {
            ExternalMcpTransport::Stdio { command, args, env } => {
                json!({"command": command, "args": args, "env": env})
            }
            ExternalMcpTransport::Http { url, headers } => json!({"url": url, "headers": headers}),
        };
        servers.insert(name.to_owned(), entry);
    }
    servers.insert(
        "goat".into(),
        json!({
            "url": goat.url,
            "headers": {"Authorization": format!("Bearer {}", goat.bearer_token)},
            "directTools": ["goat_describe", "goat_call"],
        }),
    );
    json!({"mcpServers": servers})
}
