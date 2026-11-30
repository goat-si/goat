//! Fake executables for tests, shared by the crate's unit tests (`src/lib.rs` includes this file
//! as `test_script`) and its integration tests (`#[path = "support/script.rs"] mod script;`).

use std::path::Path;

/// Writes the executable script `path` so this process never holds it open for writing. On Linux,
/// `execve` refuses a file someone holds open for writing (ETXTBSY, "Text file busy"), and a child
/// another test thread forks while this process writes the file keeps a copy of that handle until
/// the child execs: the script then fails to start at random under a parallel `cargo test` (or,
/// where the spawn retries ETXTBSY, starts after an extra attempt). `cp` writes the file in its own
/// process, which has exited when this returns.
pub fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let source = path.with_extension("src");
    std::fs::write(&source, body).unwrap();
    let copied = std::process::Command::new("cp")
        .arg(&source)
        .arg(path)
        .status()
        .unwrap();
    assert!(copied.success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}
