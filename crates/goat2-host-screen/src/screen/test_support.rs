//! Test-only: make sure the `goat2-screen-cell` helper exists where test hosts look for it.
//!
//! A packaged host finds the helper beside its own executable. Test executables live in
//! `target/<profile>/deps`, and the host and the screen tests resolve the helper at
//! `target/<profile>/goat2-screen-cell`. Cargo only puts it there when the same invocation
//! builds the `goat2-screen-cell` package (a workspace run does, `cargo test -p goat2-host`
//! does not), so a single-crate run would fail with NotFound. This builds it on demand.
//!
//! The build uses its own target folder under `target/` because the running `cargo test`
//! holds the lock on the main build folder; kache makes the build cheap after the first time.
//! Never called by production code.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

/// Builds (once per process) and returns `target/<profile>/goat2-screen-cell`.
/// Panics with the cargo output when the build fails: a missing helper is a test failure,
/// never a skip.
pub fn ensure_helper() -> PathBuf {
    static HELPER: OnceLock<PathBuf> = OnceLock::new();
    HELPER.get_or_init(build).clone()
}

fn build() -> PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    let mut profile_dir = exe.parent().expect("test executable folder").to_path_buf();
    if profile_dir.file_name().is_some_and(|n| n == "deps") {
        profile_dir = profile_dir.parent().expect("profile folder").to_path_buf();
    }
    let target_root = profile_dir.parent().expect("target folder").to_path_buf();
    let name = format!("goat2-screen-cell{}", std::env::consts::EXE_SUFFIX);
    let helper_target = target_root.join("screen-cell-helper");
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .current_dir(&workspace)
        .args([
            "build",
            "--quiet",
            "-p",
            "goat2-screen-cell",
            "--bin",
            "goat2-screen-cell",
        ])
        .arg("--target-dir")
        .arg(&helper_target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // std output()'s stdio, spawned under the host's spawn lock (goat2_engine_api::spawn_guard): test
    // binaries reach this from many threads at once. The build runs outside the lock.
    let output = goat2_engine_api::spawn_guard::spawn_locked(|| build.spawn())
        .and_then(std::process::Child::wait_with_output)
        .expect("start cargo to build goat2-screen-cell");
    assert!(
        output.status.success(),
        "building goat2-screen-cell for tests failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let built = helper_target.join("debug").join(&name);
    let dest = profile_dir.join(&name);
    // Windows refuses to replace a helper that runs, and a host of another test may be probing it.
    if std::fs::read(&dest).ok() == Some(std::fs::read(&built).expect("read goat2-screen-cell")) {
        return dest;
    }
    // Copy then rename so a concurrent test process never runs a half-written file
    // and a running copy is never rewritten in place (ETXTBSY).
    let staging = profile_dir.join(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::copy(&built, &staging).expect("copy goat2-screen-cell");
    std::fs::rename(&staging, &dest).expect("install goat2-screen-cell");
    dest
}
