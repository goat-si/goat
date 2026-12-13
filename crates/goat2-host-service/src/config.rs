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

/// Which update pipeline `goat2-host update` runs.
#[derive(Debug, Clone)]
pub enum UpdateCommand {
    /// Archive-based release staging (`--archive` / `--base-url`).
    Archive(crate::update::Options),
    /// Ed25519-signed atomic binary update (`--manifest` + `--candidate` + `--target` +
    /// `--keyring` / `--public-key`).
    Signed(crate::service::updater::SignedUpdateCliOptions),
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
    /// Switch the per-user service to this launcher's version (the remote upgrade's activation):
    /// [crate::service::activate::run].
    ServiceActivate { data_dir: PathBuf },
    /// Print `{"version": ...}`.
    Version,
    /// Print whether a live server answers for the data dir (exit 0) or not (exit 1).
    Status { data_dir: PathBuf },
    /// Ask the data dir's running server to stop (token from `host.json`).
    Stop { data_dir: PathBuf },
    /// Show local attachment information without exposing the token.
    Connect { data_dir: PathBuf, json: bool },
    /// Install a verified host release.
    Update(UpdateCommand),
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
            Some("update") => {
                let has_signed = crate::service::updater::has_signed_update_args(&args);
                let has_archive = crate::service::updater::has_archive_update_args(&args);
                if has_signed && has_archive {
                    return Err(
                        "cannot combine archive update flags (such as --archive or --base-url) \
                         with signed update flags (such as --manifest or --candidate)"
                            .to_owned(),
                    );
                }
                if has_signed {
                    Ok(Self::Update(UpdateCommand::Signed(
                        crate::service::updater::parse_signed_update_args(args)?,
                    )))
                } else {
                    Ok(Self::Update(UpdateCommand::Archive(
                        crate::update::Options::parse(args)?,
                    )))
                }
            }
            Some("service") if args.first().map(String::as_str) == Some("activate") => {
                // Only --data-dir, as for status.
                args[0] = "status".into();
                let (_, data_dir) = crate::service::systemd::parse_args(args)?;
                Ok(Self::ServiceActivate { data_dir })
            }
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

/// Default working directory for threads created without a project or an explicit cwd.
pub fn default_thread_cwd() -> Result<String, String> {
    #[cfg(windows)]
    {
        windows_default_cwd(home_dir(), std::env::current_dir)
    }
    #[cfg(not(windows))]
    {
        Ok(std::env::var("HOME").unwrap_or_else(|_| "/".to_owned()))
    }
}

#[cfg(windows)]
fn windows_default_cwd(
    home: Option<PathBuf>,
    current_dir: impl FnOnce() -> std::io::Result<PathBuf>,
) -> Result<String, String> {
    let qualified = |path: PathBuf| {
        path.to_str()
            .filter(|_| path.is_absolute())
            .map(str::to_owned)
    };
    // A slash without a drive prefix is not an absolute Windows working directory.
    home.and_then(qualified)
        .or_else(|| current_dir().ok().and_then(qualified))
        .ok_or_else(|| "Could not find an absolute Windows working directory.".to_owned())
}

/// The home whose `.ssh` the system ssh reads: every ssh path GOAT uses (its pins and confs, `~/.ssh/config`, the
/// check before each ssh) must name the same folder. Unix: `HOME`, as OpenSSH. Windows: the profile folder of this
/// process's account, found the way OpenSSH for Windows finds `~` (contrib/win32/win32compat/pwd.c `get_passwd`,
/// PowerShell/openssh-portable @ 588d479731d6: the token user's SID, then
/// `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\<SID>\ProfileImagePath` with environment
/// strings expanded); `HOME` and `USERPROFILE` are never read there. OpenSSH falls back to the Windows folder when
/// that value is missing; GOAT refuses instead (an error, and no ssh is started). Other uses of the home (data dir,
/// update prefix, leases) keep [home_dir].
pub fn ssh_home_dir() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        windows_profile_dir().map_err(|e| {
            format!(
                "GOAT could not find your Windows profile folder, where Windows OpenSSH keeps ~/.ssh ({e}); GOAT does \
                 not start ssh without it."
            )
        })
    }
    #[cfg(not(windows))]
    {
        home_dir().ok_or_else(|| "no HOME, so GOAT cannot find ~/.ssh.".to_owned())
    }
}

/// `ProfileImagePath` of this process's account (see [ssh_home_dir]): an existing absolute folder.
#[cfg(windows)]
fn windows_profile_dir() -> Result<PathBuf, String> {
    use std::os::windows::ffi::OsStringExt as _;
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };
    let sid = goat2_host_kit::owner_acl::current_user_sid()
        .map_err(|e| format!("this account's SID: {e}"))?;
    let key: Vec<u16> =
        format!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList\\{sid}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
    let value: Vec<u16> = "ProfileImagePath".encode_utf16().chain(Some(0)).collect();
    // Without RRF_NOEXPAND a REG_EXPAND_SZ value is expanded and returned as REG_SZ.
    let flags = RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY;
    let mut len: u32 = 0;
    // SAFETY: both strings are NUL-terminated; a null buffer asks for the size in bytes.
    let err = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if err != 0 {
        return Err(format!(
            "ProfileImagePath: {}",
            std::io::Error::from_raw_os_error(err as i32)
        ));
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: buf holds `bytes` bytes; the strings are NUL-terminated.
    let err = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if err != 0 {
        return Err(format!(
            "ProfileImagePath: {}",
            std::io::Error::from_raw_os_error(err as i32)
        ));
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..end]));
    if !path.is_absolute() || !path.is_dir() {
        return Err(format!(
            "ProfileImagePath {} is not a folder",
            path.display()
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn uses_the_qualified_windows_profile_for_the_default_cwd() {
        let profile = r"C:\Users\QA User";
        let cwd = super::windows_default_cwd(Some(profile.into()), || {
            panic!("a valid profile should not need a fallback")
        });
        assert_eq!(cwd.as_deref(), Ok(profile));
    }

    #[cfg(windows)]
    #[test]
    fn falls_back_to_the_process_directory_when_the_home_lacks_a_drive() {
        let process_dir = r"D:\GOAT QA";
        let cwd = super::windows_default_cwd(Some("/".into()), || Ok(process_dir.into()));
        assert_eq!(cwd.as_deref(), Ok(process_dir));
    }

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
        if std::env::var_os("GOAT2_HOST_OWNER").is_some()
            && std::env::var_os("GOAT2_TEST_CONFIG_CLEAN_CHILD").is_none()
        {
            let mut cmd = std::process::Command::new(crate::test_self_exe());
            goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
            let status = cmd
                .args([
                    "--exact",
                    "config::tests::serve_is_a_service_that_ignores_stdin_and_the_bare_command_is_app_owned",
                    "--test-threads=1",
                ])
                .env("GOAT2_TEST_CONFIG_CLEAN_CHILD", "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        use super::{Command, HostOwner};
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let Command::Run { cfg: serve, wait } =
            Command::from_env_and_args(args(&["serve", "--wait", "--port", "0"])).unwrap()
        else {
            panic!("serve runs the server");
        };
        assert!(wait);
        assert_eq!(serve.owner, HostOwner::Service);
        assert!(!serve.exit_on_stdin_close);
        let Command::Run { cfg: app, wait } =
            Command::from_env_and_args(args(&["--port", "0"])).unwrap()
        else {
            panic!("bare runs the server");
        };
        assert_eq!(app.owner, HostOwner::App);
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
            Command::from_env_and_args(args(&["service", "activate", "--data-dir", "/tmp/x"])).unwrap(),
            // The data dir is made absolute (`C:\tmp\x` on Windows).
            Command::ServiceActivate { data_dir } if data_dir == std::path::absolute("/tmp/x").unwrap()
        ));
        assert!(Command::from_env_and_args(args(&["service", "activate", "--no-start"])).is_err());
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

    #[test]
    fn update_command_wires_signed_ed25519_updater_and_fails_closed_on_missing_keys() {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;
        use ring::rand::SystemRandom;
        use ring::signature::{Ed25519KeyPair, KeyPair};
        use sha2::{Digest, Sha256};

        use super::{Command, UpdateCommand};
        use crate::service::updater::{
            UpdateManifest, current_target_triple, default_trusted_keyring_path,
            run_signed_cli_update_with_health_check,
        };

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let manifest_path = dir.path().join("manifest.json");
        let old_bytes = b"old-v2.0.0";
        let new_bytes = b"new-v2.1.0-signed";
        std::fs::write(&target, old_bytes).unwrap();
        std::fs::write(&candidate, new_bytes).unwrap();

        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pub_b64 = STANDARD.encode(pair.public_key().as_ref());

        let digest = Sha256::digest(new_bytes);
        let mut sha_hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut sha_hex, "{b:02x}");
        }
        let triple = current_target_triple();
        let mut manifest = UpdateManifest {
            version: "2.1.0".to_owned(),
            target_triple: triple.clone(),
            size_bytes: new_bytes.len() as u64,
            sha256: sha_hex,
            key_id: "release-2026".to_owned(),
            signature_ed25519: String::new(),
        };
        let sig = pair.sign(&manifest.canonical_signing_bytes());
        manifest.signature_ed25519 = STANDARD.encode(sig.as_ref());
        std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

        // Missing trusted keyring fails closed (cannot silently bypass Ed25519 verification).
        assert!(
            Command::from_env_and_args([
                "update".to_owned(),
                "--data-dir".to_owned(),
                dir.path().to_string_lossy().into_owned(),
                "--manifest".to_owned(),
                manifest_path.to_string_lossy().into_owned(),
                "--candidate".to_owned(),
                candidate.to_string_lossy().into_owned(),
                "--target".to_owned(),
                target.to_string_lossy().into_owned(),
            ])
            .is_err()
        );

        // Inline --public-key is refused by default in production CLI.
        assert!(
            Command::from_env_and_args([
                "update".to_owned(),
                "--data-dir".to_owned(),
                dir.path().to_string_lossy().into_owned(),
                "--manifest".to_owned(),
                manifest_path.to_string_lossy().into_owned(),
                "--candidate".to_owned(),
                candidate.to_string_lossy().into_owned(),
                "--target".to_owned(),
                target.to_string_lossy().into_owned(),
                "--public-key".to_owned(),
                format!("release-2026={pub_b64}"),
            ])
            .is_err()
        );

        // Mixing signed --manifest with unsigned --archive fails closed.
        assert!(
            Command::from_env_and_args([
                "update".to_owned(),
                "--manifest".to_owned(),
                manifest_path.to_string_lossy().into_owned(),
                "--archive".to_owned(),
                candidate.to_string_lossy().into_owned(),
            ])
            .is_err()
        );

        // Install owner-only pinned trusted keyring at `<data_dir>/release-keyring.json`.
        let keyring_path = default_trusted_keyring_path(dir.path());
        std::fs::write(
            &keyring_path,
            serde_json::to_vec(&serde_json::json!([
                {
                    "key_id": "release-2026",
                    "public_key": pub_b64,
                }
            ]))
            .unwrap(),
        )
        .unwrap();
        // Owner-only on every OS: a temp folder may let other accounts write (Windows ACL inheritance).
        goat2_engine_api::private_fs::restrict_file(&keyring_path).unwrap();

        // Full signed update uses the pinned trusted keyring and applies atomically.
        let Command::Update(UpdateCommand::Signed(opts)) = Command::from_env_and_args([
            "update".to_owned(),
            "--data-dir".to_owned(),
            dir.path().to_string_lossy().into_owned(),
            "--manifest".to_owned(),
            manifest_path.to_string_lossy().into_owned(),
            "--candidate".to_owned(),
            candidate.to_string_lossy().into_owned(),
            "--target".to_owned(),
            target.to_string_lossy().into_owned(),
            "--current-version".to_owned(),
            "2.0.0".to_owned(),
            "--target-triple".to_owned(),
            triple,
        ])
        .unwrap() else {
            panic!("expected Command::Update(UpdateCommand::Signed(..))");
        };

        let receipt = run_signed_cli_update_with_health_check(&opts, |installed| {
            assert_eq!(std::fs::read(installed).unwrap(), new_bytes);
            Ok(())
        })
        .unwrap();
        assert_eq!(receipt.version, "2.1.0");
        assert_eq!(receipt.key_id, "release-2026");
        assert_eq!(std::fs::read(&target).unwrap(), new_bytes);
    }

    #[test]
    fn update_command_routes_archive_with_public_key_to_archive_and_rejects_mixed_flags() {
        use std::path::PathBuf;

        use super::{Command, UpdateCommand};

        // Archive update with --public-key must route to UpdateCommand::Archive, not Signed.
        let Command::Update(UpdateCommand::Archive(opts)) = Command::from_env_and_args([
            "update".to_owned(),
            "--archive".to_owned(),
            "/tmp/pkg.tar.gz".to_owned(),
            "--public-key".to_owned(),
            "/tmp/pub.key".to_owned(),
        ])
        .expect("archive update with --public-key must parse") else {
            panic!("expected Command::Update(UpdateCommand::Archive(..))");
        };
        assert_eq!(opts.archive, Some(PathBuf::from("/tmp/pkg.tar.gz")));
        assert_eq!(opts.public_key, Some(PathBuf::from("/tmp/pub.key")));

        // Base-url archive update with --public-key also routes to UpdateCommand::Archive.
        let Command::Update(UpdateCommand::Archive(base_opts)) = Command::from_env_and_args([
            "update".to_owned(),
            "--base-url".to_owned(),
            "https://releases.example.com/goat2".to_owned(),
            "--public-key".to_owned(),
            "/tmp/pub.key".to_owned(),
        ])
        .expect("base-url archive update with --public-key must parse") else {
            panic!("expected Command::Update(UpdateCommand::Archive(..))");
        };
        assert_eq!(
            base_opts.base_url.as_deref(),
            Some("https://releases.example.com/goat2")
        );
        assert_eq!(base_opts.public_key, Some(PathBuf::from("/tmp/pub.key")));

        // Standalone --public-key without archive flags still routes to Signed and fails closed.
        let err = Command::from_env_and_args([
            "update".to_owned(),
            "--public-key".to_owned(),
            "release-2026=AAAA".to_owned(),
        ])
        .expect_err("standalone --public-key without --archive must fail closed");
        assert!(
            err.contains("--manifest"),
            "expected signed update error requiring --manifest, got: {err}"
        );

        // Mixing --archive with --manifest fails closed with a clear error.
        let mixed_err = Command::from_env_and_args([
            "update".to_owned(),
            "--archive".to_owned(),
            "/tmp/pkg.tar.gz".to_owned(),
            "--manifest".to_owned(),
            "/tmp/manifest.json".to_owned(),
        ])
        .expect_err("mixing --archive and --manifest must fail closed");
        assert!(
            mixed_err.contains("cannot combine") || mixed_err.contains("unknown argument"),
            "unexpected mixed-flag error: {mixed_err}"
        );

        // Mixing --archive with --manifest-url also fails closed.
        assert!(
            Command::from_env_and_args([
                "update".to_owned(),
                "--archive".to_owned(),
                "/tmp/pkg.tar.gz".to_owned(),
                "--manifest-url".to_owned(),
                "https://releases.example.com/manifest.json".to_owned(),
            ])
            .is_err()
        );
    }
}
