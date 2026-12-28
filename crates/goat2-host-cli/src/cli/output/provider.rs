//! What goat2 provider prints about accounts: the JSON values, and the text for people made from them.

use goat2_contracts::{
    AccountClosedReason, AccountHealthStatus, HostSettings, ProviderUsageWindow, ProviderWireUsage,
    ServerProviderAuthStatus, ServerProviderEntry, UsageWindowKind,
};
use serde_json::{Value, json};

use crate::cli::args::ProviderCommand;
use crate::cli::client::{alias_of, default_account, summarize_provider};

/// The account as the answer of a command names it.
pub(crate) fn account_ref(entry: &ServerProviderEntry) -> Value {
    let mut account = json!({
        "instanceId": entry.instance_id, "driver": entry.driver, "alias": alias_of(entry),
    });
    if let Some(name) = &entry.account_name {
        account["accountName"] = json!(name);
    }
    account
}

/// One row per account, in the order the host lists them.
pub(crate) fn account_rows(
    providers: &[ServerProviderEntry],
    settings: &HostSettings,
) -> Vec<Value> {
    // Registry agents share a driver, but each is a provider of its own.
    let provider = |p: &ServerProviderEntry| (p.driver.clone(), p.acp_agent_id.clone());
    providers
        .iter()
        .enumerate()
        .map(|(at, entry)| {
            let earlier = providers[..at].iter();
            let slot = 1 + earlier.filter(|p| provider(p) == provider(entry)).count();
            let is_default = default_account(providers, settings, &entry.driver)
                .is_some_and(|default| default.instance_id == entry.instance_id);
            let paused = settings
                .paused_accounts
                .get(&entry.driver)
                .is_some_and(|ids| ids.iter().any(|id| id == entry.instance_id.as_str()));
            let mut row = summarize_provider(entry);
            row["slot"] = slot.into();
            row["alias"] = json!(alias_of(entry));
            row["accountName"] = json!(entry.account_name);
            row["isDefault"] = is_default.into();
            row["paused"] = paused.into();
            row["account"] = account_state(entry, paused);
            if let Some(usage) = &entry.usage {
                row["usage"] = usage_values(usage);
                if let Some(credits) = &usage.credits {
                    row["credits"] = json!(credits);
                }
            }
            row
        })
        .collect()
}

/// Whether the account can take work, and why and until when not.
fn account_state(entry: &ServerProviderEntry, paused: bool) -> Value {
    let closed = |reason: &str| json!({"status": "closed", "reason": reason});
    if !entry.enabled {
        return json!({"status": "off"});
    }
    if let Some(health) = &entry.account_health {
        let mut state = json!({"status": health.status});
        let mut set = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                state[key] = value;
            }
        };
        set("reason", health.closed_reason.as_ref().map(|r| json!(r)));
        set("until", health.cooldown_until.as_ref().map(|t| json!(t)));
        set("limit", health.cooldown_bucket.as_ref().map(|b| json!(b)));
        set(
            "duplicateOf",
            health.duplicate_of_instance_id.as_ref().map(|id| json!(id)),
        );
        set(
            "detail",
            health.diagnostic_reason.as_ref().map(|d| json!(d)),
        );
        return state;
    }
    // The host sends no health for an account it has nothing to say about, and an older one never does.
    if !entry.probe.installed {
        closed("not_installed")
    } else if paused {
        closed(AccountClosedReason::Paused.as_str())
    } else if entry.probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
        closed(AccountClosedReason::SignedOut.as_str())
    } else {
        json!({"status": AccountHealthStatus::Open})
    }
}

fn usage_values(usage: &ProviderWireUsage) -> Value {
    let mut values = json!({"checkedAt": usage.checked_at});
    if let Some(status) = &usage.status {
        values["status"] = json!(status);
    }
    for (key, kind) in [
        ("fiveHour", UsageWindowKind::Session),
        ("weekly", UsageWindowKind::Weekly),
    ] {
        if let Some((window, whole)) = account_window(&usage.windows, &kind) {
            let mut value = json!({"usedPercent": window.used_percent});
            if let Some(at) = &window.resets_at {
                value["resetsAt"] = json!(at);
            }
            if !whole {
                value["label"] = json!(window.label);
            }
            values[key] = value;
        }
    }
    values
}

/// The limit of the whole account, or the fullest one of a provider that only has limits per model family.
fn account_window<'a>(
    windows: &'a [ProviderUsageWindow],
    kind: &UsageWindowKind,
) -> Option<(&'a ProviderUsageWindow, bool)> {
    let mut of_kind: Vec<_> = windows.iter().filter(|w| w.kind == *kind).collect();
    if let Some(whole) = of_kind.iter().find(|w| w.model_ids.is_none()) {
        return Some((whole, true));
    }
    of_kind.sort_by(|a, b| b.used_percent.total_cmp(&a.used_percent));
    of_kind.first().map(|w| (*w, false))
}

pub(crate) fn policy_values(settings: &HostSettings) -> Value {
    json!({
        "autoSwitch": settings.automatic_account_switching,
        "excludeApiKeys": settings.exclude_api_keys_from_auto_switch,
        "codexCredits": settings.codex_allow_extra_credits,
        "passiveOnly": !settings.claude_oauth_usage_checks,
        "sessionSwitch": settings.effective_running_session_switch_policy(),
    })
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn is_true(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

/// The alias, else what the sign-in says the account is.
fn shown_name(account: &Value) -> Option<&str> {
    text(account, "alias").or_else(|| text(account, "accountName"))
}

/// Work (codex-2), or the id alone.
fn name(account: &Value) -> String {
    let id = text(account, "instanceId").unwrap_or("-");
    shown_name(account).map_or_else(|| id.to_owned(), |name| format!("{name} ({id})"))
}

/// The answer of command for people. None when the value is not one of this command.
pub(crate) fn render_human(value: &Value, command: &ProviderCommand) -> Option<String> {
    let place = value
        .get("machine")
        .and_then(|m| text(m, "name"))
        .map(|name| format!(" on {name}"))
        .unwrap_or_default();
    // For a command to run next on the same machine. A name may need quotes, the id never does.
    let there = value
        .get("machine")
        .and_then(|m| text(m, "nodeId"))
        .map(|id| format!(" --host {id}"))
        .unwrap_or_default();
    let account = value.get("account").map(name);
    Some(match command {
        ProviderCommand::Help { .. } => text(value, "help")?.to_owned(),
        ProviderCommand::List {
            all_hosts: true, ..
        } => render_hosts(value.get("hosts")?.as_array()?),
        ProviderCommand::List { .. } => render_table(value.get("providers")?.as_array()?),
        ProviderCommand::Add { .. } => {
            let account = account?;
            let id = text(value.get("account")?, "instanceId")?;
            if is_true(value, "signedIn") {
                format!("Added {account}{place} and signed it in.")
            } else if is_true(value, "needs_person") {
                format!(
                    "Added {account}{place}.\n{}",
                    render_needs_person(value, &account, &place)
                )
            } else {
                format!("Added {account}{place}. Sign it in with goat2 provider login {id}{there}.")
            }
        }
        ProviderCommand::Login { .. } => {
            let account = account?;
            if is_true(value, "needs_person") {
                render_needs_person(value, &account, &place)
            } else {
                format!("Signed in {account}{place}.")
            }
        }
        ProviderCommand::Logout { .. } => {
            let mut said = format!("Signed out {}{place}.", account?);
            if is_true(value, "defaultMoved") {
                let driver = text(value.get("account")?, "driver")?;
                said.push_str(
                    &match value.get("defaultAccount").filter(|d| !d.is_null()) {
                        Some(default) => {
                            format!("\n{driver}: new work now uses {}.", name(default))
                        }
                        None => format!("\n{driver}: no default account is left."),
                    },
                );
            }
            said
        }
        ProviderCommand::Use { .. } => format!(
            "{}: new work now uses {}{place}.{}",
            text(value, "driver")?,
            name(value.get("defaultAccount")?),
            threads_line(value.get("threads"))
        ),
        ProviderCommand::Pause { .. } => {
            let did = if is_true(value, "paused") {
                "Paused"
            } else {
                "Resumed"
            };
            format!("{did} {}{place}.", account?)
        }
        ProviderCommand::Rename { .. } => {
            let account = value.get("account")?;
            format!(
                "{} is now called {}{place}.",
                text(account, "instanceId")?,
                text(account, "alias").unwrap_or("nothing")
            )
        }
        ProviderCommand::Order { .. } => {
            let driver = text(value, "driver")?;
            let order = value.get("order")?.as_array()?;
            let ids: Vec<&str> = order.iter().filter_map(Value::as_str).collect();
            if ids.is_empty() {
                format!("{driver}: the account order was cleared{place}.")
            } else {
                format!(
                    "{driver}: accounts are tried in this order{place}: {}.",
                    ids.join(", ")
                )
            }
        }
        ProviderCommand::Remove { .. } => {
            let mut said = format!("Removed {}{place}.", account?);
            if is_true(value, "wasDefault") {
                let driver = text(value.get("account")?, "driver")?;
                said.push_str(&format!(
                    "\nIt was the default of {driver}. Choose another with goat2 provider use {driver} <id|alias>{there}."
                ));
            }
            said
        }
        ProviderCommand::Policy { .. } => render_policy(value.get("policy")?),
    })
}

/// Non-destructive human handoff text when `provider login` (or `add --login`) runs in an agent thread shell.
fn render_needs_person(value: &Value, account: &str, place: &str) -> String {
    let flow = text(value, "flowId")
        .map(|id| format!(" (flow {id})"))
        .unwrap_or_default();
    let mut lines = vec![format!(
        "Sign-in needs a person for {account}{place}{flow}."
    )];
    if let Some(origin) = text(value, "origin") {
        lines.push(format!("Origin: {origin}"));
    }
    if let Some(instructions) = text(value, "instructions") {
        lines.push(instructions.to_owned());
    } else if let Some(cmd) = text(value, "resumeCommand") {
        lines.push(format!("Resume in your own terminal: {cmd}"));
    }
    lines.join("\n")
}

/// What the threads that run or stopped at a limit do after the default changed.
fn threads_line(threads: Option<&Value>) -> String {
    let count = threads.and_then(|t| t.get("count")).and_then(Value::as_u64);
    let Some(count) = count.filter(|count| *count > 0) else {
        return String::new();
    };
    if threads.is_some_and(|t| is_true(t, "moving")) {
        return format!("\nThreads moving to it, running or stopped at a limit: {count}.");
    }
    format!(
        "\nThreads that stay on their account, running or stopped at a limit: {count}. Add --move-threads to move them."
    )
}

fn render_policy(policy: &Value) -> String {
    let on_off = |key: &str| if is_true(policy, key) { "on" } else { "off" };
    let session = text(policy, "sessionSwitch").unwrap_or("restart");
    [
        ("auto-switch", on_off("autoSwitch")),
        ("exclude-api-keys", on_off("excludeApiKeys")),
        ("codex-credits", on_off("codexCredits")),
        ("passive-only", on_off("passiveOnly")),
        ("session-switch", session),
    ]
    .iter()
    .map(|(option, value)| format!("{option:<18}{value}"))
    .collect::<Vec<_>>()
    .join("\n")
}

fn render_hosts(hosts: &[Value]) -> String {
    let lists = hosts.iter().map(|host| {
        let machine = host.get("machine").and_then(|m| text(m, "name"));
        let title = match (machine, is_true(host, "local")) {
            (Some(name), true) => format!("{name} (this machine)"),
            (Some(name), false) => name.to_owned(),
            (None, _) => "This machine".to_owned(),
        };
        let rows = host.get("providers").and_then(Value::as_array);
        let body = match text(host, "message") {
            Some(why) => why.to_owned(),
            None => render_table(rows.map_or(&[][..], Vec::as_slice)),
        };
        let body: Vec<String> = body.lines().map(|line| format!("  {line}")).collect();
        format!("{title}\n{}", body.join("\n"))
    });
    lists.collect::<Vec<_>>().join("\n\n")
}

/// An aligned table. The last column is not padded.
fn render_table(rows: &[Value]) -> String {
    if rows.is_empty() {
        return "No providers found.".to_owned();
    }
    const TITLES: [&str; 9] = [
        "PROVIDER", "SLOT", "ACCOUNT", "NAME", "DEFAULT", "5H", "WEEK", "CREDITS", "STATE",
    ];
    let mut lines: Vec<Vec<String>> = vec![TITLES.map(str::to_owned).to_vec()];
    lines.extend(rows.iter().map(|row| {
        let usage = |key: &str| {
            row.get("usage")
                .and_then(|u| u.get(key))
                .map_or_else(|| "-".to_owned(), percent)
        };
        vec![
            text(row, "driver").unwrap_or("-").to_owned(),
            row.get("slot").map_or_else(String::new, Value::to_string),
            text(row, "instanceId").unwrap_or("-").to_owned(),
            shown_name(row).unwrap_or("-").to_owned(),
            if is_true(row, "isDefault") {
                "default"
            } else {
                ""
            }
            .to_owned(),
            usage("fiveHour"),
            usage("weekly"),
            row.get("credits").map_or_else(|| "-".to_owned(), credits),
            row.get("account").map_or_else(String::new, |account| {
                state(account, is_true(row, "paused"))
            }),
        ]
    }));
    let widths: Vec<usize> = (0..TITLES.len())
        .map(|column| {
            let cells = lines.iter().map(|line| line[column].chars().count());
            cells.max().unwrap_or(0)
        })
        .collect();
    lines
        .iter()
        .map(|line| {
            let cells = line.iter().zip(&widths);
            let padded = cells.map(|(cell, width)| format!("{cell:<width$}"));
            padded.collect::<Vec<_>>().join("  ").trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn percent(window: &Value) -> String {
    let used = window.get("usedPercent").and_then(Value::as_f64);
    let used = used.map_or_else(|| "-".to_owned(), |p| format!("{p:.0}%"));
    match text(window, "label") {
        Some(label) => format!("{used} ({label})"),
        None => used,
    }
}

fn credits(credits: &Value) -> String {
    if !is_true(credits, "hasCredits") {
        "none".to_owned()
    } else if is_true(credits, "unlimited") {
        "unlimited".to_owned()
    } else {
        text(credits, "balance").unwrap_or("yes").to_owned()
    }
}

/// cooldown until 2026-12-23 18:30 (quota exhausted), in this machine's time zone.
fn state(account: &Value, paused: bool) -> String {
    let mut said = text(account, "status").unwrap_or("-").replace('_', " ");
    if let Some(until) = text(account, "until") {
        said.push_str(" until ");
        said.push_str(&match chrono::DateTime::parse_from_rfc3339(until) {
            Ok(at) => {
                let at = at.with_timezone(&chrono::Local);
                at.format("%Y-%m-%d %H:%M").to_string()
            }
            Err(_) => until.to_owned(),
        });
    }
    let mut why: Vec<String> = Vec::new();
    if let Some(reason) = text(account, "reason") {
        let other = text(account, "duplicateOf").map(|id| format!(" of {id}"));
        why.push(reason.replace('_', " ") + &other.unwrap_or_default());
    }
    // A pause stays after the other reason ends.
    if paused && !why.iter().any(|reason| reason == "paused") {
        why.push("paused".to_owned());
    }
    if !why.is_empty() {
        said.push_str(&format!(" ({})", why.join(", ")));
    }
    said
}
