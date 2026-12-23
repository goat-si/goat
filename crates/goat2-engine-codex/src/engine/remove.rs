//! Removing one Codex thread ([EngineFactory::remove_session]): a short-lived `codex app-server`
//! answers `thread/read` and `thread/delete` (checked with 0.180.0). Codex deletes the rollout file
//! and the rows, but the rows' pages stay in `thread_history_<n>.sqlite` (turns and items) and
//! `state_<n>.sqlite` (the thread's first message as its preview) until they are vacuumed, so both
//! databases are returned to the host.

use std::path::Path;

use goat2_engine_api::{McpEndpoint, SessionRemoval, SessionRemoved};
use serde_json::json;

use super::*;

const DATABASES: [&str; 2] = ["thread_history_", "state_"];

pub(super) async fn remove_thread(
    options: CodexEngineOptions,
    removal: SessionRemoval,
) -> Result<SessionRemoved, EngineError> {
    // Only an exact thread id names one thread. Codex ids are UUIDs.
    if removal.session.driver != EngineDriver::Codex || !is_uuid(&removal.session.id) {
        return Ok(SessionRemoved::Unsupported);
    }
    let instance = removal.target.instance_id.clone();
    let spec = SessionSpec::new(
        goat2_contracts::ThreadId::new("connector-disconnect"),
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: instance.clone(),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: instance,
                model: String::new(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    )
    .with_instance(Some(removal.target.clone()));
    let (launch, redact) = launch_for(&options, &spec)?;
    let mut child = ChildProcess::spawn(&launch).map_err(|error| {
        EngineError::StartFailed(redact.diagnostic(&launch.spawn_error_detail(&error)))
    })?;
    let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        child.kill_group();
        return Err(EngineError::StartFailed("codex stdio unavailable".into()));
    };
    let (conn, inbound) = Connection::start_with(
        stdin,
        stdout,
        options.tap.clone(),
        options.transport.clone(),
    );
    let outcome = remove(&conn, &options, &removal).await;
    // Closing stdin lets app-server close its databases before it exits.
    conn.close_input();
    let _ = child.terminate_group().await;
    drop(inbound);
    let databases = || {
        let layout = instance_layout(&options, Some(&removal.target));
        let home = layout
            .as_ref()
            .map(|l| l.shared().to_path_buf())
            .or_else(|| {
                let options = instance_options(&options, removal.target.launch.as_ref());
                codex_home(&options)
            });
        home.map(|home| thread_databases(&home)).unwrap_or_default()
    };
    match outcome.map_err(|e| redact_error(&redact, e))? {
        Outcome::Deleted => Ok(SessionRemoved::Removed {
            databases: databases(),
        }),
        Outcome::Missing => Ok(SessionRemoved::Missing {
            databases: databases(),
        }),
        Outcome::UsedElsewhere => Ok(SessionRemoved::UsedElsewhere),
    }
}

enum Outcome {
    Deleted,
    Missing,
    UsedElsewhere,
}

async fn remove(
    conn: &Connection,
    options: &CodexEngineOptions,
    removal: &SessionRemoval,
) -> Result<Outcome, EngineError> {
    let failed = |step: &str, error: CallError| EngineError::Transport(format!("{step}: {error}"));
    conn.request_value(
        methods::INITIALIZE,
        &InitializeParams::goat(&options.client_version),
    )
    .await
    .map_err(|e| failed("initialize", e))?;
    conn.notify(methods::INITIALIZED, &Value::Null)
        .map_err(|e| failed("initialized", e))?;
    let id = &removal.session.id;
    let read = conn
        .request_value(
            methods::THREAD_READ,
            &json!({"threadId": id, "includeTurns": true}),
        )
        .await;
    let read = match read {
        Ok(read) => read,
        Err(CallError::Rpc(error)) if says_missing(&error.message) => return Ok(Outcome::Missing),
        Err(error) => return Err(failed("thread/read", error)),
    };
    let Some(turns) = read.pointer("/thread/turns").and_then(Value::as_array) else {
        return Err(EngineError::Transport("thread/read gave no turns".into()));
    };
    if turns.iter().any(|turn| !explained(turn, removal)) {
        return Ok(Outcome::UsedElsewhere);
    }
    match conn
        .request_value(methods::THREAD_DELETE, &json!({"threadId": id}))
        .await
    {
        Ok(_) => Ok(Outcome::Deleted),
        Err(error) => Err(failed(methods::THREAD_DELETE, error)),
    }
}

/// Whether GOAT's log accounts for a turn: GOAT started it, or it holds no message (a compaction), or
/// it began while GOAT ran one (a fork copies turns under new ids).
fn explained(turn: &Value, removal: &SessionRemoval) -> bool {
    let known = turn["id"]
        .as_str()
        .is_some_and(|id| removal.known_turns.contains(id));
    let full = matches!(turn["itemsView"].as_str(), None | Some("full"));
    let message = turn["items"]
        .as_array()
        .is_none_or(|items| items.iter().any(|item| item["type"] == "userMessage"));
    known
        || (full && !message)
        || turn["startedAt"]
            .as_i64()
            .is_some_and(|at| removal.explains(at.saturating_mul(1000)))
}

fn says_missing(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("not found")
        || message.contains("no rollout")
        || message.contains("not loaded")
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// The home Codex uses without a layout: `CODEX_HOME` of the launch or of the host, else `~/.codex`.
fn codex_home(options: &CodexEngineOptions) -> Option<PathBuf> {
    let set = options
        .env_set
        .iter()
        .rev()
        .find(|(name, _)| name == "CODEX_HOME")
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var_os("CODEX_HOME"))
        .filter(|value| !value.is_empty());
    set.map(PathBuf::from).or_else(|| {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
        Some(Path::new(&home).join(".codex"))
    })
}

fn thread_databases(home: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(home) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                DATABASES.iter().any(|kind| name.starts_with(kind)) && name.ends_with(".sqlite")
            })
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removal() -> SessionRemoval {
        SessionRemoval {
            session: EngineRef {
                driver: EngineDriver::Codex,
                id: "0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee".into(),
            },
            target: goat2_engine_api::ProviderTarget {
                instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                launch: None,
                home: None,
                shared_home: None,
                server_url: None,
                server_password: None,
            },
            known_turns: ["turn-1".to_owned()].into(),
            runs: vec![(1_000_000_000, 1_000_060_000)],
        }
    }

    #[test]
    fn only_a_message_outside_goats_turns_is_someone_elses() {
        let turn = |id: &str, at: i64, kind: &str| json!({"id": id, "startedAt": at, "items": [{"type": kind}]});
        let removal = removal();
        assert!(explained(&turn("turn-1", 5, "userMessage"), &removal));
        assert!(explained(
            &turn("copied", 1_000_030, "userMessage"),
            &removal
        ));
        assert!(explained(
            &turn("compacted", 5, "contextCompaction"),
            &removal
        ));
        assert!(!explained(
            &turn("typed", 2_000_000, "userMessage"),
            &removal
        ));
        assert!(!explained(
            &json!({"id": "x", "items": [{"type": "userMessage"}]}),
            &removal
        ));
        // Items that were not loaded prove nothing.
        let summary = json!({"id": "x", "startedAt": 5, "items": [], "itemsView": "summary"});
        assert!(!explained(&summary, &removal));
    }

    #[test]
    fn only_a_whole_uuid_names_a_thread() {
        assert!(is_uuid("0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee"));
        for id in [
            "",
            "*",
            "../x",
            "0199aaaa",
            "0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeee/",
        ] {
            assert!(!is_uuid(id), "{id}");
        }
    }
}
