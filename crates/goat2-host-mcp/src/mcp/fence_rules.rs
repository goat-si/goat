//! What a tool may do for an agent behind the Vault fence.
//!
//! GOAT itself runs without the fence, so nothing here may start a program, move a window or give work to an agent that is not
//! behind it too. Every tool that changes something has a rule. One without a rule is refused.

use goat2_engine_api::vault_fence::is_fenced;
use serde_json::Value;

use super::api::{Caller, ErrorCode, McpHost, SurfaceResult};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rule {
    /// It stays inside: files go through the guard, programs run behind the fence, or a person decides.
    Allow,
    /// It gives work to a thread, which has to run behind the fence as well.
    Target,
    /// What the agent loses, for its message.
    Refuse(&'static str),
}

const TERMINAL: &str = "GOAT's terminals run without it";
const ACCOUNTS: &str = "only a person changes the accounts and programs of providers";
const SETTINGS: &str = "only a person changes these settings";
const MACHINES: &str = "it acts on other machines";
const LATER: &str = "what it starts later could run without it";
const DESKTOP: &str = "apps and phones are not behind it";
const NOT_FENCED: &str = "the other thread does not run behind it";
const APPS: &str = "the programs and servers of apps are not behind it";

fn rule(path: &str) -> Option<Rule> {
    use Rule::{Allow, Refuse, Target};
    let (group, name) = path.split_once('.')?;
    Some(match (group, name) {
        ("terminal", "clear" | "close") => Allow,
        ("terminal", _) => Refuse(TERMINAL),
        // They run in terminals.
        ("server", "stop" | "stop_all") => Allow,
        ("server", _) => Refuse(TERMINAL),
        ("provider", _) => Refuse(ACCOUNTS),
        ("connector", "ask_owner_share") => Allow,
        ("connector", _) => Refuse(ACCOUNTS),
        ("environment" | "skill" | "control", _) => Refuse(SETTINGS),
        ("bot", "create" | "update") => Refuse(SETTINGS),
        ("bot", "cancel_wait" | "notes_change" | "proactive_update" | "propose" | "wait_until") => {
            Allow
        }
        ("machine", "color_set" | "hide" | "unhide") => Allow,
        ("machine" | "pen" | "ssh", _) => Refuse(MACHINES),
        ("cloud", "stop") => Allow,
        ("cloud", _) => Refuse(MACHINES),
        ("schedule", "delete") => Allow,
        ("schedule" | "workflow", _) => Refuse(LATER),
        ("device", "close") => Allow,
        ("device" | "computer_use", _) => Refuse(DESKTOP),
        ("thread", "set_model") => Refuse("the thread could then run without it"),
        (
            "thread",
            "send" | "send_attachments" | "resend" | "merge_back" | "fork" | "pre_compact_fork"
            | "side_chat.create",
        ) => Target,
        ("mailbox", "send") => Target,
        ("queue", "edit" | "promote_to_steer" | "resume") => Target,
        ("queued_run", "start") | ("goal", "resume") => Target,
        ("pending_request", "respond") | ("decision", "answer") => Target,
        // The new thread asks for the fence itself when it starts (goat2_host_core::core::session_fence).
        ("thread", "start" | "launch") | ("task", "create") | ("thread_group", "spawn") => Allow,
        (
            "thread",
            "delete" | "delete_finished" | "force_stop" | "interrupt" | "organize"
            | "report_result" | "stop" | "unwatch",
        ) => Allow,
        ("thread_group", "create" | "delete" | "update") => Allow,
        ("mailbox", "close" | "register") => Allow,
        // Names for the threads of an outside client, and their end.
        ("job", "create" | "stop_running") => Allow,
        ("queue", "cancel" | "hold" | "reorder") => Allow,
        ("goat_apps", _) => Refuse(APPS),
        (
            "appearance" | "artifact" | "attachment" | "board" | "browser" | "code" | "decision"
            | "discord"
            | "goal" | "handoff" | "html" | "media" | "memory" | "operation" | "origin"
            | "pending_request" | "process" | "project" | "pull_request" | "request"
            | "review_findings" | "screen" | "secret" | "slack" | "storage" | "surface" | "task"
            | "telegram" | "user" | "workspace" | "worktree",
            _,
        ) => Allow,
        _ => return None,
    })
}

/// Tools that read files of the machine they run on.
const READS_FILES: &[&str] = &[
    "repo.map",
    "thread.diff",
    "workspace.list",
    "workspace.read",
    "workspace.search",
];

fn names_a_machine(args: &Value) -> bool {
    let names = |value: Option<&Value>| match value {
        None | Some(Value::Null) => false,
        Some(Value::String(name)) => !matches!(name.trim(), "" | "local"),
        Some(_) => true,
    };
    let target = args.get("target");
    names(args.get("host"))
        || names(args.get("machine"))
        || names(target.and_then(|target| target.get("host")))
}

/// The threads that a call gives work to, without the caller itself.
fn targets_of(caller: &Caller, path: &str, args: &Value) -> Vec<String> {
    let names = ["threadId", "peerId", "continueFrom", "targetThreadId"];
    let mut targets: Vec<String> = (names.into_iter())
        .filter_map(|name| args.get(name)?.as_str())
        .map(str::to_owned)
        .collect();
    // An answer goes into the turn of the thread that asked.
    let decision = args.get("id").filter(|_| path == "decision.answer");
    let asked = decision.and_then(|id| goat2_host_ports::bot::decisions::parse_id(id.as_str()?));
    targets.extend(asked.map(|(thread, _)| thread.to_string()));
    targets.retain(|thread| thread != caller.thread_id.as_str());
    targets
}

/// Err when the calling agent runs behind the fence and this call would do something for it outside.
#[allow(clippy::result_large_err)] // reason: the SurfaceResult goes back to the MCP caller unchanged
pub(super) async fn check(
    host: &dyn McpHost,
    caller: &Caller,
    path: &str,
    entry: &Value,
    args: &Value,
) -> Result<(), SurfaceResult> {
    if !is_fenced(caller.thread_id.as_str()) {
        return Ok(());
    }
    check_call(host, caller, path, entry, args).await?;
    // Each of them is a call of task.create, and the tool makes them itself.
    let tasks = args.get("tasks").and_then(Value::as_array);
    if path == "thread_group.spawn"
        && let Some(tasks) = tasks
    {
        for task in tasks {
            check_call(host, caller, "task.create", entry, task).await?;
        }
    }
    Ok(())
}

#[allow(clippy::result_large_err)] // reason: as for check
async fn check_call(
    host: &dyn McpHost,
    caller: &Caller,
    path: &str,
    entry: &Value,
    args: &Value,
) -> Result<(), SurfaceResult> {
    let changes = entry["effect"].as_str() != Some("read");
    let refused = |why: &str| Err(refusal(path, why));
    if (changes || READS_FILES.contains(&path)) && names_a_machine(args) {
        return refused(MACHINES);
    }
    if !changes {
        return Ok(());
    }
    match rule(path) {
        // The next turn of a child that is there already runs as that child does.
        Some(Rule::Allow) if args.get("continueFrom").is_none_or(Value::is_null) => {}
        Some(Rule::Refuse(why)) => return refused(why),
        None => return refused("nobody has decided yet whether it is safe there"),
        Some(Rule::Allow | Rule::Target) => {
            for thread in targets_of(caller, path, args) {
                if !host.thread_runs_fenced(&thread).await {
                    return refused(NOT_FENCED);
                }
            }
        }
    }
    if path == "pending_request.respond" && args.get("threadId").is_none_or(Value::is_null) {
        return refused("threadId has to say whose question it is");
    }
    // The link says that a fenced agent made the thread, which decides how it starts.
    if path == "thread.launch" && args.get("linked").and_then(Value::as_bool) == Some(false) {
        return refused(
            "nobody would know that such an agent started the thread. Leave out linked",
        );
    }
    if path == "thread.organize" && args.get("action").and_then(Value::as_str) == Some("detach") {
        return refused("the thread would no longer be known as one that such an agent started");
    }
    // A folder of its choice would be made and filled by GOAT.
    if path == "project.clone" && args.get("targetDir").is_some_and(|dir| !dir.is_null()) {
        return refused("GOAT chooses the folder for a clone there. Leave out targetDir");
    }
    Ok(())
}

fn refusal(path: &str, why: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "vault_fence",
        format!(
            "{path} does not work here, because this agent runs behind the Vault fence and {why}."
        ),
        false,
    )
}
