#![cfg(windows)]

use std::collections::BTreeMap;
use std::fs;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use goat2_engine_api::{private_fs, verbatim, windows_junction};
use goat2_engine_codex::home_layout::{
    FallbackMode, HomeLayout, HomeLayoutError, OVERLAY_MANIFEST_NAME,
    materialize_overlay_simulated, resolve,
};

const FIRST_SIGN_IN: &str = "{\"account\": \"first\"}";
const SECOND_SIGN_IN: &str = "{\"account\": \"second\"}";
const DATABASE_FILES: [&str; 4] = [
    "state_5.sqlite",
    "state_5.sqlite-wal",
    "state_5.sqlite-shm",
    "Logs_2.SQLITE",
];

struct Homes {
    _dir: tempfile::TempDir,
    root: PathBuf,
    shared: PathBuf,
    second: PathBuf,
}

fn homes() -> Homes {
    let dir = tempfile::tempdir().unwrap();
    let root = verbatim::plain_path(&dir.path().canonicalize().unwrap()).into_owned();
    let shared = root.join("shared");
    fs::create_dir_all(shared.join("sessions")).unwrap();
    fs::create_dir_all(shared.join("skills").join("review")).unwrap();
    fs::write(shared.join("sessions").join("one.jsonl"), "first work").unwrap();
    fs::write(shared.join("skills/review/SKILL.md"), "a skill").unwrap();
    fs::write(shared.join("config.toml"), "model = \"x\"").unwrap();
    fs::write(shared.join("auth.json"), FIRST_SIGN_IN).unwrap();
    fs::write(shared.join("models_cache.json"), "{}").unwrap();
    Homes {
        _dir: dir,
        second: root.join("second"),
        shared,
        root,
    }
}

impl Homes {
    fn layout(&self) -> HomeLayout {
        resolve(Some(&self.shared), Some(&self.second), &self.root)
    }
}

fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            if private_fs::is_link_or_reparse_point(&meta) {
                continue;
            } else if meta.is_dir() {
                folders.push(path);
            } else {
                out.insert(
                    path.strip_prefix(dir).unwrap().to_path_buf(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    out
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err()
}

fn sign_in(second: &Path) {
    let next = second.join("auth.json.new");
    fs::write(&next, SECOND_SIGN_IN).unwrap();
    fs::rename(&next, second.join("auth.json")).unwrap();
}

fn assert_shares_work_but_not_the_sign_in(homes: &Homes, materialize: &dyn Fn()) {
    let (shared, second) = (&homes.shared, &homes.second);
    materialize();
    let read = |name: &str| fs::read_to_string(second.join(name)).unwrap();
    assert_eq!(read("config.toml"), "model = \"x\"");
    assert_eq!(read("sessions/one.jsonl"), "first work");
    assert_eq!(read("skills/review/SKILL.md"), "a skill");
    assert!(missing(&second.join("auth.json")), "starts signed out");
    assert!(missing(&second.join("models_cache.json")));
    assert!(private_fs::is_private(second).unwrap());

    fs::write(second.join("sessions/two.jsonl"), "second work").unwrap();
    assert_eq!(
        fs::read_to_string(shared.join("sessions/two.jsonl")).unwrap(),
        "second work"
    );

    sign_in(second);
    for _ in 0..3 {
        materialize();
        assert_eq!(read("auth.json"), SECOND_SIGN_IN);
        assert!(private_fs::is_private(&second.join("auth.json")).unwrap());
        fs::write(second.join("auth.json"), SECOND_SIGN_IN).unwrap();
        let first = fs::read_to_string(shared.join("auth.json")).unwrap();
        assert_eq!(first, FIRST_SIGN_IN);
        assert!(
            !private_fs::same_file_identity(&shared.join("auth.json"), &second.join("auth.json"))
                .unwrap()
        );
    }

    fs::remove_file(second.join("auth.json")).unwrap();
    materialize();
    assert!(missing(&second.join("auth.json")));
    assert_eq!(
        fs::read_to_string(shared.join("auth.json")).unwrap(),
        FIRST_SIGN_IN
    );

    let before = files(shared);
    fs::remove_dir_all(second).unwrap();
    assert!(missing(second));
    assert_eq!(files(shared), before);
}

#[test]
fn a_second_account_shares_the_work_and_keeps_its_own_sign_in() {
    let homes = homes();
    let layout = homes.layout();
    assert_shares_work_but_not_the_sign_in(&homes, &|| {
        layout.materialize().unwrap();
    });
}

#[test]
fn a_second_account_works_without_the_right_to_make_symbolic_links() {
    for mode in [
        FallbackMode::NoSymlinksHardLink,
        FallbackMode::NoSymlinksCopyOnly,
    ] {
        let homes = homes();
        assert_shares_work_but_not_the_sign_in(&homes, &|| {
            materialize_overlay_simulated(&homes.shared, &homes.second, mode).unwrap();
            let link = homes.second.join("sessions");
            assert_eq!(
                windows_junction::read(&link).unwrap(),
                Some(homes.shared.join("sessions")),
                "{mode:?}"
            );
        });
    }
}

#[test]
fn windows_itself_decides_which_links_are_made() {
    let homes = homes();
    let trial = std::os::windows::fs::symlink_file(
        homes.shared.join("config.toml"),
        homes.root.join("trial"),
    );
    homes.layout().materialize().unwrap();
    let (folder, file) = (
        homes.second.join("sessions"),
        homes.second.join("config.toml"),
    );
    match trial {
        Ok(()) => {
            assert_eq!(
                fs::read_link(&folder).unwrap(),
                homes.shared.join("sessions")
            );
            assert!(windows_junction::read(&folder).is_err(), "not a junction");
            assert_eq!(
                fs::read_link(&file).unwrap(),
                homes.shared.join("config.toml")
            );
        }
        Err(refused) => {
            assert_eq!(refused.raw_os_error(), Some(1314), "{refused}");
            assert_eq!(
                windows_junction::read(&folder).unwrap(),
                Some(homes.shared.join("sessions"))
            );
            assert!(
                private_fs::same_file_identity(&file, &homes.shared.join("config.toml")).unwrap()
            );
        }
    }
}

#[test]
fn moving_to_another_shared_home_repoints_the_links_and_empties_neither_home() {
    let homes = homes();
    homes.layout().materialize().unwrap();
    let before = files(&homes.shared);
    let other = homes.root.join("other");
    fs::create_dir_all(other.join("sessions")).unwrap();
    fs::write(other.join("sessions/other.jsonl"), "other work").unwrap();
    fs::write(other.join("config.toml"), "model = \"y\"").unwrap();

    resolve(Some(&other), Some(&homes.second), &homes.root)
        .materialize()
        .unwrap();
    let read = |name: &str| fs::read_to_string(homes.second.join(name)).unwrap();
    assert_eq!(read("sessions/other.jsonl"), "other work");
    assert_eq!(read("config.toml"), "model = \"y\"");
    assert_eq!(files(&homes.shared), before);
}

#[test]
fn a_replaced_lock_folder_link_keeps_the_folder_it_pointed_to() {
    let homes = homes();
    let elsewhere = homes.root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("keep.txt"), "keep").unwrap();
    fs::create_dir_all(&homes.second).unwrap();
    windows_junction::point(&homes.second.join("mcp-oauth-locks"), &elsewhere).unwrap();
    windows_junction::point(&homes.second.join("models_cache.json"), &elsewhere).unwrap();
    fs::create_dir_all(homes.second.join("thread-writer-locks")).unwrap();
    fs::write(homes.second.join("thread-writer-locks/t1.lock"), "").unwrap();

    let layout = homes.layout();
    assert!(layout.materialize().unwrap().kept_local_thread_writer_locks);
    assert_eq!(
        fs::read_to_string(elsewhere.join("keep.txt")).unwrap(),
        "keep"
    );
    assert!(missing(&homes.second.join("models_cache.json")));
    fs::write(homes.second.join("mcp-oauth-locks/a"), "").unwrap();
    assert!(homes.shared.join("mcp-oauth-locks/a").exists());
    fs::remove_file(homes.second.join("thread-writer-locks/t1.lock")).unwrap();
    assert!(!layout.materialize().unwrap().kept_local_thread_writer_locks);
}

#[test]
fn a_sign_in_that_would_be_shared_is_refused() {
    let hard_linked = homes();
    fs::create_dir_all(&hard_linked.second).unwrap();
    fs::hard_link(
        hard_linked.shared.join("auth.json"),
        hard_linked.second.join("auth.json"),
    )
    .unwrap();
    assert!(matches!(
        hard_linked.layout().materialize(),
        Err(HomeLayoutError::PrivateEntryShared { .. })
    ));

    let linked = homes();
    fs::create_dir_all(&linked.second).unwrap();
    windows_junction::point(&linked.second.join("Auth.json"), &linked.shared).unwrap();
    assert!(matches!(
        linked.layout().materialize(),
        Err(HomeLayoutError::PrivateEntrySymlink { .. })
    ));
    assert_eq!(
        fs::read_to_string(linked.shared.join("auth.json")).unwrap(),
        FIRST_SIGN_IN
    );
}

#[test]
fn databases_are_never_linked_or_copied_into_a_second_home() {
    type Setup = fn(&Homes);
    let setups: [Setup; 3] = [
        |homes| {
            homes.layout().materialize().unwrap();
        },
        |homes| {
            let mode = FallbackMode::NoSymlinksHardLink;
            materialize_overlay_simulated(&homes.shared, &homes.second, mode).unwrap();
        },
        |homes| {
            let mode = FallbackMode::NoSymlinksCopyOnly;
            materialize_overlay_simulated(&homes.shared, &homes.second, mode).unwrap();
        },
    ];
    for materialize in setups {
        let homes = homes();
        for name in DATABASE_FILES {
            fs::write(homes.shared.join(name), "shared pages").unwrap();
        }
        materialize(&homes);
        for name in DATABASE_FILES {
            assert!(missing(&homes.second.join(name)), "{name}");
        }
    }
}

#[test]
fn a_database_of_its_own_does_not_lock_a_second_account_out() {
    let homes = homes();
    homes.layout().materialize().unwrap();
    fs::write(homes.second.join("state_5.sqlite-wal"), "own pages").unwrap();
    fs::write(homes.shared.join("state_5.sqlite-wal"), "shared pages").unwrap();
    homes.layout().materialize().unwrap();
    assert_eq!(
        fs::read_to_string(homes.second.join("state_5.sqlite-wal")).unwrap(),
        "own pages"
    );
    assert_eq!(
        fs::read_to_string(homes.shared.join("state_5.sqlite-wal")).unwrap(),
        "shared pages"
    );
}

#[test]
fn state_codex_left_in_a_second_home_does_not_lock_it_out() {
    const FILES: [&str; 3] = ["installation_id", ".sandbox_migration", "version.json"];
    let homes = homes();
    let layout = homes.layout();
    layout.materialize().unwrap();
    for name in [".sandbox", ".sandbox-bin", ".sandbox-secrets", ".tmp"] {
        fs::write(homes.second.join(name).join("made"), "by the second").unwrap();
        assert!(homes.shared.join(name).join("made").exists(), "{name}");
    }
    for name in FILES {
        fs::write(homes.second.join(name), "second").unwrap();
        fs::write(homes.shared.join(name), "first").unwrap();
    }
    layout.materialize().unwrap();
    for name in FILES {
        assert_eq!(
            fs::read_to_string(homes.second.join(name)).unwrap(),
            "second"
        );
        assert_eq!(
            fs::read_to_string(homes.shared.join(name)).unwrap(),
            "first"
        );
    }

    fs::remove_dir(homes.second.join(".sandbox"))
        .or_else(|_| fs::remove_file(homes.second.join(".sandbox")))
        .unwrap();
    fs::create_dir(homes.second.join(".sandbox")).unwrap();
    fs::write(homes.second.join(".sandbox/own.log"), "own").unwrap();
    layout.materialize().unwrap();
    assert!(homes.second.join(".sandbox/own.log").exists());

    fs::write(homes.shared.join("AGENTS.md"), "first").unwrap();
    fs::write(homes.second.join("AGENTS.md"), "second").unwrap();
    assert!(matches!(
        layout.materialize(),
        Err(HomeLayoutError::EntryConflict { entry, .. }) if entry == "AGENTS.md"
    ));
}

fn database_home(layout: &HomeLayout) -> Option<PathBuf> {
    let mut env = vec![("CODEX_SQLITE_HOME".into(), "".into())];
    layout.push_env(&mut env);
    let (name, folder) = env.pop().unwrap();
    assert_eq!(name, "CODEX_SQLITE_HOME");
    Some(PathBuf::from(folder)).filter(|folder| !folder.as_os_str().is_empty())
}

#[test]
fn an_account_with_its_own_databases_goes_on_with_them() {
    let homes = homes();
    let layout = homes.layout();
    layout.materialize().unwrap();
    assert_eq!(database_home(&layout), Some(homes.shared.clone()));
    fs::write(homes.second.join("goals_1.sqlite"), "").unwrap();
    assert_eq!(database_home(&layout), Some(homes.shared.clone()));

    fs::write(homes.second.join("goals_1.sqlite"), "own goals").unwrap();
    for _ in 0..2 {
        layout.materialize().unwrap();
        assert_eq!(database_home(&layout), Some(homes.second.clone()));
        fs::write(homes.shared.join("goals_1.sqlite"), "shared goals").unwrap();
    }
    assert_eq!(
        fs::read_to_string(homes.second.join("goals_1.sqlite")).unwrap(),
        "own goals"
    );
}

#[test]
fn a_codex_still_using_an_old_database_link_is_waited_for() {
    const READ_AND_WRITE: u32 = 0x1 | 0x2;
    let open = |path: &Path| {
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).share_mode(READ_AND_WRITE);
        options.open(path).unwrap()
    };
    let homes = homes();
    let layout = homes.layout();
    layout.materialize().unwrap();
    let (database, log) = ("state_5.sqlite", "state_5.sqlite-wal");
    fs::write(homes.shared.join(database), "shared pages").unwrap();
    fs::hard_link(homes.shared.join(database), homes.second.join(database)).unwrap();
    fs::write(homes.second.join(log), "own log").unwrap();

    let old = (
        open(&homes.second.join(database)),
        open(&homes.second.join(log)),
    );
    let refused = layout.materialize().unwrap_err();
    assert!(
        matches!(&refused, HomeLayoutError::DatabaseInUse { entry, .. } if entry == database),
        "{refused}"
    );
    assert!(refused.to_string().contains("still running"), "{refused}");
    drop(old);

    let first = open(&homes.shared.join(database));
    layout.materialize().unwrap();
    assert!(missing(&homes.second.join(database)));
    assert_eq!(database_home(&layout), Some(homes.shared.clone()));
    drop(first);
}

#[test]
fn an_old_codex_is_looked_for_before_its_link_is_removed() {
    const EVERYTHING: u32 = 0x1 | 0x2 | 0x4;
    let open = |path: &Path| {
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).share_mode(EVERYTHING);
        options.open(path).unwrap()
    };
    let homes = homes();
    let layout = homes.layout();
    layout.materialize().unwrap();
    let (link, log) = (
        homes.second.join("state_5.sqlite"),
        homes.second.join("state_5.sqlite-wal"),
    );
    fs::write(homes.shared.join("state_5.sqlite"), "shared pages").unwrap();
    fs::hard_link(homes.shared.join("state_5.sqlite"), &link).unwrap();
    fs::write(&log, "own log").unwrap();
    let old = (open(&link), open(&log));
    assert!(matches!(
        layout.materialize(),
        Err(HomeLayoutError::DatabaseInUse { .. })
    ));
    assert!(!missing(&link));
    drop(old);
    layout.materialize().unwrap();
    assert!(missing(&link));
}

#[test]
fn an_account_with_own_and_linked_databases_settles_on_its_own() {
    const READ_AND_WRITE: u32 = 0x1 | 0x2;
    let homes = homes();
    let layout = homes.layout();
    layout.materialize().unwrap();
    fs::write(homes.second.join("goals_1.sqlite"), "own goals").unwrap();
    let database = homes.shared.join("state_5.sqlite");
    fs::write(&database, "shared pages").unwrap();
    fs::hard_link(&database, homes.second.join("state_5.sqlite")).unwrap();
    let first = fs::OpenOptions::new()
        .read(true)
        .share_mode(READ_AND_WRITE)
        .open(&database)
        .unwrap();
    layout.materialize().unwrap();
    assert_eq!(database_home(&layout), Some(homes.second.clone()));
    drop(first);
    layout.materialize().unwrap();
    assert_eq!(database_home(&layout), Some(homes.second.clone()));
}

#[test]
fn the_own_home_as_the_chosen_database_folder_keeps_its_data() {
    let homes = homes();
    let layout = homes.layout();
    let database = homes.shared.join("state_5.sqlite");
    fs::write(&database, "shared pages").unwrap();
    layout.materialize().unwrap();
    let link = homes.second.join("state_5.sqlite");
    fs::hard_link(&database, &link).unwrap();
    layout.materialize().unwrap();
    let mut env = vec![("CODEX_SQLITE_HOME".into(), homes.second.clone().into())];
    layout.push_env(&mut env);
    assert_eq!(env.pop().unwrap().1, homes.shared.clone().into_os_string());

    fs::hard_link(&database, &link).unwrap();
    let config = format!("sqlite_home = '{}'", homes.second.display());
    fs::write(homes.shared.join("config.toml"), config).unwrap();
    layout.materialize().unwrap();
    assert!(!missing(&link));
}

#[test]
fn older_database_links_are_let_go_even_while_the_first_account_runs() {
    let homes = homes();
    let database = homes.shared.join("state_5.sqlite");
    fs::write(&database, "shared pages").unwrap();
    fs::create_dir_all(&homes.second).unwrap();
    let link = homes.second.join("state_5.sqlite");
    fs::hard_link(&database, &link).unwrap();

    const READ_AND_WRITE: u32 = 0x1 | 0x2;
    let open = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(READ_AND_WRITE)
        .open(&database)
        .unwrap();
    homes.layout().materialize().unwrap();
    assert!(missing(&link));
    drop(open);
    assert_eq!(fs::read_to_string(&database).unwrap(), "shared pages");
}

#[test]
fn an_older_database_copy_is_kept_with_its_log() {
    use sha2::Digest as _;
    let homes = homes();
    fs::write(homes.shared.join("state_5.sqlite"), "shared pages").unwrap();
    fs::create_dir_all(&homes.second).unwrap();
    fs::write(homes.second.join("state_5.sqlite"), "copied").unwrap();
    fs::write(homes.second.join("state_5.sqlite-wal"), "own log").unwrap();
    let digest = sha2::Sha256::digest(b"copied");
    let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let manifest = serde_json::json!({"version": 1, "entries": {
        "state_5.sqlite": {"kind": "copy", "sha256": digest, "filename": "state_5.sqlite"}
    }});
    fs::write(
        homes.second.join(OVERLAY_MANIFEST_NAME),
        manifest.to_string(),
    )
    .unwrap();
    for _ in 0..2 {
        homes.layout().materialize().unwrap();
        let read = |name: &str| fs::read_to_string(homes.second.join(name)).unwrap();
        assert_eq!(read("state_5.sqlite"), "copied");
        assert_eq!(read("state_5.sqlite-wal"), "own log");
    }
    assert_eq!(
        fs::read_to_string(homes.shared.join("state_5.sqlite")).unwrap(),
        "shared pages"
    );
}

#[test]
fn a_shared_folder_that_became_a_file_is_linked_again() {
    let homes = homes();
    fs::create_dir_all(homes.shared.join("rules")).unwrap();
    homes.layout().materialize().unwrap();
    fs::remove_dir(homes.shared.join("rules")).unwrap();
    fs::write(homes.shared.join("rules"), "now a file").unwrap();
    homes.layout().materialize().unwrap();
    assert_eq!(
        fs::read_to_string(homes.second.join("rules")).unwrap(),
        "now a file"
    );
}
