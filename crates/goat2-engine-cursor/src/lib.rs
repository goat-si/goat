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
//! The host runs Cursor on this driver with `GOAT2_CURSOR_NATIVE=1`, or with the switch unset on a host
//! that has no engine helper; with the switch unset and a helper, Cursor stays on the helper until
//! EH-2 flips it (goat2-host-engines `host_selection`). Parity with the helper and the upstream
//! `cursor-agent acp` ceilings (no active steering, native turn ids or plan streaming):
//! `docs/design/devlog/2026-12-11-cursor-native-parity.md`.
//! `GOAT2_CURSOR_NATIVE=0` ([native_enabled]) always keeps the helper.
//!
//! Module map:
//! - [flavor], the Cursor [goat2_engine_acp::AcpFlavor].
//! - [ext], Cursor's ACP extension requests and notifications (the todo list per session).
//! - [mcp_identity], Cursor's MCP call shapes for screen approval identity.
//! - [subagents], Cursor's task calls and subagent child sessions.
//! - [capabilities], the flags before the agent's own `initialize` answer refines them.
//! - [factory], [goat2_engine_api::EngineFactory] for Cursor.
//! - [args], the program and environment of a `cursor-agent` process.
//! - [probe], parsers for `--version` and `status` text.
//! - [unified], whether the Cursor program is the unified Grok Build binary behind `grok`.
//! - [auth], sign-in through `cursor-agent login` / `logout`.
//! - [stored_sign_in], GOAT's stored browser sign-in and each instance's credential scope.
//! - [usage], Cursor account usage limits (dashboard API with GOAT-held credentials only).

pub mod args;
pub mod auth;
pub mod capabilities;
pub mod ext;
pub mod factory;
pub mod flavor;
pub mod mcp_identity;
pub mod probe;
pub mod stored_sign_in;
pub mod subagents;
pub mod unified;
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
/// explicit off, None unset (the host picks: the helper when it has one).
pub fn native_choice_from_env() -> Option<bool> {
    goat2_engine_api::native_switch::explicit(std::env::var_os(NATIVE_SWITCH_ENV).as_deref())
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
}
