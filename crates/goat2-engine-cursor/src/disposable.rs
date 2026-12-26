//! The files cursor-agent keeps of an ACP session, and when GOAT may remove them.
//!
//! Every `session/new` makes `<config>/acp-sessions/<id>/` (`store.db`, `meta.json`), and the ACP server has no
//! `session/delete` (cursor-agent 2026.12.23). A title or commit message needs a session for one answer, so
//! without this each of them stayed in the person's `session/list` for good.
//!
//! Nothing here follows a link or trusts a path from the agent: a session id is a hyphenated UUID, the
//! folder must be a real folder in a real `acp-sessions`, and it must be younger than the launch of the
//! agent that named it, since a folder that was there before is somebody else's.
use crate::args::{CursorDirs, one_answer_token, project_slug};
use goat2_engine_acp::disposable::DisposableOwner;
use goat2_engine_api::{EngineError, SessionHistory, SessionRemoval, SessionRemoved};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SESSIONS_DIR: &str = "acp-sessions";
/// The kernel stamps a new folder with the time of its last clock tick, up to 10 ms ago.
const BIRTH_SLACK: Duration = Duration::from_millis(20);
/// Most entries looked at in one session's folder.
const MAX_ENTRIES: usize = 10_000;

/// A hyphenated lowercase UUID, the only session id cursor-agent makes (`crypto.randomUUID`).
pub(crate) fn is_session_id(id: &str) -> bool {
    id.parse::<uuid::Uuid>()
        .is_ok_and(|uuid| uuid.to_string() == id)
}

/// Where a session's agent was launched, and when.
#[derive(Debug, Clone)]
pub(crate) struct Launched {
    at: SystemTime,
    pub(crate) cwd: PathBuf,
    /// `cwd` resolved then: the one-answer folder is gone when its session ends.
    pub(crate) resolved: Option<PathBuf>,
}

/// The one-answer sessions this session's process opened.
#[derive(Debug, Default)]
pub struct Sessions {
    launched: Mutex<Option<Launched>>,
    opened: Mutex<HashMap<String, uuid::Uuid>>,
}

impl Sessions {
    /// The agent is about to start in `cwd`.
    pub(crate) fn launching(&self, cwd: &Path) {
        *self.launched.lock().unwrap_or_else(PoisonError::into_inner) = Some(Launched {
            at: SystemTime::now(),
            cwd: cwd.to_path_buf(),
            resolved: cwd.canonicalize().ok(),
        });
    }

    pub(crate) fn launched(&self) -> Option<Launched> {
        self.launched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn opened(&self, session: &str, owner: &DisposableOwner) {
        if is_session_id(session) {
            self.opened
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(session.to_owned(), owner.token());
        }
    }

    /// Remove what `owner`'s ended session left: its folder, and the project folder Cursor made for
    /// the one-answer folder it ran in.
    pub(crate) fn ended(&self, dirs: &CursorDirs, session: &str, owner: &DisposableOwner) {
        let recorded = self
            .opened
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(session);
        let Some(launched) = self.launched().filter(|_| recorded == Some(owner.token())) else {
            return;
        };
        // A folder that stays is no failure of the answer; it is only left behind.
        let _ = remove_young(&dirs.config.join(SESSIONS_DIR), session, launched.at);
        if one_answer_token(&launched.cwd) != Some(owner.token()) {
            return;
        }
        for cwd in std::iter::once(&launched.cwd).chain(launched.resolved.as_ref()) {
            if let Some(slug) = project_slug(cwd) {
                let _ = remove_young(&dirs.data.join("projects"), &slug, launched.at);
            }
        }
    }
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        meta.is_dir() && !goat2_engine_api::private_fs::is_link_or_reparse_point(&meta)
    })
}

/// Whether both are the same file or folder.
#[cfg(unix)]
pub(crate) fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(not(unix))]
pub(crate) fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    matches!((a.created(), b.created()), (Ok(a), Ok(b)) if a == b) && a.len() == b.len()
}

/// Remove `parent/name`, both real folders, when it was made after `since`.
fn remove_young(parent: &Path, name: &str, since: SystemTime) -> io::Result<()> {
    let path = parent.join(name);
    if !is_real_dir(parent) || !is_real_dir(&path) {
        return Ok(());
    }
    // A file system that keeps no birth time proves nothing: the folder stays.
    let checked = fs::symlink_metadata(&path)?;
    if checked.created()? + BIRTH_SLACK < since {
        return Ok(());
    }
    remove_checked(&path, &checked)
}

/// Delete the folder at `path`, `checked` before, under a name nobody opens. Anything else that took
/// its place since then goes back. Links inside it are removed, not followed.
fn remove_checked(path: &Path, checked: &fs::Metadata) -> io::Result<()> {
    let aside = path.with_file_name(format!(".goat2-removed-{}", uuid::Uuid::new_v4().simple()));
    fs::rename(path, &aside)?;
    if is_real_dir(&aside) && same_file(checked, &fs::symlink_metadata(&aside)?) {
        fs::remove_dir_all(&aside)
    } else {
        fs::rename(&aside, path)
    }
}

fn unix_ms(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The newest write in a session's folder. None when it holds something other than plain files and
/// folders, or too much to look at.
fn newest_write(folder: &Path) -> io::Result<Option<SystemTime>> {
    let mut newest = UNIX_EPOCH;
    let mut seen = 0;
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            seen += 1;
            if seen > MAX_ENTRIES || !(meta.is_dir() || meta.is_file()) {
                return Ok(None);
            }
            if meta.is_dir() {
                folders.push(entry.path());
            } else {
                newest = newest.max(meta.modified()?);
            }
        }
    }
    Ok(Some(newest))
}

/// Remove one thread's session ([goat2_engine_api::EngineFactory::remove_session]) when every turn
/// in it was GOAT's. Cursor's store keeps no time per turn, and another ACP client can open the same
/// session, so the proof is the folder's own life: made and last written within one run of the
/// thread. A session that lived longer is kept.
pub(crate) fn remove(
    dirs: &CursorDirs,
    removal: &SessionRemoval,
) -> Result<SessionRemoved, EngineError> {
    let id = removal.session.id.as_str();
    if !is_session_id(id) {
        return Ok(SessionRemoved::Unsupported);
    }
    let failed = |error: io::Error| {
        EngineError::Transport(format!("removing the Cursor session: {}", error.kind()))
    };
    let parent = dirs.config.join(SESSIONS_DIR);
    let path = parent.join(id);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(SessionRemoved::Missing {
                databases: Vec::new(),
            });
        }
        Err(error) => return Err(failed(error)),
        Ok(_) if !is_real_dir(&parent) || !is_real_dir(&path) => {
            return Ok(SessionRemoved::NotComparable);
        }
        Ok(_) => {}
    }
    let checked = fs::symlink_metadata(&path).map_err(failed)?;
    let Some(written) = newest_write(&path).map_err(failed)?.map(unix_ms) else {
        return Ok(SessionRemoved::NotComparable);
    };
    if !removal.history.during_run(written) && !removal.history.during_inherited_run(written) {
        return Ok(SessionRemoved::UsedElsewhere);
    }
    let Ok(born) = checked.created() else {
        return Ok(SessionRemoved::NotComparable);
    };
    let within_one_run = removal.history.runs.iter().any(|run| {
        let run = SessionHistory {
            runs: vec![*run],
            ..Default::default()
        };
        run.during_run(unix_ms(born)) && run.during_run(written)
    });
    if !within_one_run {
        return Ok(SessionRemoved::NotComparable);
    }
    remove_checked(&path, &checked).map_err(failed)?;
    Ok(SessionRemoved::Removed {
        databases: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{EngineDriver, EngineRef};
    use goat2_engine_api::ProviderTarget;

    const ID: &str = "6f0c1c52-7c1e-4d0b-9a35-1f0f3f1f7a11";

    fn session(dir: &Path) -> (CursorDirs, PathBuf) {
        let dirs = CursorDirs {
            config: dir.join("config"),
            data: dir.join("data"),
        };
        let path = dirs.config.join(SESSIONS_DIR).join(ID);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("store.db"), "x").unwrap();
        (dirs, path)
    }

    #[test]
    fn only_a_uuid_is_a_session_id() {
        assert!(is_session_id(ID));
        for id in [
            "",
            "..",
            "../x",
            "cursor-session",
            "6F0C1C52-7C1E-4D0B-9A35-1F0F3F1F7A11",
            "6f0c1c527c1e4d0b9a351f0f3f1f7a11",
            "{6f0c1c52-7c1e-4d0b-9a35-1f0f3f1f7a11}",
        ] {
            assert!(!is_session_id(id), "{id}");
        }
    }

    #[test]
    fn only_the_owner_of_an_opened_session_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let owner = DisposableOwner::new();
        let sessions = Sessions::default();
        sessions.launching(dir.path());
        let (dirs, path) = session(dir.path());
        sessions.ended(&dirs, ID, &owner);
        assert!(path.exists(), "never opened");
        sessions.opened(ID, &owner);
        sessions.ended(&dirs, ID, &DisposableOwner::new());
        assert!(path.exists(), "another owner");
        sessions.opened(ID, &owner);
        sessions.ended(&dirs, ID, &owner);
        assert!(!path.exists());
        let left: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn the_project_folder_of_a_one_answer_folder_goes_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let owner = DisposableOwner::new();
        let cwd = std::env::temp_dir().join(format!("goat2-acp-text-{}", owner.token()));
        let sessions = Sessions::default();
        sessions.launching(&cwd);
        let (dirs, _) = session(dir.path());
        let projects = dirs.data.join("projects");
        let own = projects.join(project_slug(&cwd).unwrap());
        let other = projects.join("home-person-work");
        fs::create_dir_all(own.join("terminals")).unwrap();
        fs::create_dir_all(&other).unwrap();
        sessions.opened(ID, &owner);
        sessions.ended(&dirs, ID, &owner);
        assert!(!own.exists());
        assert!(other.exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_left_alone() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let owner = DisposableOwner::new();
        let sessions = Sessions::default();
        sessions.launching(dir.path());
        let kept = dir.path().join("kept");
        fs::create_dir_all(kept.join(ID)).unwrap();
        let (dirs, path) = session(dir.path());
        fs::remove_dir_all(&path).unwrap();
        symlink(kept.join(ID), &path).unwrap();
        sessions.opened(ID, &owner);
        sessions.ended(&dirs, ID, &owner);
        assert!(kept.join(ID).exists() && path.is_symlink());
        // The whole folder of sessions is a link.
        let folder = dirs.config.join(SESSIONS_DIR);
        fs::remove_dir_all(&folder).unwrap();
        symlink(&kept, &folder).unwrap();
        sessions.opened(ID, &owner);
        sessions.ended(&dirs, ID, &owner);
        assert!(kept.join(ID).exists());
    }

    #[test]
    fn a_folder_that_took_the_checked_ones_place_stays() {
        let dir = tempfile::tempdir().unwrap();
        let (_, path) = session(dir.path());
        let checked = fs::symlink_metadata(&path).unwrap();
        // The first folder still exists elsewhere, so its identity cannot be reused.
        fs::rename(&path, dir.path().join("moved")).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("store.db"), "another session").unwrap();
        remove_checked(&path, &checked).unwrap();
        assert_eq!(
            fs::read_to_string(path.join("store.db")).unwrap(),
            "another session"
        );
    }

    #[test]
    fn a_threads_session_goes_only_when_its_life_was_one_run() {
        let dir = tempfile::tempdir().unwrap();
        let (dirs, path) = session(dir.path());
        let now = unix_ms(SystemTime::now());
        let removal = |id: &str, runs: Vec<(i64, i64)>| SessionRemoval {
            session: EngineRef {
                driver: EngineDriver::Cursor,
                id: id.into(),
            },
            target: ProviderTarget {
                instance_id: "cursor".into(),
                launch: None,
                home: None,
                shared_home: None,
                server_url: None,
                server_password: None,
            },
            history: SessionHistory {
                runs,
                ..Default::default()
            },
        };
        let minute = 60_000;
        let result = |id: &str, runs| remove(&dirs, &removal(id, runs)).unwrap();
        assert_eq!(result("../x", vec![]), SessionRemoved::Unsupported);
        assert_eq!(
            result("11111111-2222-4333-8444-555555555555", vec![]),
            SessionRemoved::Missing { databases: vec![] }
        );
        assert_eq!(
            result(ID, vec![(now - 2 * minute, now - minute)]),
            SessionRemoved::UsedElsewhere
        );
        assert!(path.exists());
        // Written during a run, but made before it: turns between them are not GOAT's to judge.
        let file = fs::File::options()
            .write(true)
            .open(path.join("store.db"))
            .unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(600))
            .unwrap();
        assert_eq!(
            result(
                ID,
                vec![
                    (now - minute, now + minute),
                    (now + 5 * minute, now + 15 * minute)
                ]
            ),
            SessionRemoved::NotComparable
        );
        assert!(path.exists());
        assert_eq!(
            result(ID, vec![(now - minute, now + 15 * minute)]),
            SessionRemoved::Removed { databases: vec![] }
        );
        assert!(!path.exists());
    }
}
