//! Native Cursor engine over Cursor's own Agent Client Protocol server (`cursor-agent acp`).
//!
//! `cursor-agent` (installed as `cursor-agent` and `agent`) runs a JSON-RPC 2.0 ACP server on
//! stdin/stdout with `cursor-agent acp`. This crate is a Cursor [flavor::Cursor] of GOAT's shared ACP
//! driver (`goat2-engine-acp`, used only through its public exports): the shared driver owns the
//! process, the protocol, prompts, interrupts, resume, permission requests and usage updates; the
//! flavor adds what is Cursor's own (launch, the `grok` binary guard, `cursor/ask_question` and
//! `cursor/create_plan`, Cursor's notifications, mode policy, `CURSOR_CONFIG_DIR`). [factory] wraps the
//! ACP factory with Cursor's CLI sign-in ([auth]) and account usage limits ([usage]).
//!
//! Why not the protocol `@cursor/sdk` speaks: the SDK (1.2.0) embeds Cursor's agent runtime in-process
//! and talks to `api2.cursor.sh` over a private ConnectRPC/protobuf stream (`agent.v1.AgentService/Run`);
//! a clean-room port of that is not possible from public sources. ACP is public.
//!
//! The host registers this driver for Cursor by default; `GOAT2_CURSOR_NATIVE=0` ([native_enabled])
//! puts Cursor back on the engine helper until the helper is deleted (Node Exit EH-2). With the switch
//! unset, a host that has the helper but no Cursor CLI ([cli_available]) keeps Cursor on the helper,
//! which embeds Cursor's SDK and needs no CLI (goat2-host-engines `host_sdk_factories`).
//!
//! Module map:
//! - [flavor], the Cursor [goat2_engine_acp::AcpFlavor].
//! - [ext], Cursor's ACP extension requests and notifications.
//! - [capabilities], the flags before the agent's own `initialize` answer refines them.
//! - [factory], [goat2_engine_api::EngineFactory] for Cursor.
//! - [args], the program and environment of a `cursor-agent` process.
//! - [probe], parsers for `--version` and `status` text.
//! - [auth], sign-in through `cursor-agent login` / `logout`.
//! - [usage], Cursor account usage limits (dashboard API, `CURSOR_API_KEY` only).

pub mod args;
pub mod auth;
pub mod capabilities;
pub mod ext;
pub mod factory;
pub mod flavor;
pub mod probe;
pub mod usage;

/// The environment switch that selects this driver for Cursor.
pub const NATIVE_SWITCH_ENV: &str = "GOAT2_CURSOR_NATIVE";

/// A Cursor program for every instance, read by the host's factory (otherwise [args::DEFAULT_PROGRAM]
/// from PATH).
pub const BIN_ENV: &str = "GOAT2_CURSOR_BIN";

/// Whether `GOAT2_CURSOR_NATIVE` keeps the native driver: on unless `0`, `false`, `no` or `off`
/// (any case; [goat2_engine_api::native_switch]).
pub fn native_enabled(value: Option<&str>) -> bool {
    goat2_engine_api::native_switch::native_selected(value.map(std::ffi::OsStr::new))
}

/// [native_enabled] for the host's own environment.
pub fn native_enabled_from_env() -> bool {
    goat2_engine_api::native_switch::native_selected_from_env(NATIVE_SWITCH_ENV)
}

/// `GOAT2_CURSOR_NATIVE` spelled out in the host's environment: `Some(true)` explicit on, `Some(false)`
/// explicit off, None unset (the host picks: [cli_available]).
pub fn native_choice_from_env() -> Option<bool> {
    goat2_engine_api::native_switch::explicit(std::env::var_os(NATIVE_SWITCH_ENV).as_deref())
}

/// Whether this host can run the native driver without an instance's own program: [BIN_ENV] names
/// one, or [args::DEFAULT_PROGRAM] is on the host's PATH. Reads the file system only.
pub fn cli_available() -> bool {
    std::env::var_os(BIN_ENV).is_some_and(|value| !value.is_empty())
        || program_on_path(std::env::var_os("PATH").as_deref())
}

/// Whether [args::DEFAULT_PROGRAM] is a runnable file in one of `path`'s folders (on Windows also
/// with `.exe`, `.cmd` or `.bat`).
pub fn program_on_path(path: Option<&std::ffi::OsStr>) -> bool {
    let Some(path) = path else {
        return false;
    };
    let names: &[&str] = if cfg!(windows) {
        &[
            "cursor-agent.exe",
            "cursor-agent.cmd",
            "cursor-agent.bat",
            "cursor-agent",
        ]
    } else {
        &[args::DEFAULT_PROGRAM]
    };
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .any(|dir| names.iter().any(|name| runnable(&dir.join(name))))
}

fn runnable(file: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(file) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_switch_is_on_by_default_and_only_an_explicit_off_turns_it_off() {
        for on in ["1", "true", "TRUE", " yes ", "On", "", "native", "2"] {
            assert!(super::native_enabled(Some(on)), "{on}");
        }
        for off in ["0", "false", "FALSE", " no ", "off", "Off"] {
            assert!(!super::native_enabled(Some(off)), "{off}");
        }
        assert!(super::native_enabled(None));
    }

    #[cfg(unix)]
    #[test]
    fn the_cli_is_found_only_as_a_runnable_file_on_an_absolute_path_entry() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join(super::args::DEFAULT_PROGRAM);
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        let path = |dirs: &[&std::path::Path]| std::env::join_paths(dirs).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            !super::program_on_path(Some(&path(&[&empty, &bin]))),
            "not executable"
        );
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(super::program_on_path(Some(&path(&[&empty, &bin]))));
        assert!(!super::program_on_path(Some(&path(&[&empty]))));
        assert!(
            !super::program_on_path(Some(std::ffi::OsStr::new("bin"))),
            "relative entry"
        );
        assert!(!super::program_on_path(None));
    }
}
