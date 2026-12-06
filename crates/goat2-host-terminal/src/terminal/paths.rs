//! Where this machine's herdr-core listens and which `hc` program starts it.
//!
//! Socket rules ported from herdr-core `crates/herdr-core/src/paths.rs` + `platform/unix.rs` +
//! `platform/windows.rs` @v0.1.22 (Apache-2.0):
//! - Session: `HC_SESSION` trimmed & non-empty, else `default`.
//! - `HC_SOCKET` (non-empty) always wins.
//! - Top-level `socket` in `herdr-core/config.toml` under `XDG_CONFIG_HOME`, else on Unix
//!   `<home>/.config`, or on Windows `APPDATA`, else `<USERPROFILE>\AppData\Roaming` (fallback
//!   `C:\AppData\Roaming`).
//! - Default Unix socket: `<runtime>/<session>.sock` where runtime is `$XDG_RUNTIME_DIR/herdr-core`,
//!   then `/run/user/<uid>/herdr-core` when that directory exists, then the session's state directory
//!   `($XDG_STATE_HOME | ~/.local/state)/herdr-core/<session>`.
//! - Default Windows named pipe: `\\.\pipe\herdr-core-<user>-<session>.sock` where `<user>` is
//!   `USERNAME` filtered to ASCII alphanumerics (empty when unset).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment the rules read, injectable for tests.
pub trait Env {
    fn var(&self, name: &str) -> Option<OsString>;
}

pub struct ProcessEnv;

impl Env for ProcessEnv {
    fn var(&self, name: &str) -> Option<OsString> {
        std::env::var_os(name).filter(|v| !v.is_empty())
    }
}

/// The client socket of the core the given environment selects.
pub fn core_socket(env: &dyn Env, home: &Path, uid: u32) -> PathBuf {
    core_socket_for(env, home, uid, cfg!(windows))
}

fn core_socket_for(env: &dyn Env, home: &Path, uid: u32, windows: bool) -> PathBuf {
    let non_empty = |name: &str| env.var(name).filter(|v| !v.is_empty());
    let session = non_empty("HC_SESSION")
        .and_then(|s| s.into_string().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".into());
    if let Some(socket) = non_empty("HC_SOCKET") {
        return PathBuf::from(socket);
    }
    let config = if windows {
        non_empty("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| non_empty("APPDATA").map(PathBuf::from))
            .or_else(|| {
                non_empty("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
            })
            .unwrap_or_else(|| PathBuf::from(r"C:\AppData\Roaming"))
            .join("herdr-core")
            .join("config.toml")
    } else {
        non_empty("XDG_CONFIG_HOME")
            .map_or_else(|| home.join(".config"), PathBuf::from)
            .join("herdr-core")
            .join("config.toml")
    };
    if let Some(socket) = std::fs::read_to_string(&config)
        .ok()
        .and_then(|text| config_socket(&text))
    {
        return PathBuf::from(socket);
    }
    if windows {
        let user: String = non_empty("USERNAME")
            .and_then(|s| s.into_string().ok())
            .map(|s| s.chars().filter(char::is_ascii_alphanumeric).collect())
            .unwrap_or_default();
        return PathBuf::from(format!(r"\\.\pipe\herdr-core-{user}-{session}.sock"));
    }
    let state = non_empty("XDG_STATE_HOME")
        .map_or_else(|| home.join(".local/state"), PathBuf::from)
        .join("herdr-core")
        .join(&session);
    let run = non_empty("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(format!("/run/user/{uid}"))).filter(|p| p.is_dir()));
    run.map_or(state, |run| run.join("herdr-core"))
        .join(format!("{session}.sock"))
}

/// The top-level `socket` key of a herdr-core config.toml. A config that does not parse is ignored, as
/// herdr-core ignores it for the endpoint (`config::load(..).ok()`).
fn config_socket(text: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(text).ok()?;
    table.get("socket")?.as_str().map(str::to_string)
}

/// The `hc` program: `GOAT2_HC_BIN`, else the one bundled with GOAT 2 (beside `goat2-host`, in
/// `resources/bin`, in the app's `Contents/Resources/bin`, or in `bin`), else `hc` / `herdr-core`
/// on PATH.
pub fn hc_program(env: &dyn Env, exe: Option<&Path>) -> Option<PathBuf> {
    hc_program_for(env, exe, cfg!(windows))
}

fn hc_program_for(env: &dyn Env, exe: Option<&Path>, windows: bool) -> Option<PathBuf> {
    if let Some(bin) = env.var("GOAT2_HC_BIN").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(bin));
    }
    let exe_names: &[&str] = if windows { &["hc.exe", "hc"] } else { &["hc"] };
    if let Some(dir) = exe.and_then(Path::parent) {
        for name in exe_names {
            for candidate in [
                dir.join(name),
                dir.join("resources").join("bin").join(name),
                dir.join("../Resources/bin").join(name),
                dir.join("bin").join(name),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let path = env.var("PATH").filter(|v| !v.is_empty())?;
    let path_names: &[&str] = if windows {
        &["hc.exe", "herdr-core.exe", "hc", "herdr-core"]
    } else {
        &["hc", "herdr-core"]
    };
    for name in path_names {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct MapEnv(HashMap<&'static str, String>);
    impl Env for MapEnv {
        fn var(&self, name: &str) -> Option<OsString> {
            self.0.get(name).map(OsString::from)
        }
    }

    #[test]
    fn socket_follows_hc_rules() {
        let home = Path::new("/nonexistent-home");
        let env = |pairs: &[(&'static str, &str)]| {
            MapEnv(pairs.iter().map(|(k, v)| (*k, v.to_string())).collect())
        };
        // uid 4294967295 has no /run/user dir, so the state dir is used.
        assert_eq!(
            core_socket(&env(&[]), home, u32::MAX),
            PathBuf::from("/nonexistent-home/.local/state/herdr-core/default/default.sock")
        );
        assert_eq!(
            core_socket(
                &env(&[("HC_SESSION", "dev"), ("XDG_STATE_HOME", "/s")]),
                home,
                u32::MAX
            ),
            PathBuf::from("/s/herdr-core/dev/dev.sock")
        );
        assert_eq!(
            core_socket(&env(&[("XDG_RUNTIME_DIR", "/r")]), home, u32::MAX),
            PathBuf::from("/r/herdr-core/default.sock")
        );
        assert_eq!(
            core_socket(
                &env(&[("HC_SOCKET", "/x.sock"), ("XDG_RUNTIME_DIR", "/r")]),
                home,
                u32::MAX
            ),
            PathBuf::from("/x.sock")
        );
    }

    #[test]
    fn config_socket_reads_only_the_top_level_key() {
        assert_eq!(
            config_socket("shell = [\"nu\"]\nsocket = \"/tmp/a.sock\"\n"),
            Some("/tmp/a.sock".into())
        );
        assert_eq!(
            config_socket("socket = '/tmp/b.sock'"),
            Some("/tmp/b.sock".into())
        );
        assert_eq!(config_socket("[machines]\nsocket = \"/no\""), None);
        assert_eq!(config_socket("sockets = 1\nnotes_quiet = 3"), None);
        assert_eq!(
            config_socket("\"socket\" = \"/tmp/q.sock\""),
            Some("/tmp/q.sock".into())
        );
        assert_eq!(
            config_socket("socket = \"C:\\\\x\\\\y\""),
            Some("C:\\x\\y".into())
        );
        assert_eq!(config_socket("socket = \"/a\" # note\nshell = ["), None);
    }

    #[test]
    fn hc_program_resolves_windows_and_unix_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let app_bin = dir.path().join("app/Contents/MacOS");
        let resources_bin = dir.path().join("app/Contents/Resources/bin");
        let nested_bin = app_bin.join("bin");
        let path_dir = dir.path().join("path-bin");
        std::fs::create_dir_all(&app_bin).unwrap();
        std::fs::create_dir_all(&resources_bin).unwrap();
        std::fs::create_dir_all(&nested_bin).unwrap();
        std::fs::create_dir_all(&path_dir).unwrap();
        let exe = app_bin.join("goat2-host");
        let env = |pairs: &[(&'static str, String)]| {
            MapEnv(pairs.iter().map(|(k, v)| (*k, v.clone())).collect())
        };

        // GOAT2_HC_BIN always wins.
        assert_eq!(
            hc_program_for(
                &env(&[("GOAT2_HC_BIN", "/custom/hc.exe".into())]),
                Some(&exe),
                true,
            ),
            Some(PathBuf::from("/custom/hc.exe"))
        );

        // PATH lookup on Windows prefers hc.exe, then herdr-core.exe, while Unix ignores .exe.
        let path_hc = path_dir.join("hc");
        let path_herdr_exe = path_dir.join("herdr-core.exe");
        std::fs::write(&path_hc, b"").unwrap();
        std::fs::write(&path_herdr_exe, b"").unwrap();
        let path_env = env(&[("PATH", path_dir.to_string_lossy().into_owned())]);
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(path_herdr_exe)
        );
        assert_eq!(hc_program_for(&path_env, Some(&exe), false), Some(path_hc));

        let path_hc_exe = path_dir.join("hc.exe");
        std::fs::write(&path_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(path_hc_exe)
        );

        // Bundled candidates beside exe: bin/hc.exe, then ../Resources/bin/hc.exe, then dir/hc.exe.
        let bin_hc_exe = nested_bin.join("hc.exe");
        std::fs::write(&bin_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(bin_hc_exe)
        );

        let res_hc_exe = app_bin.join("../Resources/bin/hc.exe");
        std::fs::write(&res_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(res_hc_exe)
        );

        let sibling_hc_exe = app_bin.join("hc.exe");
        let sibling_hc = app_bin.join("hc");
        std::fs::write(&sibling_hc, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), false),
            Some(sibling_hc)
        );
        std::fs::write(&sibling_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(sibling_hc_exe)
        );

        // Windows desktop release layout: <app>/goat2-host.exe with <app>/resources/bin/hc.exe.
        let win_app = dir.path().join("win-app");
        let win_resources_bin = win_app.join("resources").join("bin");
        std::fs::create_dir_all(&win_resources_bin).unwrap();
        let win_exe = win_app.join("goat2-host.exe");
        let win_res_hc_exe = win_resources_bin.join("hc.exe");
        std::fs::write(&win_res_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&win_exe), true),
            Some(win_res_hc_exe)
        );
    }

    #[test]
    fn windows_socket_follows_herdr_core_v0122_rules() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let env = |pairs: &[(&'static str, String)]| {
            MapEnv(pairs.iter().map(|(k, v)| (*k, v.clone())).collect())
        };

        // 1. Default pipe with USERNAME filtered to ASCII alphanumerics + trimmed HC_SESSION.
        assert_eq!(
            core_socket_for(
                &env(&[("USERNAME", "Alice_O.1-dev!".into())]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\herdr-core-AliceO1dev-default.sock")
        );
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("USERNAME", "bob-99".into()),
                    ("HC_SESSION", "  work  ".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\herdr-core-bob99-work.sock")
        );
        // Unset USERNAME and whitespace-only HC_SESSION fall back cleanly.
        assert_eq!(
            core_socket_for(&env(&[("HC_SESSION", "   ".into())]), &home, u32::MAX, true,),
            PathBuf::from(r"\\.\pipe\herdr-core--default.sock")
        );

        // 2. HC_SOCKET overrides config.toml and default pipe (empty HC_SOCKET is ignored).
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("HC_SOCKET", r"\\.\pipe\custom-hc.sock".into()),
                    ("USERNAME", "alice".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\custom-hc.sock")
        );
        assert_eq!(
            core_socket_for(
                &env(&[("HC_SOCKET", String::new()), ("USERNAME", "alice".into())]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\herdr-core-alice-default.sock")
        );

        // 3. config.toml resolution order: XDG_CONFIG_HOME > APPDATA > USERPROFILE/AppData/Roaming.
        let userprofile = dir.path().join("profile");
        let up_cfg_dir = userprofile
            .join("AppData")
            .join("Roaming")
            .join("herdr-core");
        std::fs::create_dir_all(&up_cfg_dir).unwrap();
        std::fs::write(
            up_cfg_dir.join("config.toml"),
            "socket = '\\\\.\\pipe\\from-userprofile.sock'\n",
        )
        .unwrap();
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                    ("USERNAME", "alice".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\from-userprofile.sock")
        );

        let appdata = dir.path().join("appdata");
        let ad_cfg_dir = appdata.join("herdr-core");
        std::fs::create_dir_all(&ad_cfg_dir).unwrap();
        std::fs::write(
            ad_cfg_dir.join("config.toml"),
            "socket = '\\\\.\\pipe\\from-appdata.sock'\n",
        )
        .unwrap();
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("APPDATA", appdata.to_string_lossy().into_owned()),
                    ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                    ("USERNAME", "alice".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\from-appdata.sock")
        );

        let xdg = dir.path().join("xdg");
        let xdg_cfg_dir = xdg.join("herdr-core");
        std::fs::create_dir_all(&xdg_cfg_dir).unwrap();
        std::fs::write(
            xdg_cfg_dir.join("config.toml"),
            "socket = '\\\\.\\pipe\\from-xdg.sock'\n",
        )
        .unwrap();
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("XDG_CONFIG_HOME", xdg.to_string_lossy().into_owned()),
                    ("APPDATA", appdata.to_string_lossy().into_owned()),
                    ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                    ("USERNAME", "alice".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\from-xdg.sock")
        );
    }
}
