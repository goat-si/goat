//! Where this machine's herdr-core listens and which `hc` program starts it.
//!
//! Socket rules ported from herdr-core `crates/herdr-core/src/paths.rs` + `platform/unix.rs` @c0a21b9
//! (Apache-2.0): `HC_SOCKET`, else `socket` in the core's config.toml, else
//! `<runtime>/<session>.sock` where runtime is `$XDG_RUNTIME_DIR/herdr-core`, then
//! `/run/user/<uid>/herdr-core` when that directory exists, then the session's state directory
//! `($XDG_STATE_HOME | ~/.local/state)/herdr-core/<session>`. The session is `HC_SESSION` or `default`.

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
    let session = env
        .var("HC_SESSION")
        .and_then(|s| s.into_string().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".into());
    if let Some(socket) = env.var("HC_SOCKET") {
        return PathBuf::from(socket);
    }
    let config = env
        .var("XDG_CONFIG_HOME")
        .map_or_else(|| home.join(".config"), PathBuf::from)
        .join("herdr-core")
        .join("config.toml");
    if let Some(socket) = std::fs::read_to_string(&config)
        .ok()
        .and_then(|text| config_socket(&text))
    {
        return PathBuf::from(socket);
    }
    let state = env
        .var("XDG_STATE_HOME")
        .map_or_else(|| home.join(".local/state"), PathBuf::from)
        .join("herdr-core")
        .join(&session);
    let run = env
        .var("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(format!("/run/user/{uid}"))).filter(|p| p.is_dir()));
    run.map_or(state, |run| run.join("herdr-core"))
        .join(format!("{session}.sock"))
}

/// The top-level `socket = "..."` key of a herdr-core config.toml (a basic or literal string).
fn config_socket(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            return None;
        }
        let Some(rest) = line.strip_prefix("socket") else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim();
        let (quote, body) = (value.chars().next()?, &value[1..]);
        if quote != '"' && quote != '\'' {
            return None;
        }
        let end = body.find(quote)?;
        let raw = &body[..end];
        return Some(if quote == '"' {
            raw.replace("\\\\", "\\")
        } else {
            raw.to_string()
        });
    }
    None
}

/// The `hc` program: `GOAT2_HC_BIN`, else the one bundled with GOAT 2 (beside `goat2-host`, or in
/// the app's `Contents/Resources/bin`), else `hc` / `herdr-core` on PATH.
pub fn hc_program(env: &dyn Env, exe: Option<&Path>) -> Option<PathBuf> {
    if let Some(bin) = env.var("GOAT2_HC_BIN") {
        return Some(PathBuf::from(bin));
    }
    if let Some(dir) = exe.and_then(Path::parent) {
        for candidate in [
            dir.join("hc"),
            dir.join("../Resources/bin/hc"),
            dir.join("bin/hc"),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let path = env.var("PATH")?;
    for name in ["hc", "herdr-core"] {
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
    }
}
