use super::*;

#[test]
fn service_update_absence_refuses_unreadable_and_live_host_records() {
    let dir = tempfile::tempdir().unwrap();
    assert!(ensure_host_absent(dir.path()).is_ok());
    let path = dir.path().join("host.json");
    std::fs::write(&path, b"{").unwrap();
    assert!(ensure_host_absent(dir.path()).is_err());
    let record = HostJson {
        pid: std::process::id(),
        ..Default::default()
    };
    std::fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(ensure_host_absent(dir.path()).is_err());
    std::fs::remove_file(dir.path().join("host.json")).unwrap();
    let held = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.path().join("store.lock"))
        .unwrap();
    held.try_lock().unwrap();
    assert!(ensure_host_absent(dir.path()).is_err());
    held.unlock().unwrap();
}

#[test]
fn process_gone_tells_a_live_process_from_an_exited_one() {
    assert_eq!(process_gone(std::process::id()), Some(false));
    #[cfg(unix)]
    let mut child = std::process::Command::new("true").spawn().unwrap();
    #[cfg(windows)]
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    #[cfg(windows)]
    let mut child = std::process::Command::new("cmd")
        .no_console_window()
        .args(["/C", "exit", "0"])
        .spawn()
        .unwrap();
    let pid = child.id();
    // Exited but not reaped yet (a zombie): already gone for stop (review 317a85e9ec, 3).
    #[cfg(unix)]
    {
        std::thread::sleep(std::time::Duration::from_millis(200)); // discipline-allow: test-fixed-sleep moved unchanged from server.rs
        assert_eq!(process_gone(pid), Some(true), "an unreaped exited child");
    }
    child.wait().unwrap();
    assert_eq!(process_gone(pid), Some(true));
}
