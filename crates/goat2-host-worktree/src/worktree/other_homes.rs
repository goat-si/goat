//! Worktrees another GOAT app on this machine still uses (P5-07, GOAT 1 `otherGoatHomes.ts`
//! `otherHomeReason` / `readOtherHomeBindings` @ origin/dev `905c3e48af9`).
//!
//! One GOAT 2 server runs per data dir, and a Dev, a Nightly and a release server sit side by side in
//! the user's home (`~/.goat2`, `~/.goat2-dev`, `~/.goat2-release`); GOAT 1 keeps its homes
//! beside them (`~/.goat`, its `desktop` and `desktop-nightly` homes, the legacy `~/.t3` and an
//! explicit `GOAT_HOME`). A worktrees folder configured the same in two of them, or a thread of one bound to
//! another's checkout, must never let this server's cleanup remove the other's worktree. The homes
//! are the siblings of this data dir (so a test host's scratch data dir only ever sees its own
//! scratch siblings), and what binds a worktree there is what each one records:
//!
//! - a GOAT 2 data dir: its managed worktree records (`worktrees/managed.json`) and every thread card's
//!   `workspace.worktreePath` (`threads/<id>/card.json`);
//! - a GOAT 1 home: `orchestration_v2_projection_threads` `$.worktreePath` in `userdata/` and `dev/`
//!   `statev2.sqlite`, read-only, the query of GOAT 1's `AuxiliarySqliteWorkerSource.ts`.
//!
//! As GOAT 1, only a confirmed absence is skipped: a home whose records exist but cannot be read keeps
//! every worktree ("could not be checked"), the safe side.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The path resolved through symbolic links, its missing tail kept (as the host's holder match).
fn real(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if parent != path => real(parent).join(name),
            _ => path.to_path_buf(),
        },
    }
}

/// [real], case-folded except on Linux (as the host's holder match folds paths).
fn fold_real(path: &Path) -> String {
    let s = real(path).to_string_lossy().into_owned();
    if cfg!(target_os = "linux") {
        s
    } else {
        s.to_lowercase()
    }
}

/// The worktree paths of a data dir's `worktrees/managed.json` (version 1 records, or the legacy
/// array); `None` for anything else.
fn managed_paths(bytes: &[u8]) -> Option<Vec<String>> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let records = match &value {
        serde_json::Value::Array(records) => records,
        serde_json::Value::Object(file)
            if file.get("version").and_then(|v| v.as_u64()) == Some(1) =>
        {
            file.get("records")?.as_array()?
        }
        _ => return None,
    };
    records
        .iter()
        .map(|r| {
            r.get("worktreePath")
                .and_then(|p| p.as_str())
                .map(str::to_owned)
        })
        .collect()
}

/// What the other homes on this machine bind.
#[derive(Debug, Clone, Default)]
pub struct OtherHomeBindings {
    /// Every worktree path another home records, resolved through symbolic links and case-folded as
    /// the holder match does.
    worktree_paths: HashSet<String>,
    /// Records that exist and could not be read; while any is listed every worktree stays.
    pub unreadable: Vec<PathBuf>,
}

/// GOAT 1 `otherHomeReason`: why another home keeps the worktree at `path`, if it does.
impl OtherHomeBindings {
    pub fn reason(&self, path: &Path) -> Option<String> {
        if !self.unreadable.is_empty() {
            return Some("another GOAT app's data on this machine could not be checked".into());
        }
        let root = fold_real(path);
        let prefix = format!("{root}{}", std::path::MAIN_SEPARATOR);
        self.worktree_paths
            .iter()
            .any(|bound| *bound == root || bound.starts_with(&prefix))
            .then(|| "another GOAT app on this machine uses this worktree".into())
    }

    fn bind(&mut self, raw: &str) {
        let raw = raw.trim();
        if !raw.is_empty() && Path::new(raw).is_absolute() {
            self.worktree_paths.insert(fold_real(Path::new(raw)));
        }
    }
}

/// Reads what the homes beside `own_data_dir` bind (blocking; call it from `spawn_blocking`).
pub fn read(own_data_dir: &Path) -> OtherHomeBindings {
    let mut out = OtherHomeBindings::default();
    let own = real(own_data_dir);
    let Some(base) = own.parent() else {
        return out;
    };
    let mut goat2_homes: Vec<PathBuf> = Vec::new();
    match std::fs::read_dir(base) {
        Ok(entries) => {
            for entry in entries {
                let Ok(entry) = entry else {
                    out.unreadable.push(base.into());
                    continue;
                };
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name == ".goat2" || name.starts_with(".goat2-") {
                    let path = entry.path();
                    if real(&path) != own && path.is_dir() {
                        goat2_homes.push(path);
                    }
                }
            }
        }
        // The home folder itself could not be listed: nothing is known about the other homes.
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => out.unreadable.push(base.into()),
        Err(_) => {}
    }
    goat2_homes.sort();
    for home in goat2_homes {
        read_goat2_home(&home, &mut out);
    }
    let mut goat1_homes = vec![
        base.join(".goat"),
        base.join(".goat").join("desktop"),
        base.join(".goat").join("desktop-nightly"),
        base.join(".t3"),
    ];
    if let Some(explicit) = std::env::var_os("GOAT_HOME").map(PathBuf::from)
        && explicit.is_absolute()
        && !goat1_homes.contains(&explicit)
    {
        goat1_homes.push(explicit);
    }
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for home in goat1_homes {
        for state in ["userdata", "dev"] {
            let file = home.join(state).join("statev2.sqlite");
            match std::fs::symlink_metadata(&file) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    out.unreadable.push(file);
                    continue;
                }
                Ok(_) => {}
            }
            if seen.insert(real(&file)) {
                read_goat1_database(&file, &mut out);
            }
        }
    }
    out
}

/// [read] off the async runtime; a read that did not finish keeps every worktree.
pub async fn read_async(own_data_dir: PathBuf) -> OtherHomeBindings {
    let fallback = own_data_dir.clone();
    tokio::task::spawn_blocking(move || read(&own_data_dir))
        .await
        .unwrap_or_else(|_| OtherHomeBindings {
            unreadable: vec![fallback],
            ..OtherHomeBindings::default()
        })
}

fn read_goat2_home(home: &Path, out: &mut OtherHomeBindings) {
    let managed = home.join("worktrees").join("managed.json");
    match std::fs::read(&managed) {
        Ok(bytes) => match managed_paths(&bytes) {
            Some(paths) => paths.iter().for_each(|p| out.bind(p)),
            None => out.unreadable.push(managed),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => out.unreadable.push(managed),
    }
    let threads = home.join("threads");
    let entries = match std::fs::read_dir(&threads) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(_) => {
            out.unreadable.push(threads);
            return;
        }
    };
    for entry in entries {
        let Ok(entry) = entry else {
            out.unreadable.push(threads.clone());
            return;
        };
        let card = entry.path().join("card.json");
        let bytes = match std::fs::read(&card) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                out.unreadable.push(card);
                continue;
            }
        };
        match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(value) => match card_folder(&value) {
                Ok(Some(path)) => out.bind(path),
                Ok(None) => {}
                Err(UnknownCard) => out.unreadable.push(card),
            },
            Err(_) => out.unreadable.push(card),
        }
    }
}

/// A thread's card in a shape this version does not know.
struct UnknownCard;

/// The folder a thread's card names, as this host matches its own threads: the worktree, else the
/// folder it works in. The store writes {"v", "card", "fold"}; a bare card is an older file.
fn card_folder(value: &serde_json::Value) -> Result<Option<&str>, UnknownCard> {
    use serde_json::Value;
    let fields = match (value.get("card"), value.get("v")) {
        (Some(card), _) => card,
        (None, Some(_)) => return Err(UnknownCard),
        (None, None) => value,
    };
    let workspace = match fields.as_object().ok_or(UnknownCard)?.get("workspace") {
        None | Some(Value::Null) => return Ok(None),
        Some(workspace) => workspace.as_object().ok_or(UnknownCard)?,
    };
    let folder = |key| match workspace.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(path)) => Ok(Some(path.as_str())),
        Some(_) => Err(UnknownCard),
    };
    let (worktree, root) = (folder("worktreePath")?, folder("root")?);
    Ok(worktree.or(root))
}

fn read_goat1_database(file: &Path, out: &mut OtherHomeBindings) {
    const MAX_GOAT1_ROWS: usize = 100_000;
    use rusqlite::{Connection, OpenFlags};
    let read = || -> rusqlite::Result<Vec<String>> {
        let db = Connection::open_with_flags(
            file,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        let mut statement = db.prepare(
            "SELECT json_extract(payload_json, '$.worktreePath') FROM orchestration_v2_projection_threads \
             WHERE json_extract(payload_json, '$.worktreePath') IS NOT NULL",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        // GOAT 1 reads at most 100,000 rows (AuxiliarySqliteWorkerSource.ts); more fails closed.
        let paths: Vec<String> = rows.take(MAX_GOAT1_ROWS + 1).collect::<Result<_, _>>()?;
        if paths.len() > MAX_GOAT1_ROWS {
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(paths)
    };
    match read() {
        Ok(paths) => {
            for path in paths {
                out.bind(&path);
            }
        }
        Err(_) => out.unreadable.push(file.to_path_buf()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A scratch home: this server's data dir and a sibling worktree in a shared folder.
    fn home() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join(".goat2");
        std::fs::create_dir_all(own.join("worktrees")).unwrap();
        let wt = dir.path().join("shared-worktrees").join("repo").join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        (dir, own, wt)
    }

    #[test]
    fn a_sibling_goat2_home_that_records_the_worktree_keeps_it() {
        let (dir, own, wt) = home();
        assert_eq!(read(&own).reason(&wt), None, "no other home yet");
        // Our own records never count against us.
        std::fs::write(
            own.join("worktrees/managed.json"),
            serde_json::json!({"version": 1, "records": [{"worktreePath": wt}]}).to_string(),
        )
        .unwrap();
        assert_eq!(read(&own).reason(&wt), None);
        let dev = dir.path().join(".goat2-dev");
        std::fs::create_dir_all(dev.join("worktrees")).unwrap();
        std::fs::write(
            dev.join("worktrees/managed.json"),
            serde_json::json!({"version": 1, "records": [{"worktreePath": wt, "threadId": "t"}]})
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            read(&own).reason(&wt).as_deref(),
            Some("another GOAT app on this machine uses this worktree")
        );
    }

    #[test]
    fn a_card_as_the_thread_store_writes_it_binds_its_worktree() {
        let (dir, own, wt) = home();
        let thread = dir.path().join(".goat2-dev/threads/thr_1");
        std::fs::create_dir_all(&thread).unwrap();
        std::fs::write(
            thread.join("card.json"),
            serde_json::json!({"v": 1, "card": {"workspace": {"worktreePath": wt}}, "fold": {}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            read(&own).reason(&wt).as_deref(),
            Some("another GOAT app on this machine uses this worktree")
        );
        // A thread that only names the folder it works in.
        let write = |card: serde_json::Value| {
            std::fs::write(thread.join("card.json"), card.to_string()).unwrap();
            read(&own).reason(&wt)
        };
        let root = serde_json::json!({"root": wt.join("sub"), "worktreePath": null});
        let found = write(serde_json::json!({"v": 1, "card": {"workspace": root}}));
        assert_eq!(
            found.as_deref(),
            Some("another GOAT app on this machine uses this worktree")
        );
        assert_eq!(write(serde_json::json!({"v": 1, "card": {}})), None);
        // A shape nobody knows says nothing, so every worktree stays.
        for odd in [
            serde_json::json!({"v": 9, "card": null}),
            serde_json::json!([]),
            serde_json::json!({"v": 9, "thread": {"workspace": {"root": "/x"}}}),
            serde_json::json!({"v": 9, "card": {"workspace": "/x"}}),
            serde_json::json!({"v": 9, "card": {"workspace": {"worktreePath": {"path": "/x"}}}}),
        ] {
            assert_eq!(
                write(odd).as_deref(),
                Some("another GOAT app's data on this machine could not be checked")
            );
        }
    }

    #[test]
    fn a_thread_card_of_another_home_binds_a_folder_inside_the_worktree() {
        let (dir, own, wt) = home();
        let release = dir.path().join(".goat2-release");
        let thread = release.join("threads").join("thr_1");
        std::fs::create_dir_all(&thread).unwrap();
        std::fs::write(
            thread.join("card.json"),
            serde_json::json!({"workspace": {"worktreePath": wt.join("packages/app")}}).to_string(),
        )
        .unwrap();
        assert!(read(&own).reason(&wt).is_some());
        // A different worktree beside it is not held.
        let other = wt.with_file_name("other");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(read(&own).reason(&other), None);
    }

    #[test]
    fn records_that_cannot_be_read_keep_every_worktree() {
        let (dir, own, wt) = home();
        let dev = dir.path().join(".goat2-dev");
        std::fs::create_dir_all(dev.join("threads/thr_bad")).unwrap();
        std::fs::write(dev.join("threads/thr_bad/card.json"), b"{not json").unwrap();
        let bindings = read(&own);
        assert_eq!(bindings.unreadable.len(), 1, "{bindings:?}");
        assert_eq!(
            bindings.reason(&wt).as_deref(),
            Some("another GOAT app's data on this machine could not be checked")
        );
    }

    #[test]
    fn a_goat1_home_database_binds_its_threads_worktrees() {
        let (dir, own, wt) = home();
        let state = dir.path().join(".goat/desktop/userdata");
        std::fs::create_dir_all(&state).unwrap();
        let db = rusqlite::Connection::open(state.join("statev2.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE orchestration_v2_projection_threads (payload_json TEXT NOT NULL);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES (?1), ('{}')",
            [serde_json::json!({"worktreePath": wt}).to_string()],
        )
        .unwrap();
        drop(db);
        assert!(read(&own).reason(&wt).is_some());
        // A GOAT 1 database of another shape cannot be checked: keep everything.
        let legacy = dir.path().join(".t3/userdata");
        std::fs::create_dir_all(&legacy).unwrap();
        rusqlite::Connection::open(legacy.join("statev2.sqlite"))
            .unwrap()
            .execute_batch("CREATE TABLE other (x INTEGER);")
            .unwrap();
        let other = wt.with_file_name("other");
        std::fs::create_dir_all(&other).unwrap();
        assert!(read(&own).reason(&other).is_some());
    }
}
