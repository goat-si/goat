//! Launch contract with lane G (owner 2026-11-28) and the one-server rule (PRD /lifecycle, 2026-11-29).
//!
//! Commands: `goat2-host` (started by the app: owner `app`, exits when stdin closes),
//! `goat2-host serve` (headless or service: owner `service`, stdin ignored), `goat2-host status`
//! and `goat2-host version`. `goat2` is the same program (alias installed by the server script).
//!
//! Env: `GOAT2_DATA_DIR` (default `~/.goat2`), `GOAT2_HOST_PORT` (0 = pick a free port),
//! `GOAT2_HOST_TOKEN` (UI token; when absent one is generated per server start). The token is
//! always written to `host.json` (mode 0600), where an app that attaches reads it.
//! `GOAT2_HOST_OWNER` (`app` | `service`) overrides the owner. `--data-dir` / `--port` are
//! aliases for manual runs. A relative data dir is made absolute against the host's working
//! directory.
//! `GOAT2_ENGINE=fake` runs the scripted fake engine (UI work without Codex).
//! `GOAT2_MAX_RUNS` sets a fixed cap on runs at once, 1..=MAX_CONCURRENT_RUNS (the Part 1 demo
//! uses 2); unset = no fixed cap, runs are admitted by host pressure. Read in `server.rs`; an
//! invalid value stops the host at startup.
//! `GOAT2_CODEX_BIN` is the Codex program the driver starts (absolute path, e.g. a fake codex
//! app-server for parity runs); unset = `codex` on the host's PATH. The engine process
//! inherits the host's environment except host identity and the UI token.
//! `GOAT2_CLAUDE_BIN` is the Claude Code program the Claude driver starts (absolute path);
//! unset = `claude` on the host's PATH.
//! `GOAT2_GROK_BIN` and `GOAT2_FX_BIN` are the Grok and fx programs the ACP driver starts
//! (absolute paths); unset = `grok` / `fx` on the host's PATH.
//! `GOAT2_ANTIGRAVITY_BIN` is the Antigravity ACP executable (the `agy` CLI, or a runtime with its
//! `localharness_external` beside it); unset = the ACP runtime, then `agy`, on the host's PATH.
//! Antigravity signs in through GOAT 2's own profile under the data dir, never `~/.gemini`.
//! `GOAT2_ACP_MCP_BRIDGE` is GOAT's stdio MCP bridge for ACP agents; unset =
//! `goat2-acp-mcp-bridge` beside the `goat2-host` executable (read by the ACP driver).

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineChoice {
    Codex,
    Fake,
}

/// Who started the host (`host.json` `owner`). The app stops only a host it owns; a `service`
/// host (install script, `goat2-host serve`) is only disconnected when the app quits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostOwner {
    #[default]
    App,
    Service,
}

/// What the command line asks for.
#[derive(Debug, Clone)]
pub enum Command {
    /// Run the server (bare `goat2-host` or `goat2-host serve`). `wait` (`serve --wait`, what
    /// service units run): while another host serves the data dir, wait for it to leave instead
    /// of exiting 75.
    Run { cfg: HostConfig, wait: bool },
    /// Manage the per-user service.
    Service {
        command: crate::service::systemd::ServiceCommand,
        data_dir: PathBuf,
    },
    /// Print `{"version": ...}`.
    Version,
    /// Print whether a live server answers for the data dir (exit 0) or not (exit 1).
    Status { data_dir: PathBuf },
    /// Ask the data dir's running server to stop (token from `host.json`).
    Stop { data_dir: PathBuf },
    /// Show local attachment information without exposing the token.
    Connect { data_dir: PathBuf, json: bool },
    /// Install a verified host release.
    Update(crate::update::Options),
}

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub data_dir: PathBuf,
    pub port: u16,
    /// Token from the environment; `None` = generate and write to `host.json`.
    pub ui_token: Option<String>,
    pub engine: EngineChoice,
    /// `GOAT2_CODEX_BIN`: the Codex program; `None` = `codex` on PATH.
    pub codex_bin: Option<PathBuf>,
    /// `GOAT2_CLAUDE_BIN`: the Claude Code program; `None` = `claude` on PATH.
    pub claude_bin: Option<PathBuf>,
    /// `GOAT2_GROK_BIN`: the Grok program; `None` = `grok` on PATH.
    pub grok_bin: Option<PathBuf>,
    /// `GOAT2_FX_BIN`: the fx program; `None` = `fx` on PATH.
    pub fx_bin: Option<PathBuf>,
    /// `GOAT2_ANTIGRAVITY_BIN`: the Antigravity ACP executable; `None` = resolved on PATH.
    pub antigravity_bin: Option<PathBuf>,
    /// Exit when stdin closes (the parent died). Off for tests.
    pub exit_on_stdin_close: bool,
    /// Recorded in `host.json`; decides whether the app may stop this host.
    pub owner: HostOwner,
    /// `GOAT2_APP_OWNER_ID`: the desktop app that started this host, one id per data dir (v1's server owner
    /// tag). Recorded in `host.json`, `/health` and the owner log, so that app can later prove
    /// the host is its own before it replaces it. App-owned hosts only.
    pub owner_id: Option<String>,
}

impl Command {
    /// `goat2-host [serve|status|version] [--data-dir D] [--port P]` plus the env above.
    pub fn from_env_and_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut args: Vec<String> = args.into_iter().collect();
        let verb = match args.first().map(String::as_str) {
            Some(
                v @ ("serve" | "status" | "version" | "stop" | "service" | "connect" | "update"),
            ) => {
                let v = v.to_owned();
                args.remove(0);
                Some(v)
            }
            _ => None,
        };
        match verb.as_deref() {
            Some("update") => Ok(Self::Update(crate::update::Options::parse(args)?)),
            Some("service") => {
                let (command, data_dir) = crate::service::systemd::parse_args(args)?;
                Ok(Self::Service { command, data_dir })
            }
            Some("version") if args.is_empty() => Ok(Self::Version),
            Some("version") => Err(format!("unknown argument {}", args[0])),
            Some("status") => Ok(Self::Status {
                data_dir: HostConfig::from_env_and_args(args)?.data_dir,
            }),
            Some("stop") => Ok(Self::Stop {
                data_dir: HostConfig::from_env_and_args(args)?.data_dir,
            }),
            Some("connect") => {
                let json = take_flag(&mut args, "--json");
                Ok(Self::Connect {
                    data_dir: HostConfig::from_env_and_args(args)?.data_dir,
                    json,
                })
            }
            Some("serve") => {
                let mut service_args = vec!["serve".to_owned()];
                service_args.extend(args);
                crate::service::env::take_service_unit(&mut service_args)?;
                args = service_args.into_iter().skip(1).collect();
                let wait = take_flag(&mut args, "--wait");
                let mut cfg = HostConfig::from_env_and_args(args)?;
                // A service has no parent holding its stdin (launchd and systemd give /dev/null).
                cfg.exit_on_stdin_close = false;
                if std::env::var_os("GOAT2_HOST_OWNER").is_none() {
                    cfg.owner = HostOwner::Service;
                }
                if cfg.owner == HostOwner::Service {
                    // A service belongs to no app.
                    cfg.owner_id = None;
                }
                Ok(Self::Run { cfg, wait })
            }
            _ => Ok(Self::Run {
                cfg: HostConfig::from_env_and_args(args)?,
                wait: false,
            }),
        }
    }
}

/// Removes every `name` from `args`; true when there was one.
fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != name);
    args.len() != before
}

impl HostConfig {
    pub fn from_env_and_args(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut data_dir = std::env::var_os("GOAT2_DATA_DIR").map(PathBuf::from);
        let mut port = match std::env::var("GOAT2_HOST_PORT") {
            Ok(p) => Some(
                p.parse::<u16>()
                    .map_err(|e| format!("GOAT2_HOST_PORT: {e}"))?,
            ),
            Err(_) => None,
        };
        let ui_token = std::env::var("GOAT2_HOST_TOKEN")
            .ok()
            .filter(|t| !t.is_empty());
        let owner = match std::env::var("GOAT2_HOST_OWNER").as_deref() {
            Ok("app") | Err(_) => HostOwner::App,
            Ok("service") => HostOwner::Service,
            Ok(_) => return Err("GOAT2_HOST_OWNER: unknown owner".into()),
        };
        let owner_id = match std::env::var("GOAT2_APP_OWNER_ID") {
            Ok(id) if id.is_empty() => None,
            Ok(id)
                if id.len() <= 64
                    && id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
            {
                Some(id)
            }
            Ok(_) => {
                return Err(
                    "GOAT2_APP_OWNER_ID: letters, digits, - and _ only (at most 64)".to_owned(),
                );
            }
            Err(_) => None,
        };
        let engine = match std::env::var("GOAT2_ENGINE").as_deref() {
            Ok("fake") => EngineChoice::Fake,
            Ok("codex") | Err(_) => EngineChoice::Codex,
            Ok(_) => return Err("GOAT2_ENGINE: unknown engine".into()),
        };
        let program = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let codex_bin = program("GOAT2_CODEX_BIN");
        let claude_bin = program("GOAT2_CLAUDE_BIN");
        let grok_bin = program("GOAT2_GROK_BIN");
        let fx_bin = program("GOAT2_FX_BIN");
        let antigravity_bin = program("GOAT2_ANTIGRAVITY_BIN");
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--data-dir" => {
                    data_dir = Some(args.next().ok_or("--data-dir needs a value")?.into())
                }
                "--port" => {
                    port = Some(
                        args.next()
                            .ok_or("--port needs a value")?
                            .parse()
                            .map_err(|e| format!("--port: {e}"))?,
                    )
                }
                other => return Err(format!("unknown argument {other}")),
            }
        }
        let data_dir = resolve_data_dir(data_dir)?;
        Ok(Self {
            data_dir,
            port: port.unwrap_or(0),
            ui_token,
            engine,
            codex_bin,
            claude_bin,
            grok_bin,
            fx_bin,
            antigravity_bin,
            exit_on_stdin_close: true,
            owner,
            owner_id: if owner == HostOwner::App {
                owner_id
            } else {
                None
            },
        })
    }
}

/// Resolve a GOAT 2 data directory: explicit flag -> `GOAT2_DATA_DIR` -> `~/.goat2`, made absolute.
pub fn resolve_data_dir(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    let raw = match explicit.or_else(|| {
        std::env::var_os("GOAT2_DATA_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }) {
        Some(d) => d,
        None => home_dir()
            .ok_or("no HOME for the default data dir")?
            .join(".goat2"),
    };
    // Absolute, so the attachment paths named to an engine resolve from any thread cwd.
    std::path::absolute(&raw).map_err(|e| format!("data dir: {e}"))
}

/// The person's home: `HOME`, else `USERPROFILE` (Windows, where HOME is usually unset).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_relative_data_dir_becomes_absolute() {
        let cfg = super::HostConfig::from_env_and_args([
            "--data-dir".to_string(),
            "rel/goat2-data".to_string(),
        ])
        .unwrap();
        assert!(cfg.data_dir.is_absolute(), "{:?}", cfg.data_dir);
        assert_eq!(
            cfg.data_dir,
            std::env::current_dir().unwrap().join("rel/goat2-data")
        );
    }

    #[test]
    fn serve_is_a_service_that_ignores_stdin_and_the_bare_command_is_app_owned() {
        use super::{Command, HostOwner};
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let Command::Run { cfg: serve, wait } =
            Command::from_env_and_args(args(&["serve", "--wait", "--port", "0"])).unwrap()
        else {
            panic!("serve runs the server");
        };
        assert!(wait);
        if std::env::var_os("GOAT2_HOST_OWNER").is_none() {
            assert_eq!(serve.owner, HostOwner::Service);
        }
        assert!(!serve.exit_on_stdin_close);
        let Command::Run { cfg: app, wait } =
            Command::from_env_and_args(args(&["--port", "0"])).unwrap()
        else {
            panic!("bare runs the server");
        };
        assert!(app.exit_on_stdin_close);
        assert!(!wait);
        assert!(matches!(
            Command::from_env_and_args(args(&["version"])).unwrap(),
            Command::Version
        ));
        assert!(matches!(
            Command::from_env_and_args(args(&["status", "--data-dir", "/tmp/x"])).unwrap(),
            Command::Status { .. }
        ));
        assert!(Command::from_env_and_args(args(&["version", "--port", "1"])).is_err());
        assert!(matches!(
            Command::from_env_and_args(args(&["stop", "--data-dir", "/tmp/x"])).unwrap(),
            Command::Stop { .. }
        ));
        assert!(matches!(
            Command::from_env_and_args(args(&["connect", "--json", "--data-dir", "/tmp/x"]))
                .unwrap(),
            Command::Connect { json: true, .. }
        ));
    }
}
