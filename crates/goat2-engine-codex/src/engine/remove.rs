//! Removing one Codex thread ([EngineFactory::remove_session]): a short-lived `codex app-server`
//! answers `thread/read` and `thread/delete` (checked with 0.180.0). Codex deletes the rollout file
//! and the rows, but the rows' pages stay in `thread_history_<n>.sqlite` (turns and items) and
//! `state_<n>.sqlite` (the thread's first message as its preview) until they are vacuumed, so both
//! databases are returned to the host.

use goat2_engine_api::{McpEndpoint, SessionRemoval, SessionRemoved};
use serde_json::json;

use super::fence::Purpose;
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
    let (launch, redact) = launch_for(&options, &spec, Purpose::Helper)?;
    let mut child = ChildProcess::start(&launch).await.map_err(|error| {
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
        let options = instance_options(&options, removal.target.launch.as_ref());
        thread_databases(&crate::state_volume::resolve_codex_state_paths(
            &options,
            layout.as_ref(),
        ))
    };
    match outcome.map_err(|e| redact_error(&redact, e))? {
        Outcome::Deleted => {
            let databases = databases()?;
            // Codex keeps its threads in a database, so finding none means looking in the wrong place.
            if databases.is_empty() {
                return Err(EngineError::Transport(
                    "the databases of the deleted Codex session were not found".into(),
                ));
            }
            Ok(SessionRemoved::Removed { databases })
        }
        Outcome::Missing => Ok(SessionRemoved::Missing {
            databases: databases()?,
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
        Err(CallError::Rpc(error)) if says_missing(&error) => return Ok(Outcome::Missing),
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

/// Whether GOAT's log accounts for a turn: GOAT started it, it holds no message (a compaction), or it
/// is a fork's copy, under a new id, of a turn GOAT ran in the source thread.
fn explained(turn: &Value, removal: &SessionRemoval) -> bool {
    let history = &removal.history;
    let known = turn["id"]
        .as_str()
        .is_some_and(|id| history.turns.contains(id));
    let full = matches!(turn["itemsView"].as_str(), None | Some("full"));
    let message = turn["items"]
        .as_array()
        .is_none_or(|items| items.iter().any(|item| item["type"] == "userMessage"));
    known
        || (full && !message)
        || turn["startedAt"]
            .as_i64()
            .is_some_and(|at| history.during_inherited_run(at.saturating_mul(1000)))
}

/// Codex's two answers for a thread it does not have. A method it does not know is not one of them.
fn says_missing(error: &crate::protocol::RpcError) -> bool {
    const METHOD_NOT_FOUND: i64 = -32601;
    let message = error.message.to_ascii_lowercase();
    error.code != METHOD_NOT_FOUND
        && (message.contains("no rollout found") || message.contains("thread not loaded"))
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Every history and state database in `folders`. A folder that is not there has none.
fn thread_databases(folders: &[PathBuf]) -> Result<Vec<PathBuf>, EngineError> {
    // The error is given without its path: home paths are never stored or logged.
    let failed = |e: std::io::Error| {
        EngineError::Transport(format!("reading the Codex database folder: {}", e.kind()))
    };
    let mut found = Vec::new();
    for folder in folders {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(failed(e)),
        };
        for entry in entries {
            let entry = entry.map_err(failed)?;
            if entry.file_name().to_str().is_some_and(|name| {
                DATABASES.iter().any(|kind| name.starts_with(kind)) && name.ends_with(".sqlite")
            }) {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    Ok(found)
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
            history: goat2_engine_api::SessionHistory {
                turns: ["turn-1".to_owned()].into(),
                runs: vec![(2_000_000_000, 2_000_060_000)],
                inherited_runs: vec![(1_000_000_000, 1_000_060_000)],
                ..Default::default()
            },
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
        // Neither a time in one of the thread's own runs nor one right after a run proves anything.
        for at in [2_000_030, 1_000_061, 5] {
            assert!(!explained(&turn("typed", at, "userMessage"), &removal));
        }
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

    #[test]
    fn only_codexs_own_answer_says_a_thread_is_missing() {
        let error = |code, message: &str| crate::protocol::RpcError {
            code,
            message: message.into(),
            data: None,
        };
        assert!(says_missing(&error(-32600, "thread not loaded: 0199")));
        assert!(says_missing(&error(
            -32600,
            "no rollout found for thread id 0199"
        )));
        assert!(!says_missing(&error(-32601, "Method not found")));
        assert!(!says_missing(&error(-32601, "no rollout found")));
        assert!(!says_missing(&error(-32603, "file not found")));
    }

    #[test]
    fn databases_are_found_in_every_folder_and_an_unreadable_one_is_an_error() {
        let dir = std::env::temp_dir().join(format!("goat2-codex-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (home, other) = (dir.join("home"), dir.join("sqlite"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(home.join("history.jsonl"), "").unwrap();
        std::fs::write(home.join("state_5.sqlite"), "").unwrap();
        std::fs::write(other.join("thread_history_1.sqlite"), "").unwrap();
        std::fs::write(other.join("thread_history_1.sqlite-wal"), "").unwrap();
        let folders = [other.clone(), home.clone(), dir.join("absent")];
        assert_eq!(
            thread_databases(&folders).unwrap(),
            [
                home.join("state_5.sqlite"),
                other.join("thread_history_1.sqlite")
            ]
        );
        assert!(thread_databases(&[home.join("history.jsonl")]).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
