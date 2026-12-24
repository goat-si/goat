//! Removing one Antigravity conversation from GOAT's own Antigravity profile
//! ([goat2_engine_api::EngineFactory::remove_session]). Antigravity keeps it in
//! `<profile>/antigravity-acp/brain/<session>/`, and files named after the session can sit in the
//! folders beside `brain`. Read from GOAT's transcript reader and not checked with a signed-in
//! Antigravity when this was written (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).

use std::fs;
use std::path::{Path, PathBuf};

use goat2_engine_api::{EngineError, SessionRemoval, SessionRemoved};
use serde_json::Value;

use super::antigravity_transcript::{is_valid_session_id, transcript_path};

/// Remove the session and the subagent conversations it started, unless someone also used it
/// outside GOAT.
pub(crate) fn remove(
    profile: &Path,
    removal: &SessionRemoval,
) -> Result<SessionRemoved, EngineError> {
    let id = removal.session.id.to_ascii_lowercase();
    if profile.as_os_str().is_empty() || !is_valid_session_id(&id) {
        return Ok(SessionRemoved::Unsupported);
    }
    let failed = |error: std::io::Error| {
        EngineError::Transport(format!(
            "removing the Antigravity session: {}",
            error.kind()
        ))
    };
    let data = profile.join("antigravity-acp");
    let own = named(&data, &id).map_err(failed)?;
    if own.is_empty() {
        return Ok(SessionRemoved::Missing {
            databases: Vec::new(),
        });
    }
    match transcript_path(profile, &id).and_then(|path| only_goats(&path, removal)) {
        Some(true) => {}
        Some(false) => return Ok(SessionRemoved::UsedElsewhere),
        None => return Ok(SessionRemoved::NotComparable),
    }
    // An agent can write into its session's folder, so a file there does not prove that a subagent was
    // started here. GOAT's log and the child's own messages have to agree.
    let mut paths = Vec::new();
    for child in children(&data.join("brain").join(&id)).map_err(failed)? {
        let ours = removal
            .history
            .subagents
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&child));
        let files = named(&data, &child).map_err(failed)?;
        if files.is_empty() {
            continue;
        }
        if !ours
            || transcript_path(profile, &child).and_then(|path| only_goats(&path, removal))
                != Some(true)
        {
            return Ok(SessionRemoved::NotComparable);
        }
        paths.extend(files);
    }
    // The session itself goes last: while it exists, a removal that was cut short is found again.
    paths.extend(own);
    for path in paths {
        let gone = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        gone.map_err(failed)?;
    }
    Ok(SessionRemoved::Removed {
        databases: Vec::new(),
    })
}

/// Everything one level below `data`'s folders that is named after exactly this session: `<id>` or
/// `<id>.<extension>`, the `brain` folder last. Links are left alone.
fn named(data: &Path, id: &str) -> std::io::Result<Vec<PathBuf>> {
    let folders = match fs::read_dir(data) {
        Ok(folders) => folders,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut found = Vec::new();
    for folder in folders {
        let folder = folder?;
        if !folder.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(folder.path())? {
            let entry = entry?;
            let ours = entry.file_name().to_str().is_some_and(|name| {
                let name = name.to_ascii_lowercase();
                name.strip_prefix(id)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            });
            if ours && !entry.file_type()?.is_symlink() {
                found.push(entry.path());
            }
        }
    }
    found.sort_by_key(|path| {
        path.parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "brain")
    });
    Ok(found)
}

/// The subagent conversations the session's folder records.
fn children(brain: &Path) -> std::io::Result<Vec<String>> {
    let entries = match fs::read_dir(brain.join(".system_generated").join("subagents")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut found = Vec::new();
    for entry in entries {
        let name = entry?.file_name();
        if let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json"))
            && is_valid_session_id(id)
        {
            found.push(id.to_ascii_lowercase());
        }
    }
    Ok(found)
}

/// Whether every message was sent while GOAT ran a turn. None when that cannot be told. The profile is
/// GOAT's own, and GOAT runs no turn while the person has the session open in the terminal app, so the
/// time tells whose a message is.
fn only_goats(transcript: &Path, removal: &SessionRemoval) -> Option<bool> {
    for line in fs::read_to_string(transcript).ok()?.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let step: Value = serde_json::from_str(line).ok()?;
        if step["type"] == "USER_INPUT" {
            let at = crate::items::parse_rfc3339_ms(step["created_at"].as_str()?)?;
            if !removal.history.during_run(at) && !removal.history.during_inherited_run(at) {
                return Some(false);
            }
        }
    }
    Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{EngineDriver, EngineRef, ProviderInstanceId};

    const GOAT: &str = "11111111-1111-4111-8111-111111111111";
    const CHILD: &str = "22222222-2222-4222-8222-222222222222";
    const OTHER: &str = "33333333-3333-4333-8333-333333333333";

    fn removal(id: &str) -> SessionRemoval {
        SessionRemoval {
            session: EngineRef {
                driver: EngineDriver::Antigravity,
                id: id.into(),
            },
            target: goat2_engine_api::ProviderTarget {
                instance_id: ProviderInstanceId::new("antigravity"),
                launch: None,
                home: None,
                shared_home: None,
                server_url: None,
                server_password: None,
            },
            history: goat2_engine_api::SessionHistory {
                runs: vec![(1_798_020_000_000, 1_798_020_300_000)],
                subagents: [CHILD.to_owned()].into(),
                ..Default::default()
            },
        }
    }

    fn session(profile: &Path, id: &str, at: &str) {
        let path = profile.join(format!(
            "antigravity-acp/brain/{id}/.system_generated/logs/transcript.jsonl"
        ));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            format!(
                "{{\"type\":\"USER_INPUT\",\"created_at\":\"{at}\"}}\n{{\"type\":\"GENERIC\",\"content\":\"CANARY\"}}\n"
            ),
        )
        .unwrap();
        let folder = profile.join("antigravity-acp/conversations");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("{id}.pb")), "CANARY").unwrap();
    }

    /// Five seconds into the run, and half a minute after it.
    const DURING: &str = "2026-12-23T10:00:05Z";
    const AFTER: &str = "2026-12-23T10:05:30Z";

    #[test]
    fn one_session_and_its_subagents_go_and_others_stay() {
        let profile = tempfile::tempdir().unwrap();
        for id in [GOAT, CHILD, OTHER] {
            session(profile.path(), id, DURING);
        }
        let subagents = profile.path().join(format!(
            "antigravity-acp/brain/{GOAT}/.system_generated/subagents"
        ));
        fs::create_dir_all(&subagents).unwrap();
        fs::write(subagents.join(format!("{CHILD}.json")), "{}").unwrap();

        // A record of a session GOAT did not see start here proves nothing, so nothing goes.
        let planted = subagents.join(format!("{OTHER}.json"));
        fs::write(&planted, "{}").unwrap();
        assert_eq!(
            remove(profile.path(), &removal(GOAT)).unwrap(),
            SessionRemoved::NotComparable
        );
        fs::remove_file(planted).unwrap();

        let gone = SessionRemoved::Removed { databases: vec![] };
        assert_eq!(remove(profile.path(), &removal(GOAT)).unwrap(), gone);
        let data = profile.path().join("antigravity-acp");
        for id in [GOAT, CHILD] {
            assert!(named(&data, id).unwrap().is_empty(), "{id}");
        }
        assert_eq!(named(&data, OTHER).unwrap().len(), 2);
    }

    #[test]
    fn a_session_used_elsewhere_or_without_a_transcript_is_kept() {
        let profile = tempfile::tempdir().unwrap();
        session(profile.path(), GOAT, AFTER);
        assert_eq!(
            remove(profile.path(), &removal(GOAT)).unwrap(),
            SessionRemoved::UsedElsewhere
        );
        fs::remove_file(transcript_path(profile.path(), GOAT).unwrap()).unwrap();
        assert_eq!(
            remove(profile.path(), &removal(GOAT)).unwrap(),
            SessionRemoved::NotComparable
        );
        assert_eq!(
            remove(profile.path(), &removal("../brain")).unwrap(),
            SessionRemoved::Unsupported
        );
    }
}
