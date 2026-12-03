//! Test helpers shared by goat2-host and the goat2-host-* crates (dev-dependency only, PART_HOT Wave 0a).

/// The running test binary, for tests that re-run one test of it in a child process. On Linux it
/// is /proc/self/exe, which still executes the binary after the file was deleted mid-run (kache's
/// auto_clean_superseded_executables, or another build in the same target/, deletes superseded test
/// executables; std::env::current_exe then names a missing path and the spawn fails NotFound).
pub fn test_self_exe() -> std::path::PathBuf {
    if cfg!(target_os = "linux") {
        std::path::PathBuf::from("/proc/self/exe")
    } else {
        std::env::current_exe().unwrap()
    }
}

/// A temp folder only this user can change, whatever the umask: tempfile's folders follow
/// it (0775 under Ubuntu's default 0002), and host.json refuses a group-writable data dir.
pub fn private_tempdir() -> tempfile::TempDir {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }
    #[cfg(not(unix))]
    tempfile::tempdir().unwrap()
}
