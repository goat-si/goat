//! Human rendering for config, MCP, bot, secret, schedule, SSH, channel, usage and slot results.

use super::*;

pub(super) fn render_config_human(value: &Value, cmd: &ConfigCommand) -> Option<String> {
    match cmd {
        ConfigCommand::Keys => {
            let keys = value.get("keys").and_then(Value::as_array)?;
            if keys.is_empty() {
                return Some("No setting keys found.".to_owned());
            }
            let mut lines = Vec::with_capacity(keys.len() + 1);
            lines.push("KEY\tTYPE\tSCOPE\tDESCRIPTION".to_owned());
            for entry in keys {
                let key = entry.get("key").and_then(Value::as_str).unwrap_or("-");
                let ty = entry.get("type").and_then(Value::as_str).unwrap_or("-");
                let scope = entry.get("scope").and_then(Value::as_str).unwrap_or("-");
                let desc = entry
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                lines.push(format!("{key}\t{ty}\t{scope}\t{desc}"));
            }
            Some(lines.join("\n"))
        }
        ConfigCommand::Export => {
            let settings = value.get("settings")?;
            Some(serde_json::to_string_pretty(settings).unwrap_or_else(|_| settings.to_string()))
        }
    }
}

pub(super) fn render_mcp_human(value: &Value, cmd: &McpCommand) -> Option<String> {
    match cmd {
        McpCommand::List => {
            let servers = value.get("servers").and_then(Value::as_array)?;
            if servers.is_empty() {
                return Some("No MCP servers configured.".to_owned());
            }
            let mut lines = Vec::with_capacity(servers.len() + 1);
            lines.push("NAME\tTRANSPORT\tSTATE\tTARGET\tSECRETS".to_owned());
            for server in servers {
                let name = server.get("name").and_then(Value::as_str).unwrap_or("-");
                let transport = server
                    .get("transport")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let state = if server
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    "enabled"
                } else {
                    "disabled"
                };
                let target = server
                    .get("command")
                    .or_else(|| server.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let secret_count = server
                    .get("envKeys")
                    .or_else(|| server.get("headerKeys"))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                lines.push(format!(
                    "{name}\t{transport}\t{state}\t{target}\t{secret_count}"
                ));
            }
            Some(lines.join("\n"))
        }
        McpCommand::Get { .. } => {
            let server = value.get("server")?;
            let name = value
                .get("name")
                .or_else(|| server.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("-");
            let transport = server
                .get("transport")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let state = if server
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "enabled"
            } else {
                "disabled"
            };
            let mut lines = vec![
                format!("MCP server: {name}"),
                format!("Transport: {transport}"),
                format!("State: {state}"),
            ];
            if let Some(cmd_str) = server.get("command").and_then(Value::as_str) {
                lines.push(format!("Command: {cmd_str}"));
            }
            if let Some(args) = server.get("args").and_then(Value::as_array)
                && !args.is_empty()
            {
                let rendered: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
                lines.push(format!("Args: {}", rendered.join(" ")));
            }
            if let Some(url) = server.get("url").and_then(Value::as_str) {
                lines.push(format!("URL: {url}"));
            }
            if let Some(env_keys) = server.get("envKeys").and_then(Value::as_array)
                && !env_keys.is_empty()
            {
                let keys: Vec<&str> = env_keys.iter().filter_map(Value::as_str).collect();
                lines.push(format!("Env keys: {}", keys.join(", ")));
            }
            if let Some(header_keys) = server.get("headerKeys").and_then(Value::as_array)
                && !header_keys.is_empty()
            {
                let keys: Vec<&str> = header_keys.iter().filter_map(Value::as_str).collect();
                lines.push(format!("Header keys: {}", keys.join(", ")));
            }
            Some(lines.join("\n"))
        }
        McpCommand::AddStdio { .. } | McpCommand::AddHttp { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            let server = value.get("server");
            let transport = server
                .and_then(|s| s.get("transport"))
                .and_then(Value::as_str)
                .unwrap_or("mcp");
            let state = if server
                .and_then(|s| s.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                "enabled"
            } else {
                "disabled"
            };
            Some(format!(
                "Configured MCP server {name} ({transport}, {state})."
            ))
        }
        McpCommand::Enable { .. } | McpCommand::Disable { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            let enabled = value.get("enabled").and_then(Value::as_bool)?;
            let state = if enabled { "enabled" } else { "disabled" };
            Some(format!("MCP server {name} {state}."))
        }
        McpCommand::Remove { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            Some(format!("Removed MCP server {name}."))
        }
    }
}

pub(super) fn format_bot_model(bot: &Value) -> String {
    let Some(sel) = bot.get("defaultModelSelection") else {
        return "-".to_owned();
    };
    let provider = sel.get("instanceId").and_then(Value::as_str).unwrap_or("-");
    let model = sel.get("model").and_then(Value::as_str).unwrap_or("-");
    format!("{provider}/{model}")
}

pub(super) fn render_bot_human(value: &Value, cmd: &BotCommand) -> Option<String> {
    match cmd {
        BotCommand::List => {
            let bots = value.get("bots").and_then(Value::as_array)?;
            if bots.is_empty() {
                return Some("No bots found.".to_owned());
            }
            let mut lines = Vec::with_capacity(bots.len() + 1);
            lines.push("BOT_ID\tNAME\tROLE\tMODEL".to_owned());
            for bot in bots {
                let id = bot.get("botId").and_then(Value::as_str).unwrap_or("-");
                let name = bot.get("name").and_then(Value::as_str).unwrap_or("-");
                let role = bot.get("role").and_then(Value::as_str).unwrap_or("-");
                let model = format_bot_model(bot);
                lines.push(format!("{id}\t{name}\t{role}\t{model}"));
            }
            Some(lines.join("\n"))
        }
        BotCommand::Get { .. } => {
            let bot = value.get("bot")?;
            let id = bot.get("botId").and_then(Value::as_str).unwrap_or("-");
            let name = bot.get("name").and_then(Value::as_str).unwrap_or("-");
            let role = bot.get("role").and_then(Value::as_str).unwrap_or("-");
            let thread_id = bot
                .get("sessionThreadId")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let model = format_bot_model(bot);
            let mut lines = vec![
                format!("Bot: {name} ({id})"),
                format!("Role: {role}"),
                format!("Model: {model}"),
                format!("Session thread: {thread_id}"),
            ];
            if let Some(instructions) = bot.get("instructions").and_then(Value::as_str)
                && !instructions.is_empty()
            {
                lines.push(format!("Instructions: {instructions}"));
            }
            Some(lines.join("\n"))
        }
        BotCommand::Create { .. } => {
            let bot = value.get("bot")?;
            let id = bot.get("botId").and_then(Value::as_str).unwrap_or("-");
            let name = bot.get("name").and_then(Value::as_str).unwrap_or("-");
            let model = format_bot_model(bot);
            Some(format!("Created bot {name} ({id}, model: {model})."))
        }
        BotCommand::Update { .. } => {
            if let Some(bot) = value.get("bot") {
                let id = bot.get("botId").and_then(Value::as_str).unwrap_or("-");
                let name = bot.get("name").and_then(Value::as_str).unwrap_or("-");
                return Some(format!("Updated bot {name} ({id})."));
            }
            let id = value.get("botId").and_then(Value::as_str)?;
            Some(format!("Updated bot {id}."))
        }
    }
}

pub(super) fn render_secret_human(value: &Value, cmd: &SecretCommand) -> Option<String> {
    match cmd {
        SecretCommand::List => {
            let secrets = value.get("secrets").and_then(Value::as_array)?;
            if secrets.is_empty() {
                return Some("No secrets stored.".to_owned());
            }
            let mut lines = Vec::with_capacity(secrets.len() + 1);
            lines.push("NAME\tSTATE".to_owned());
            for entry in secrets {
                let name = entry.get("name").and_then(Value::as_str).unwrap_or("-");
                let state = if entry.get("set").and_then(Value::as_bool).unwrap_or(true) {
                    "set"
                } else {
                    "unset"
                };
                lines.push(format!("{name}\t{state}"));
            }
            Some(lines.join("\n"))
        }
        SecretCommand::Set { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            Some(format!("Stored secret {name}."))
        }
        SecretCommand::Delete { .. } => {
            let name = value.get("name").and_then(Value::as_str)?;
            Some(format!("Deleted secret {name}."))
        }
        SecretCommand::Discover { .. } => {
            let items = value.get("items").and_then(Value::as_array)?;
            if items.is_empty() {
                return Some("1Password lists no items here.".to_owned());
            }
            let text = |item: &Value, key: &str| {
                item.get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("-")
                    .to_owned()
            };
            let mut lines = vec!["TITLE\tVAULT\tSUGGESTED NAME\tREFERENCE".to_owned()];
            lines.extend(items.iter().map(|item| {
                ["title", "vault", "suggestedName", "reference"]
                    .map(|key| text(item, key))
                    .join("\t")
            }));
            if value.get("truncated").and_then(Value::as_bool) == Some(true) {
                lines.push("There are more items. Name a vault with --vault.".to_owned());
            }
            lines.push("Nothing was read or saved. To use an item, add its reference to a project's secrets.".to_owned());
            Some(lines.join("\n"))
        }
    }
}

pub(super) fn render_schedule_human(value: &Value, cmd: &ScheduleCommand) -> Option<String> {
    match cmd {
        ScheduleCommand::List => {
            let tasks = value.get("tasks").and_then(Value::as_array)?;
            if tasks.is_empty() {
                return Some("No scheduled tasks found.".to_owned());
            }
            let mut lines = Vec::with_capacity(tasks.len() + 1);
            lines.push("ID\tTITLE\tSTATE\tTYPE\tLAST_RUN\tNEXT_RUN".to_owned());
            for task in tasks {
                let id = task
                    .get("scheduledTaskId")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let title = task.get("title").and_then(Value::as_str).unwrap_or("-");
                let state = if task
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    "enabled"
                } else {
                    "disabled"
                };
                let kind = task
                    .get("schedule")
                    .and_then(|s| s.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let last_status = task
                    .get("lastRunStatus")
                    .and_then(Value::as_str)
                    .unwrap_or("never");
                let next_run = task.get("nextRunAt").and_then(Value::as_str).unwrap_or("-");
                lines.push(format!(
                    "{id}\t{title}\t{state}\t{kind}\t{last_status}\t{next_run}"
                ));
            }
            Some(lines.join("\n"))
        }
        ScheduleCommand::Status => {
            let host_running = value
                .get("hostRunning")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let total = value.get("total").and_then(Value::as_u64)?;
            let enabled = value.get("enabled").and_then(Value::as_u64).unwrap_or(0);
            let disabled = value.get("disabled").and_then(Value::as_u64).unwrap_or(0);
            let running = value.get("running").and_then(Value::as_u64).unwrap_or(0);
            let succeeded = value.get("succeeded").and_then(Value::as_u64).unwrap_or(0);
            let failed = value.get("failed").and_then(Value::as_u64).unwrap_or(0);
            let never_run = value.get("neverRun").and_then(Value::as_u64).unwrap_or(0);
            let host_label = if host_running { "running" } else { "stopped" };

            let next_line = match (
                value.get("nextRunAt").and_then(Value::as_str),
                value.get("nextTaskId").and_then(Value::as_str),
            ) {
                (Some(at), Some(id)) => format!("Next run: {at} ({id})"),
                (Some(at), None) => format!("Next run: {at}"),
                _ => "Next run: none".to_owned(),
            };
            Some(
                [
                    format!(
                        "Schedule status: host={host_label} | total={total} (enabled={enabled}, disabled={disabled})"
                    ),
                    format!(
                        "Runs: running={running}, succeeded={succeeded}, failed={failed}, never={never_run}"
                    ),
                    next_line,
                ]
                .join("\n"),
            )
        }
        ScheduleCommand::Run { .. } => {
            let id = value.get("taskId").and_then(Value::as_str)?;
            let next_run = value
                .get("nextRunAt")
                .and_then(Value::as_str)
                .unwrap_or("now");
            Some(format!(
                "Queued scheduled task {id} for dispatch (nextRunAt: {next_run})."
            ))
        }
        ScheduleCommand::Delete { .. } => {
            let id = value.get("taskId").and_then(Value::as_str)?;
            Some(format!("Deleted scheduled task {id}."))
        }
    }
}

pub(super) fn render_ssh_human(value: &Value, cmd: &SshCommand) -> Option<String> {
    match cmd {
        SshCommand::Hosts => return render_ssh_targets_human(value),
        SshCommand::Add { .. } => return render_ssh_connected_human(value),
        SshCommand::Forget { .. } => {
            let alias = value.get("alias").and_then(Value::as_str)?;
            return Some(if value.get("removed").and_then(Value::as_bool)? {
                format!("Forgot {alias}: removed its alias and pinned host key.")
            } else {
                format!("GOAT had nothing to forget for {alias}.")
            });
        }
        SshCommand::List | SshCommand::Status { .. } => {}
    }
    let hosts = value.get("hosts").and_then(Value::as_array)?;
    let mut lines: Vec<String> = Vec::new();
    if matches!(cmd, SshCommand::Status { .. })
        && let (Some(reachable), Some(total)) = (
            value.get("reachable").and_then(Value::as_u64),
            value.get("total").and_then(Value::as_u64),
        )
    {
        lines.push(format!("Hosts: {reachable}/{total} reachable"));
    }

    if hosts.is_empty() {
        lines.push("No remote hosts found.".to_owned());
    } else {
        lines.push("HOST\tNAME\tSTATE\tREACHABLE".to_owned());
        for host in hosts {
            let id = host.get("host").and_then(Value::as_str).unwrap_or("-");
            let name = host.get("name").and_then(Value::as_str).unwrap_or("-");
            let state = host
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let reachable = if host
                .get("reachable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "yes"
            } else {
                "no"
            };
            lines.push(format!("{id}\t{name}\t{state}\t{reachable}"));
        }
    }

    if let Some(alerts) = value.get("alerts").and_then(Value::as_array) {
        for alert in alerts {
            let kind = alert.get("kind").and_then(Value::as_str).unwrap_or("alert");
            let node = alert
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .unwrap_or("-");
            let label = alert.get("label").and_then(Value::as_str).unwrap_or("");
            let detail = alert.get("detail").and_then(Value::as_str).unwrap_or("");
            lines.push(format!("Alert [{kind}] {node}: {label} - {detail}"));
        }
    }

    Some(lines.join("\n"))
}

/// `goat2 ssh hosts`: one target per line with where it came from.
pub(super) fn render_ssh_targets_human(value: &Value) -> Option<String> {
    let hosts = value.get("hosts").and_then(Value::as_array)?;
    if hosts.is_empty() {
        return Some(
            "No SSH hosts found in ~/.ssh/config, Pen, GOAT's own aliases or ~/.ssh/known_hosts. Add one by address: goat2 ssh add user@host[:port]".to_owned(),
        );
    }
    let mut lines = vec!["TARGET\tSOURCE".to_owned()];
    for host in hosts {
        let target = host.get("target").and_then(Value::as_str)?;
        let source = host.get("source").and_then(Value::as_str).unwrap_or("-");
        lines.push(format!("{target}\t{source}"));
    }
    Some(lines.join("\n"))
}

/// `goat2 ssh add` once the machine joined.
pub(super) fn render_ssh_connected_human(value: &Value) -> Option<String> {
    let target = value.get("target").and_then(Value::as_str)?;
    let machine = value.get("machine")?;
    let name = machine.get("name").and_then(Value::as_str).unwrap_or("-");
    let node = machine.get("nodeId").and_then(Value::as_str).unwrap_or("-");
    let via = match value.get("alias").and_then(Value::as_str) {
        Some(alias) if alias != target => format!(" ({alias})"),
        _ => String::new(),
    };
    let mut text = format!("Connected {target}{via}: {name} ({node}) joined this fleet.");
    if let Some(prepare) = value.get("prepare") {
        let field = |k: &str| prepare.get(k).and_then(Value::as_str);
        if let (Some(version), Some(os), Some(arch)) =
            (field("version"), field("os"), field("arch"))
        {
            text.push_str(&format!("\nGOAT {version} runs there ({os}/{arch})."));
        }
    }
    Some(text)
}

pub(super) fn render_channel_human(value: &Value, cmd: &ChannelCommand) -> Option<String> {
    match cmd {
        ChannelCommand::List => {
            let channels = value.get("channels").and_then(Value::as_array)?;
            let alerts_policy = value
                .get("alertsPolicy")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let external_mcp = value
                .get("externalMcpCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let phones_label = if value
                .get("phonesAvailable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "available"
            } else {
                "unavailable"
            };

            let mut lines = vec![format!(
                "Alerts policy: {alerts_policy} | External MCP servers: {external_mcp} | Phones: {phones_label}"
            )];
            if channels.is_empty() {
                lines.push("No channels found.".to_owned());
            } else {
                lines.push("KIND\tID\tNAME\tSTATUS".to_owned());
                for ch in channels {
                    let kind = ch.get("kind").and_then(Value::as_str).unwrap_or("-");
                    let id = ch.get("id").and_then(Value::as_str).unwrap_or("-");
                    let name = ch.get("name").and_then(Value::as_str).unwrap_or("-");
                    let status = ch.get("status").and_then(Value::as_str).unwrap_or("-");
                    lines.push(format!("{kind}\t{id}\t{name}\t{status}"));
                }
            }
            Some(lines.join("\n"))
        }
        ChannelCommand::Status => {
            let alerts_policy = value.get("alertsPolicy").and_then(Value::as_str)?;
            let bot_count = value.get("botCount").and_then(Value::as_u64).unwrap_or(0);
            let phones_available = value
                .get("phonesAvailable")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let phones_total = value
                .get("phonesTotal")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let phones_connected = value
                .get("phonesConnected")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let recent_attention = value
                .get("recentAttentionCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let external_mcp = value
                .get("externalMcpCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let host_pressure = value
                .get("hostPressure")
                .and_then(|p| {
                    p.as_str()
                        .or_else(|| p.get("level").and_then(Value::as_str))
                })
                .unwrap_or("unknown");
            let phones_state = if phones_available {
                "available"
            } else {
                "unavailable"
            };
            Some(
                [
                    format!(
                        "Channels status: alerts={alerts_policy} | hostPressure={host_pressure}"
                    ),
                    format!(
                        "Bots: {bot_count} | Phones: {phones_connected}/{phones_total} connected ({phones_state})"
                    ),
                    format!(
                        "Recent attention events: {recent_attention} | External MCP servers: {external_mcp}"
                    ),
                ]
                .join("\n"),
            )
        }
    }
}

pub(super) fn render_usage_human(value: &Value) -> Option<String> {
    let bucket = value.get("bucket")?;
    let totals = bucket.get("totals")?;
    let window = value
        .get("window")
        .and_then(Value::as_str)
        .or_else(|| bucket.get("window").and_then(Value::as_str))
        .unwrap_or("today");
    let generated_at = value
        .get("generatedAt")
        .and_then(Value::as_str)
        .unwrap_or("-");

    let event_count = totals
        .get("eventCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if event_count == 0 {
        return Some(format!(
            "Usage ({window}, generated {generated_at})\nNo usage recorded."
        ));
    }

    let total_tokens = totals
        .get("totalTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let input_tokens = totals
        .get("inputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read = totals
        .get("cacheReadTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write = totals
        .get("cacheWriteTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = totals
        .get("outputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reasoning_tokens = totals
        .get("reasoningTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_hit_pct = totals
        .get("cacheHitRate")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        * 100.0;
    let effective_cost = totals
        .get("effectiveCostUsd")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);

    let mut lines = vec![
        format!("Usage ({window}, generated {generated_at})"),
        format!(
            "Totals: {total_tokens} tokens (in {input_tokens}, cache-read {cache_read}, cache-write {cache_write}, out {output_tokens}, reasoning {reasoning_tokens}) | cache hit {cache_hit_pct:.1}% | ${effective_cost:.4} ({event_count} events)"
        ),
    ];

    if let Some(providers) = bucket.get("byProvider").and_then(Value::as_array)
        && !providers.is_empty()
    {
        lines.push("By provider:".to_owned());
        for row in providers {
            let provider = row.get("provider").and_then(Value::as_str).unwrap_or("-");
            let agg = row.get("aggregate");
            let tokens = agg
                .and_then(|a| a.get("totalTokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cost = agg
                .and_then(|a| a.get("effectiveCostUsd"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let events = agg
                .and_then(|a| a.get("eventCount"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lines.push(format!(
                "  {provider}\t{tokens} tokens\t${cost:.4}\t({events} events)"
            ));
        }
    }

    if let Some(models) = bucket.get("byModel").and_then(Value::as_array)
        && !models.is_empty()
    {
        lines.push("By model:".to_owned());
        for row in models {
            let provider = row.get("provider").and_then(Value::as_str).unwrap_or("-");
            let model = row.get("model").and_then(Value::as_str).unwrap_or("-");
            let agg = row.get("aggregate");
            let tokens = agg
                .and_then(|a| a.get("totalTokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cost = agg
                .and_then(|a| a.get("effectiveCostUsd"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let events = agg
                .and_then(|a| a.get("eventCount"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lines.push(format!(
                "  {provider}/{model}\t{tokens} tokens\t${cost:.4}\t({events} events)"
            ));
        }
    }

    Some(lines.join("\n"))
}

pub(super) fn render_slot_human(value: &Value) -> (String, String) {
    let slot_id = value.get("slotId").and_then(Value::as_str).unwrap_or("-");
    let duration_ms = value.get("durationMs").and_then(Value::as_u64).unwrap_or(0);
    let timed_out = value
        .get("timedOut")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let exit_code = value.get("exitCode").and_then(Value::as_i64);
    let out = value
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('\n');
    let err = value
        .get("stderr")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('\n');

    let header = if timed_out {
        format!("slot {slot_id} timed out after {duration_ms}ms")
    } else if let Some(code) = exit_code {
        format!("slot {slot_id} exited with code {code} in {duration_ms}ms")
    } else {
        format!("slot {slot_id} terminated in {duration_ms}ms")
    };

    if timed_out || exit_code != Some(0) {
        let mut stderr_lines = vec![header];
        if !err.is_empty() {
            stderr_lines.push(err.to_owned());
        }
        (out.to_owned(), stderr_lines.join("\n"))
    } else {
        let mut stdout_lines = vec![header];
        if !out.is_empty() {
            stdout_lines.push(out.to_owned());
        }
        (stdout_lines.join("\n"), err.to_owned())
    }
}
