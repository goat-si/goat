//! The `goat2-pen-rust` binary of this checkout. Cargo sets `CARGO_BIN_EXE_goat2-pen-rust` only for the tests of
//! `goat2-pen-cli`; every other crate asks here. Cargo decides whether the binary is fresh, so a test never runs an old one.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, spawn_locked};

/// Builds (once per test binary, into the target folder this test runs from) and returns `goat2-pen-rust`.
pub fn pen_binary() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(build)
}

/// Where the running test executable was built: the target folder, the target triple when cargo ran with `--target`,
/// and the profile folder's name.
fn layout(exe: &Path) -> (PathBuf, Option<String>, String) {
    // <target>[/<triple>]/<profile>/deps/<test>
    let profile_dir = exe
        .parent()
        .and_then(Path::parent)
        .expect("a test executable in <target>/<profile>/deps");
    let profile = name(profile_dir);
    let above = profile_dir.parent().expect("a target folder");
    // cargo tags the target folder itself, never a triple's folder in it
    if above.join("CACHEDIR.TAG").is_file() {
        return (above.to_owned(), None, profile);
    }
    let target = above.parent().expect("a target folder").to_owned();
    (target, Some(name(above)), profile)
}

fn name(p: &Path) -> String {
    p.file_name()
        .and_then(|n| n.to_str())
        .expect("a UTF-8 folder name")
        .to_owned()
}

fn build() -> PathBuf {
    let exe = std::env::current_exe().expect("this test executable");
    let (target_dir, triple, profile) = layout(&exe);
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(["build", "--locked", "-p", "goat2-pen-cli"])
        .args(["--bin", "goat2-pen-rust"])
        .args(["--message-format", "json-render-diagnostics"])
        .arg("--target-dir")
        .arg(&target_dir)
        .args([
            "--profile",
            if profile == "debug" { "dev" } else { &profile },
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    cmd.no_console_window();
    if let Some(t) = &triple {
        cmd.args(["--target", t]);
    }
    let child = spawn_locked(|| cmd.spawn()).expect("run cargo build for goat2-pen-rust");
    let out = child
        .wait_with_output()
        .expect("read cargo's build messages");
    assert!(
        out.status.success(),
        "cargo build of goat2-pen-rust failed: {}",
        out.status
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "goat2-pen-rust")
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
        .expect("cargo named the goat2-pen-rust executable")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_follows_the_test_executable() {
        let dir = std::env::temp_dir().join(format!("pen-testkit-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("CACHEDIR.TAG"), "").unwrap();
        let plain = layout(&dir.join("debug/deps/t"));
        let cross = layout(&dir.join("x86_64-unknown-linux-gnu/release/deps/t"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(plain, (dir.clone(), None, "debug".into()));
        assert_eq!(
            cross,
            (
                dir,
                Some("x86_64-unknown-linux-gnu".into()),
                "release".into()
            )
        );
    }
}
