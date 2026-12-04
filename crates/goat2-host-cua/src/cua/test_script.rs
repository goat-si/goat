//! Test scripts are copied by a child so concurrent forks cannot inherit their writer.

use std::path::Path;

pub(super) fn write_fake_executable(path: &Path, contents: impl AsRef<[u8]>) {
    use std::os::unix::fs::PermissionsExt;

    let staging = tempfile::tempdir_in(path.parent().unwrap()).unwrap();
    let source = staging.path().join("source");
    let copy = staging.path().join("executable");
    std::fs::write(&source, contents).unwrap();
    let mut cp = std::process::Command::new("cp");
    cp.arg(&source).arg(&copy);
    // std status(): spawned under the host's spawn lock (goat2_engine_api::spawn_guard), waited outside.
    let status = goat2_engine_api::spawn_guard::spawn_locked(|| cp.spawn())
        .and_then(|mut child| child.wait())
        .unwrap();
    assert!(status.success(), "copying test executable failed: {status}");
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(copy, path).unwrap();
}
