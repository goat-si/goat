//! Removing one Claude Code session ([EngineFactory::remove_session]): its transcript
//! `<config>/projects/<project>/<session>.jsonl` and the folder `<session>/` beside it, where Claude
//! keeps the session's subagents and long tool results. The layout is read from the code and from
//! Claude's own hook input. It was not checked against an installed Claude Code when this was
//! written (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use goat2_contracts::EngineDriver;
use goat2_engine_api::{EngineError, SessionRemoval, SessionRemoved};
use serde_json::Value;

/// Remove the session's files below `config`, unless someone also used it outside GOAT.
pub(crate) fn remove(
    config: &Path,
    removal: &SessionRemoval,
) -> Result<SessionRemoved, EngineError> {
    let id = &removal.session.id;
    if removal.session.driver != EngineDriver::ClaudeAgent || uuid::Uuid::parse_str(id).is_err() {
        return Ok(SessionRemoved::Unsupported);
    }
    let found = transcripts(&config.join("projects"), id).map_err(failed)?;
    if found.is_empty() {
        return Ok(SessionRemoved::Missing {
            databases: Vec::new(),
        });
    }
    for path in found.iter().filter(|path| path.is_file()) {
        match only_goats(path, removal).map_err(failed)? {
            Some(true) => {}
            Some(false) => return Ok(SessionRemoved::UsedElsewhere),
            None => return Ok(SessionRemoved::NotComparable),
        }
    }
    // The transcript goes last: while it exists, a removal that was cut short is found again.
    for path in found.iter().rev() {
        let gone = if path.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
        gone.map_err(failed)?;
    }
    Ok(SessionRemoved::Removed {
        databases: Vec::new(),
    })
}

/// The error without its path: home paths are never stored or logged.
fn failed(error: std::io::Error) -> EngineError {
    EngineError::Transport(format!("removing the Claude session: {}", error.kind()))
}

/// The session's transcript, then its folder, in every project. Links are not followed.
fn transcripts(projects: &Path, id: &str) -> std::io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(projects) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let file = entry.path().join(format!("{id}.jsonl"));
        if fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file()) {
            files.push(file);
        }
        let folder = entry.path().join(id);
        if fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir()) {
            folders.push(folder);
        }
    }
    files.extend(folders);
    Ok(files)
}

/// The id GOAT gives the turn of the prompt `uuid`.
pub(crate) fn turn_id_of(uuid: &str) -> String {
    format!("turn:{uuid}")
}

/// Whether GOAT sent this message. None when nothing in it tells.
fn sent_by_goat(entry: &Value, removal: &SessionRemoval) -> Option<bool> {
    let history = &removal.history;
    if entry["uuid"]
        .as_str()
        .is_some_and(|uuid| history.turns.contains(&turn_id_of(uuid)))
    {
        return Some(true);
    }
    // A message GOAT sent into a running turn, or a session from before turn ids named the prompt.
    // Claude Code notes what started it, and GOAT gives its own launches a name of their own. The
    // person's terminal and editor have others.
    let entrypoint = entry["entrypoint"].as_str()?;
    let at = chrono::DateTime::parse_from_rfc3339(entry["timestamp"].as_str()?)
        .ok()?
        .timestamp_millis();
    Some(
        entrypoint == crate::launch::CLAUDE_ENTRYPOINT
            && (history.during_run(at) || history.during_inherited_run(at)),
    )
}

/// Whether GOAT sent every message in the transcript. None when a line cannot be read or one of them
/// cannot be told.
fn only_goats(path: &Path, removal: &SessionRemoval) -> std::io::Result<Option<bool>> {
    for line in BufReader::new(fs::File::open(path)?).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(&line) else {
            return Ok(None);
        };
        if !is_message(&entry) {
            continue;
        }
        match sent_by_goat(&entry, removal) {
            Some(true) => {}
            told => return Ok(told),
        }
    }
    Ok(Some(true))
}

/// A user line that is not a tool's result, a subagent's prompt or a note Claude Code added.
fn is_message(entry: &Value) -> bool {
    let flag = |name: &str| entry[name].as_bool().unwrap_or(false);
    if entry["type"] != "user" || flag("isMeta") || flag("isSidechain") {
        return false;
    }
    match &entry["message"]["content"] {
        Value::Array(blocks) => blocks.iter().any(|block| block["type"] != "tool_result"),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const GOAT: &str = "11111111-1111-4111-8111-111111111111";
    const MIXED: &str = "22222222-2222-4222-8222-222222222222";
    const PERSON: &str = "33333333-3333-4333-8333-333333333333";

    fn removal(id: &str) -> SessionRemoval {
        let at = |at: &str| {
            chrono::DateTime::parse_from_rfc3339(at)
                .unwrap()
                .timestamp_millis()
        };
        SessionRemoval {
            session: goat2_contracts::EngineRef {
                driver: EngineDriver::ClaudeAgent,
                id: id.into(),
            },
            target: goat2_engine_api::ProviderTarget {
                instance_id: goat2_contracts::ProviderInstanceId::new("claude"),
                launch: None,
                home: None,
                shared_home: None,
                server_url: None,
                server_password: None,
            },
            history: goat2_engine_api::SessionHistory {
                turns: ["turn:known".to_owned()].into(),
                runs: vec![(at("2026-12-23T10:00:00Z"), at("2026-12-23T10:05:00Z"))],
                ..Default::default()
            },
        }
    }

    fn message(at: &str, text: &str) -> String {
        json!({"type": "user", "timestamp": at, "entrypoint": "goat2",
               "message": {"role": "user", "content": text}})
        .to_string()
    }

    fn result(at: &str) -> String {
        json!({"type": "user", "timestamp": at, "message": {"role": "user", "content": [
            {"type": "tool_result", "content": "CANARY"}]}})
        .to_string()
    }

    /// A home the person shares with GOAT: one session of GOAT's, one that both used, one of theirs.
    fn mixed_home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("projects/-synthetic-project");
        fs::create_dir_all(project.join(GOAT).join("tool-results")).unwrap();
        fs::write(project.join(GOAT).join("tool-results/1.txt"), "CANARY").unwrap();
        let during = message("2026-12-23T10:00:01Z", "hello");
        let write = |id: &str, lines: &[String]| {
            fs::write(project.join(format!("{id}.jsonl")), lines.join("\n")).unwrap();
        };
        write(GOAT, &[during.clone(), result("2026-12-23T10:30:00Z")]);
        write(MIXED, &[during, message("2026-12-23T18:00:00Z", "mine")]);
        write(PERSON, &[message("2026-12-23T10:01:00Z", "also mine")]);
        fs::write(project.join(format!("{GOAT}0.jsonl")), "x").unwrap();
        home
    }

    fn names(home: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(home.join("projects/-synthetic-project"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn in_a_shared_home_only_goats_own_session_goes() {
        let home = mixed_home();
        let before = names(home.path());
        assert_eq!(
            remove(home.path(), &removal(MIXED)).unwrap(),
            SessionRemoved::UsedElsewhere
        );
        assert_eq!(names(home.path()), before);
        let gone = SessionRemoved::Removed { databases: vec![] };
        assert_eq!(remove(home.path(), &removal(GOAT)).unwrap(), gone);
        assert_eq!(
            names(home.path()),
            [
                format!("{GOAT}0.jsonl"),
                format!("{MIXED}.jsonl"),
                format!("{PERSON}.jsonl")
            ]
        );
        assert_eq!(
            remove(home.path(), &removal(GOAT)).unwrap(),
            SessionRemoved::Missing { databases: vec![] }
        );
    }

    #[test]
    fn a_session_that_cannot_be_compared_or_named_is_kept() {
        let home = mixed_home();
        let path = home
            .path()
            .join(format!("projects/-synthetic-project/{GOAT}.jsonl"));
        for text in [
            "{",
            r#"{"type":"user","entrypoint":"goat2","message":{"content":"no time"}}"#,
            r#"{"type":"user","timestamp":"2026-12-23T10:01:00Z","message":{"content":"by whom"}}"#,
        ] {
            fs::write(&path, text).unwrap();
            assert_eq!(
                remove(home.path(), &removal(GOAT)).unwrap(),
                SessionRemoved::NotComparable
            );
        }
        assert!(path.exists());
        for id in ["", "*", "..", "../-synthetic-project"] {
            assert_eq!(
                remove(home.path(), &removal(id)).unwrap(),
                SessionRemoved::Unsupported
            );
        }
    }

    #[test]
    fn only_a_prompt_goat_sent_is_goats() {
        let entry = |uuid: &str, at: &str, entrypoint: &str| json!({"type": "user", "uuid": uuid, "timestamp": at, "entrypoint": entrypoint});
        let removal = removal(GOAT);
        let told = |entry: &Value| sent_by_goat(entry, &removal);
        assert_eq!(told(&json!({"uuid": "known"})), Some(true));
        assert_eq!(
            told(&entry("steer", "2026-12-23T10:01:00Z", "goat2")),
            Some(true)
        );
        // The person's own terminal and editor, also during a run, and half a minute after one.
        for client in ["cli", "claude-vscode", "sdk-cli"] {
            let theirs = entry("x", "2026-12-23T10:01:00Z", client);
            assert_eq!(told(&theirs), Some(false), "{client}");
        }
        assert_eq!(
            told(&entry("x", "2026-12-23T10:05:30Z", "goat2")),
            Some(false)
        );
        assert_eq!(
            told(&json!({"uuid": "x", "timestamp": "2026-12-23T10:01:00Z"})),
            None
        );
    }
}
