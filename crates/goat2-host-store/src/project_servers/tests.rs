use super::*;

fn row(id: &str, project: &str, port: u16) -> ProjectServerRow {
    ProjectServerRow {
        server_id: id.into(),
        project_id: ProjectId::from(project),
        dedup_key: format!("key-{id}"),
        name: "web".into(),
        command: "npm run dev".into(),
        cwd: "/work".into(),
        creator_thread: Some(ThreadId::from("thr_1")),
        terminal: Some("t1".into()),
        assigned_port: port,
        url: format!("http://127.0.0.1:{port}/"),
        keep_running: false,
        status: ProjectServerStatus::Running,
        exit_code: None,
        exit_signal: None,
        exit_reason: None,
        rss_bytes: Some(7),
        last_used_at_ms: 5,
        created_at_ms: i64::from(port),
        last_log_tail: None,
    }
}

#[test]
fn a_store_without_servers_makes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = ProjectServerStore::new(dir.path());
    assert!(store.list(None).unwrap().is_empty());
    assert!(store.get("srv_1").unwrap().is_none());
    assert!(!store.remove("srv_1").unwrap());
    assert!(!dir.path().join(PROJECT_SERVERS_FILE).exists());
}

/// As on macOS, where /var is a link.
#[cfg(unix)]
#[test]
fn the_data_folder_can_be_behind_a_link_but_the_file_cannot() {
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real"), dir.path().join("link"));
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let store = ProjectServerStore::new(&link);
    store.insert(&row("srv_1", "prj_1", 19_001)).unwrap();
    assert_eq!(store.list(None).unwrap().len(), 1);

    let other = tempfile::tempdir().unwrap();
    let file = other.path().join(PROJECT_SERVERS_FILE);
    std::os::unix::fs::symlink(real.join(PROJECT_SERVERS_FILE), file).unwrap();
    ProjectServerStore::new(other.path())
        .list(None)
        .unwrap_err();
}

#[test]
fn rows_survive_a_new_store_with_everything_they_hold() {
    let dir = tempfile::tempdir().unwrap();
    let store = ProjectServerStore::new(dir.path());
    let first = row("srv_1", "prj_1", 19_001);
    store.insert(&first).unwrap();
    store.insert(&row("srv_2", "prj_2", 19_002)).unwrap();
    let crashed = store
        .update("srv_1", |row| {
            row.status = ProjectServerStatus::Crashed;
            row.exit_code = Some(3);
            row.exit_signal = Some(9);
            row.exit_reason = Some("exited".into());
            row.last_log_tail = Some("boom".into());
            row.terminal = None;
        })
        .unwrap()
        .unwrap();
    drop(store);
    let store = ProjectServerStore::new(dir.path());
    assert_eq!(store.get("srv_1").unwrap().unwrap(), crashed);
    assert_eq!(store.by_key("key-srv_1").unwrap().unwrap(), crashed);
    assert_eq!(store.list(None).unwrap().len(), 2);
    let one = store.list(Some(&ProjectId::from("prj_1"))).unwrap();
    assert_eq!(one, [crashed]);
    assert!(store.remove("srv_1").unwrap());
    assert!(store.get("srv_1").unwrap().is_none());
    assert!(store.update("srv_1", |_| {}).unwrap().is_none());
}

#[test]
fn a_key_and_a_port_belong_to_one_server() {
    let dir = tempfile::tempdir().unwrap();
    let store = ProjectServerStore::new(dir.path());
    store.insert(&row("srv_1", "prj_1", 19_001)).unwrap();
    let same_port = store.insert(&row("srv_2", "prj_1", 19_001));
    assert!(same_port.is_err());
    let mut same_key = row("srv_3", "prj_1", 19_003);
    same_key.dedup_key = "key-srv_1".into();
    assert!(store.insert(&same_key).is_err());
    assert_eq!(store.list(None).unwrap().len(), 1);
}

#[test]
fn the_database_uses_wal_and_a_newer_one_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(PROJECT_SERVERS_FILE);
    let store = ProjectServerStore::new(dir.path());
    store.insert(&row("srv_1", "prj_1", 19_001)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let other = Connection::open(&path).unwrap();
    let mode: String = other
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    let vacuum: i64 = other
        .pragma_query_value(None, "auto_vacuum", |row| row.get(0))
        .unwrap();
    assert_eq!(vacuum, 1, "full");
    other.pragma_update(None, "user_version", 2).unwrap();
    let refused = ProjectServerStore::new(dir.path()).list(None);
    assert!(matches!(refused, Err(ProjectServerStoreError::Newer)));
}

#[test]
fn a_view_redacts_the_command() {
    let view = row("srv_1", "prj_1", 19_001).view(|text| text.replace("dev", "***"));
    assert_eq!(view.command, "npm run ***");
    assert_eq!(view.server.url, "http://127.0.0.1:19001/");
}
