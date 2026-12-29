//! Fail-closed peer overwrite guards and storage-cleanup snapshot filtering.

use std::collections::BTreeMap;

use goat2_contracts::{
    ClientFrame, CommandError, McpSecretInput, McpSecretSlot, McpServerConfig, McpServerInput,
};
use goat2_host_core::core::Host;
use serde_json::{Value, json};

use super::filter::PeerSecretFilter;
use crate::api::{Reason, WsHost, command_error};

/// Free-text fields the secret filter may change: a run's error; a report entry's reason, paths,
/// thread title and snapshot ref. Everything else (ids, numbers, states, outcomes, times) is
/// protocol and must cross unchanged or not at all.
pub(in crate::ws_remote) const RUN_TEXT: &[&str] = &["error"];
const REPORT_TEXT: &[&str] = &["entries"];
const REPORT_ENTRY_TEXT: &[&str] = &[
    "reason",
    "path",
    "projectPath",
    "threadTitle",
    "snapshotRef",
];

/// One filtered read of this machine's cleanup feed for a peer's Settings > Storage: the latest
/// report and every run state the feed keeps (the runs that ended last, then the latest run), so
/// the asking host never misses a run's end between two reads. Every string passes this
/// machine's secret filter. `None` when this host has no cleanup feed; `Some(None)` when the filter
/// would change a protocol field of any report or run: the whole read is refused (fail closed),
/// so the asking host never shows a feed with a run silently missing.
pub(in crate::ws_remote) fn storage_cleanup_snapshot(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
) -> Option<Option<Value>> {
    let report = WsHost::watch_storage_cleanup(host)?.borrow().clone();
    let runs = WsHost::watch_storage_cleanup_run(host)
        .map(|feed| feed.borrow().since(0))
        .unwrap_or_default();
    let snapshot = (|| {
        let report = match report {
            Some(report) => Some(filtered(
                filter,
                serde_json::to_value(report.as_ref()).ok()?,
                REPORT_TEXT,
            )?),
            None => None,
        };
        let runs = runs
            .iter()
            .map(|(_, run)| filtered(filter, serde_json::to_value(run.as_ref()).ok()?, RUN_TEXT))
            .collect::<Option<Vec<Value>>>()?;
        Some(json!({ "report": report, "runs": runs }))
    })();
    Some(snapshot)
}

/// `item` with every string filtered, or `None` when the filter changed anything but its
/// free-text fields (`text`; report entries keep only [REPORT_ENTRY_TEXT] free).
pub(in crate::ws_remote) fn filtered(
    filter: &PeerSecretFilter<'_>,
    original: Value,
    text: &[&str],
) -> Option<Value> {
    let mut value = original.clone();
    filter.redact_host_and_value(&mut value);
    let (Value::Object(before), Value::Object(after)) = (&original, &value) else {
        return None;
    };
    if before.len() != after.len() {
        return None;
    }
    for (key, old) in before {
        let new = after.get(key)?;
        if key == "entries" {
            let (Value::Array(old), Value::Array(new)) = (old, new) else {
                return None;
            };
            if old.len() != new.len() {
                return None;
            }
            for (old, new) in old.iter().zip(new) {
                filtered_entry_unchanged(old, new)?;
            }
        } else if !text.contains(&key.as_str()) && old != new {
            return None;
        }
    }
    Some(value)
}

fn filtered_entry_unchanged(old: &Value, new: &Value) -> Option<()> {
    let (Value::Object(old), Value::Object(new)) = (old, new) else {
        return None;
    };
    (old.len() == new.len()
        && old
            .iter()
            .all(|(k, v)| REPORT_ENTRY_TEXT.contains(&k.as_str()) || new.get(k) == Some(v)))
    .then_some(())
}

/// The answer to a peer's `run_storage_cleanup`: its run and report filtered as in a snapshot, or
/// `None` when either could not be sent unchanged in its protocol fields.
pub(in crate::ws_remote) fn filtered_cleanup_answer(
    filter: &PeerSecretFilter<'_>,
    value: Value,
) -> Option<Value> {
    let Value::Object(map) = value else {
        return None;
    };
    let mut out = serde_json::Map::new();
    for (key, item) in map {
        let item = match key.as_str() {
            "storageCleanupRun" => filtered(filter, item, RUN_TEXT)?,
            "storageCleanupReport" => filtered(filter, item, REPORT_TEXT)?,
            _ => {
                let mut item = item;
                filter.redact_host_and_value(&mut item);
                item
            }
        };
        out.insert(key, item);
    }
    Some(Value::Object(out))
}

/// Another machine saw this server through [PeerSecretFilter]: a command, argument or URL that held
/// a secret arrives as its redacted form, and a key named like a secret was never shown. Saving
/// what that machine saw would overwrite the real values, so an unchanged redacted field takes this
/// machine's stored value back, a hidden key is kept, and a field that still carries a redaction
/// mark after an edit is refused (the person retypes it whole).
pub(super) fn restore_peer_hidden_mcp_values(
    filter: &PeerSecretFilter<'_>,
    stored: Option<&McpServerConfig>,
    server: &mut McpServerInput,
) -> Result<(), &'static str> {
    let restore = |incoming: &mut String, stored: Option<&String>| {
        if let Some(stored) = stored {
            let shown = filter.redact_str(stored);
            if shown != *stored && *incoming == shown {
                incoming.clone_from(stored);
            }
        }
    };
    let keep_hidden = |slots: &mut BTreeMap<String, McpSecretInput>,
                       stored: &BTreeMap<String, McpSecretSlot>| {
        for key in stored.keys() {
            if !filter.is_identifier_safe(key) && !slots.contains_key(key) {
                slots.insert(key.clone(), McpSecretInput::Keep);
            }
        }
    };
    match (server, stored) {
        (
            McpServerInput::Stdio {
                command, args, env, ..
            },
            Some(McpServerConfig::Stdio {
                command: stored_command,
                args: stored_args,
                env: stored_env,
                ..
            }),
        ) => {
            restore(command, Some(stored_command));
            for (i, arg) in args.iter_mut().enumerate() {
                restore(arg, stored_args.get(i));
            }
            keep_hidden(env, stored_env);
            refuse_redaction_marks(std::iter::once(&*command).chain(args.iter()))
        }
        (
            McpServerInput::Http { url, headers, .. },
            Some(McpServerConfig::Http {
                url: stored_url,
                headers: stored_headers,
                ..
            }),
        ) => {
            restore(url, Some(stored_url));
            keep_hidden(headers, stored_headers);
            refuse_redaction_marks(std::iter::once(&*url))
        }
        (McpServerInput::Stdio { command, args, .. }, _) => {
            refuse_redaction_marks(std::iter::once(&*command).chain(args.iter()))
        }
        (McpServerInput::Http { url, .. }, _) => refuse_redaction_marks(std::iter::once(&*url)),
    }
}

fn refuse_redaction_marks<'s>(
    mut fields: impl Iterator<Item = &'s String>,
) -> Result<(), &'static str> {
    let mark = crate::secrets::redact::replacement();
    if fields.any(|f| f.contains(mark) || f.contains("[REDACTED]")) {
        return Err(
            "Part of this command, argument or URL is hidden from other machines; type it again in full",
        );
    }
    Ok(())
}

/// True when another machine sees `now` with something taken out.
fn hidden_from_peer(filter: &PeerSecretFilter<'_>, now: &str) -> bool {
    let mut seen = Value::String(now.to_owned());
    filter.redact_host_and_value(&mut seen);
    seen.as_str() != Some(now)
}

fn refuse_hidden_fields_overwrite(
    filter: &PeerSecretFilter<'_>,
    fields: [(Option<&str>, Option<&str>); 3],
    message: &'static str,
) -> Result<(), Box<CommandError>> {
    for (next, now) in fields {
        if let (Some(next), Some(now)) = (next, now)
            && next != now
            && hidden_from_peer(filter, now)
        {
            return Err(Box::new(command_error(Reason::NotAllowed, message)));
        }
    }
    Ok(())
}

/// Another machine saw this memory page through the filter, so a value kept from it shows there as
/// `[REDACTED]`; saving the page from there would write that mark over the value (review P1). A
/// write from another machine to a page that holds such a value is refused unless it writes the
/// page's current text unchanged (a retry of a save that already landed replays). A page that does
/// not exist yet, or cannot be read, goes to the write's own checks.
pub(super) async fn refuse_hidden_memory_overwrite(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: &ClientFrame,
) -> Result<(), CommandError> {
    let ClientFrame::MemoryWriteFile { path, content, .. } = frame else {
        return Ok(());
    };
    let Ok(current) = host
        .secrets_state()
        .memory()
        .read_file(path.clone(), false)
        .await
    else {
        return Ok(());
    };
    if current.content == *content || !hidden_from_peer(filter, &current.content) {
        return Ok(());
    }
    Err(command_error(
        Reason::NotAllowed,
        "This memory page holds a value that is kept hidden from other machines; edit it on the machine it is on",
    ))
}

/// Refuses a routine edit from another computer whose stored text holds a secret that computer only saw redacted:
/// saving it would replace the secret with the placeholder. Its other fields stay editable.
pub(super) fn refuse_hidden_routine_overwrite(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: &ClientFrame,
) -> Result<(), Box<CommandError>> {
    let ClientFrame::UpdateScheduledTask {
        scheduled_task_id,
        title,
        prompt,
        gate_script,
        ..
    } = frame
    else {
        return Ok(());
    };
    let Ok(Some(current)) = host.scheduled_tasks().get_task(scheduled_task_id) else {
        return Ok(());
    };
    refuse_hidden_fields_overwrite(
        filter,
        [
            (title.as_deref(), Some(current.title.as_str())),
            (prompt.as_deref(), Some(current.prompt.as_str())),
            (
                gate_script.as_ref().and_then(|script| script.as_deref()),
                current.gate_script.as_deref(),
            ),
        ],
        "this text holds a secret that stays on its computer: edit it there",
    )
}

/// Another machine sees this machine's bots through the filter, so a value kept from it shows
/// there as `[REDACTED]` in a bot's name, purpose or instructions; saving that field from there
/// would write the mark over the value. A remote edit of such a field is refused unless it repeats
/// the field's current text (a retry of a save that already landed replays).
pub(super) fn refuse_hidden_bot_overwrite(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: &ClientFrame,
) -> Result<(), Box<CommandError>> {
    let ClientFrame::UpdateBot {
        bot_id,
        name,
        purpose,
        instructions,
        ..
    } = frame
    else {
        return Ok(());
    };
    let Some(current) = host
        .bot_state()
        .lock_bots()
        .expect("bots")
        .iter()
        .find(|b| &b.bot_id == bot_id)
        .cloned()
    else {
        return Ok(());
    };
    refuse_hidden_fields_overwrite(
        filter,
        [
            (name.as_deref(), Some(current.name.as_str())),
            (purpose.as_deref(), Some(current.purpose.as_str())),
            (instructions.as_deref(), current.instructions.as_deref()),
        ],
        "This bot's text holds a value that is kept hidden from other machines; edit it on the machine it is on",
    )
}
