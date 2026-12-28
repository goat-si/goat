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
/// and the profile folder's name. `cargo_target_dir` is CARGO_TARGET_DIR, which `--target-dir` may have overridden.
fn layout(exe: &Path, cargo_target_dir: Option<&Path>) -> (PathBuf, Option<String>, String) {
    // <target>[/<triple>]/<profile>/deps/<test>
    let profile_dir = exe
        .parent()
        .and_then(Path::parent)
        .expect("a test executable in <target>/<profile>/deps");
    let profile = name(profile_dir);
    let above = profile_dir.parent().expect("a target folder");
    // cargo writes .rustc_info.json only in the target folder. It tags a triple's folder too, and leaves the target folder
    // untagged when that was there before cargo, so a tag only counts one folder up. A folder nothing speaks for is the
    // target folder, never a triple.
    let is_target = |dir: &Path| {
        dir.join(".rustc_info.json").is_file()
            || cargo_target_dir.is_some_and(|set| same_folder(dir, set))
    };
    let target_of_triple = above
        .parent()
        .filter(|_| !is_target(above))
        .filter(|dir| is_target(dir) || dir.join("CACHEDIR.TAG").is_file());
    match target_of_triple {
        Some(target) => (target.to_owned(), Some(name(above)), profile),
        None => (above.to_owned(), None, profile),
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn name(p: &Path) -> String {
    p.file_name()
        .and_then(|n| n.to_str())
        .expect("a UTF-8 folder name")
        .to_owned()
}

fn build() -> PathBuf {
    let exe = std::env::current_exe().expect("this test executable");
    let set_target_dir = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    let (target_dir, triple, profile) = layout(&exe, set_target_dir.as_deref());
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

    const TRIPLE: &str = "x86_64-pc-windows-msvc";

    /// A target folder with the given files in it, removed at the end of the test.
    struct Target(PathBuf);

    impl Target {
        fn new(test: &str, name: &str, files: &[&str]) -> Self {
            let root = std::env::temp_dir()
                .join(format!("pen-testkit-layout-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            for file in files {
                let file = dir.join(file);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "").unwrap();
            }
            Self(dir)
        }

        fn plain(&self, set: Option<&Path>) {
            assert_eq!(
                layout(&self.0.join("debug/deps/t"), set),
                (self.0.clone(), None, "debug".into())
            );
        }

        fn cross(&self, set: Option<&Path>) {
            assert_eq!(
                layout(&self.0.join(TRIPLE).join("release/deps/t"), set),
                (self.0.clone(), Some(TRIPLE.into()), "release".into())
            );
        }
    }

    impl Drop for Target {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    // The files in these tests are the ones cargo 1.95 writes in each case.

    #[test]
    fn a_target_folder_that_cargo_made() {
        let files = [
            "CACHEDIR.TAG",
            ".rustc_info.json",
            "debug/.cargo-lock",
            "x86_64-pc-windows-msvc/CACHEDIR.TAG",
            "x86_64-pc-windows-msvc/release/.cargo-lock",
        ];
        let target = Target::new("made", "target", &files);
        target.plain(None);
        target.cross(None);
    }

    #[test]
    fn a_target_folder_that_was_there_before_cargo() {
        let files = [
            ".rustc_info.json",
            "debug/.cargo-lock",
            "x86_64-pc-windows-msvc/CACHEDIR.TAG",
            "x86_64-pc-windows-msvc/release/.cargo-lock",
        ];
        let target = Target::new("before", "goat-ci-target", &files);
        target.plain(None);
        target.cross(None);
    }

    #[test]
    fn cargo_target_dir_names_the_target_folder() {
        let target = Target::new("set", "goat-ci-target", &["debug/.cargo-lock"]);
        let set = target.0.join("debug/..");
        target.plain(Some(&set));
        target.cross(Some(&set));
    }

    /// `--target-dir` wins over CARGO_TARGET_DIR, so the variable can name a folder this test was not built in.
    #[test]
    fn cargo_target_dir_of_another_build_is_not_used() {
        let target = Target::new("other", "goat-ci-target", &[".rustc_info.json"]);
        let parent = target.0.parent().unwrap();
        for set in [parent, &parent.join("gone"), Path::new("")] {
            target.plain(Some(set));
            target.cross(Some(set));
        }
    }

    /// Without .rustc_info.json (CARGO_CACHE_RUSTC_INFO=0) the tag is all there is.
    #[test]
    fn a_tagged_target_folder_without_rustc_info() {
        let files = ["CACHEDIR.TAG", "x86_64-pc-windows-msvc/CACHEDIR.TAG"];
        let target = Target::new("tagged", "target", &files);
        target.plain(None);
        target.cross(None);
    }

    #[test]
    fn an_unknown_folder_is_never_a_triple() {
        Target::new("unknown", "goat-ci-target", &[]).plain(None);
    }
}
