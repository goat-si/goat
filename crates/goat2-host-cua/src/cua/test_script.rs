//! Test scripts are copied by a child so concurrent forks cannot inherit their writer.

#[cfg(target_os = "macos")]
use std::ffi::OsString;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;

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

/// On macOS with Gatekeeper/XProtect assessments enabled (`spctl --status`), directly `execve`-ing
/// a freshly written executable script triggers a ~2.5–3s first-execution assessment per unique
/// script file; under parallel `cargo test` runs across ~100 unique tempdir scripts, that queues
/// past 5s helper/driver startup timeouts.
///
/// Passing an executable shebang script as an argument to its signed system interpreter (`/bin/sh`
/// or `/usr/bin/env python3`) runs in ~3–15ms while preserving `ENOENT`/`EACCES` for missing or
/// non-executable paths and keeping non-script binaries untouched. Compiled only under `cfg(test)`.
#[cfg(target_os = "macos")]
pub(crate) fn resolve_test_script_exec(executable: &Path) -> Option<(PathBuf, Vec<OsString>)> {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;

    let meta = std::fs::metadata(executable).ok()?;
    if !meta.is_file() || (meta.permissions().mode() & 0o111) == 0 {
        return None;
    }
    let file = std::fs::File::open(executable).ok()?;
    let mut first_line = String::new();
    let mut reader = BufReader::new(file);
    let _ = reader.read_line(&mut first_line).ok()?;
    let shebang = first_line.strip_prefix("#!")?.trim();
    match shebang {
        "/bin/sh" => Some((
            PathBuf::from("/bin/sh"),
            vec![executable.as_os_str().to_owned()],
        )),
        "/usr/bin/env python3" => Some((
            PathBuf::from("/usr/bin/env"),
            vec![OsString::from("python3"), executable.as_os_str().to_owned()],
        )),
        _ => None,
    }
}

/// Builds a `tokio::process::Command` for a test executable, invoking signed system interpreters
/// directly for executable shebang scripts on macOS tests.
#[cfg(target_os = "macos")]
pub(crate) fn tokio_command_for_test_executable(executable: &Path) -> tokio::process::Command {
    if let Some((program, prefix_args)) = resolve_test_script_exec(executable) {
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(prefix_args);
        cmd
    } else {
        tokio::process::Command::new(executable)
    }
}

/// Builds a `std::process::Command` for a test executable, invoking signed system interpreters
/// directly for executable shebang scripts on macOS tests.
#[cfg(target_os = "macos")]
pub(crate) fn std_command_for_test_executable(executable: &Path) -> std::process::Command {
    if let Some((program, prefix_args)) = resolve_test_script_exec(executable) {
        let mut cmd = std::process::Command::new(program);
        cmd.args(prefix_args);
        cmd
    } else {
        std::process::Command::new(executable)
    }
}

#[cfg(target_os = "macos")]
mod tests {
    use super::*;

    #[test]
    fn resolves_executable_shebang_scripts_and_preserves_negative_cases() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();

        let sh_script = dir.path().join("helper.sh");
        write_fake_executable(&sh_script, "#!/bin/sh\necho ok\n");
        assert_eq!(
            resolve_test_script_exec(&sh_script),
            Some((
                PathBuf::from("/bin/sh"),
                vec![sh_script.as_os_str().to_owned()]
            ))
        );

        let py_script = dir.path().join("driver.py");
        write_fake_executable(&py_script, "#!/usr/bin/env python3\nprint('ok')\n");
        assert_eq!(
            resolve_test_script_exec(&py_script),
            Some((
                PathBuf::from("/usr/bin/env"),
                vec![OsString::from("python3"), py_script.as_os_str().to_owned()]
            ))
        );

        // Non-executable script must NOT be rewritten so EACCES tests keep failing as expected.
        let non_exec = dir.path().join("noexec.sh");
        std::fs::write(&non_exec, "#!/bin/sh\necho ok\n").unwrap();
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(resolve_test_script_exec(&non_exec), None);

        // Missing file must NOT be rewritten so ENOENT tests keep failing as expected.
        assert_eq!(resolve_test_script_exec(&dir.path().join("missing")), None);

        // Non-script binary stays untouched.
        let bin = dir.path().join("fake-macho");
        write_fake_executable(&bin, b"\xcf\xfa\xed\xfe\x00\x00\x00\x00");
        assert_eq!(resolve_test_script_exec(&bin), None);
    }
}
