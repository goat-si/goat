//! Test scripts are copied by a child so concurrent forks cannot inherit their writer.

use std::path::Path;

pub(super) fn write_fake_executable(path: &Path, contents: impl AsRef<[u8]>) {
    use std::os::unix::fs::PermissionsExt;

    let staging = tempfile::tempdir_in(path.parent().unwrap()).unwrap();
    let source = staging.path().join("source");
    let copy = staging.path().join("executable");
    std::fs::write(&source, contents).unwrap();
    let status = std::process::Command::new("cp")
        .arg(&source)
        .arg(&copy)
        .status()
        .unwrap();
    assert!(status.success(), "copying test executable failed: {status}");
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(copy, path).unwrap();
}
