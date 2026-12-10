//! Unit tests of the wait probes ([crate::wait_probe]), moved with them from goat2-host-core.

use std::{fs, path::Path};

use crate::wait_probe::*;

#[test]
fn proc_stat_name_can_contain_parentheses_and_spaces() {
    let stat = "123 (a ) strange name) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987 20";
    assert_eq!(parse_proc_start_id(stat), Some(987));
    assert_eq!(parse_proc_start_id("123 (broken"), None);
}

#[test]
fn reused_pid_is_gone() {
    assert!(process_is_gone(Some(123), Some(456)));
    assert!(process_is_gone(Some(123), None));
    assert!(!process_is_gone(Some(123), Some(123)));
}

#[test]
fn validates_ttl_and_text() {
    assert!(validate_ttl(Some(59)).is_err());
    assert!(validate_ttl(Some(168 * 3600 + 1)).is_err());
    assert_eq!(validate_ttl(None).unwrap(), 24 * 3600);
    assert!(validate_text("").is_err());
    assert!(validate_text(&"x".repeat(1025)).is_err());
    assert!(validate_text("ok").is_ok());
}

#[cfg(unix)]
#[test]
fn file_changed_fifo_is_rejected_without_blocking() {
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let (tx, rx) = std::sync::mpsc::channel();
    let path = fifo.clone();
    let worker = std::thread::spawn(move || {
        tx.send(fingerprint(&path)).unwrap();
    });
    let result = rx.recv_timeout(std::time::Duration::from_secs(1));
    if result.is_err() {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok(writer) = fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&fifo)
            {
                drop(writer);
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "reader never opened FIFO"
            );
            std::thread::yield_now();
        }
    }
    worker.join().unwrap();
    assert!(result.expect("FIFO probe blocked").is_err());
}

#[test]
fn file_validation_denies_secrets_and_relative_paths() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("secrets")).unwrap();
    assert!(validate_file_path(Path::new("relative"), dir.path()).is_err());
    assert!(validate_file_path(&dir.path().join("secrets/key"), dir.path()).is_err());
    assert!(validate_file_path(&dir.path().join("normal"), dir.path()).is_ok());
    if let Some(home) = std::env::var_os("HOME") {
        assert!(validate_file_path(&Path::new(&home).join(".ssh/id_rsa"), dir.path()).is_err());
    }
}
