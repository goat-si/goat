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
//! The host registers this driver instead of the engine-helper one only when `GOAT2_CURSOR_NATIVE=1`
//! ([native_enabled]); the helper stays the default until the native driver is verified live.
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
pub mod mcp_identity;
pub mod probe;
pub mod stored_sign_in;
pub mod subagents;
pub mod usage;

/// The environment switch that selects this driver for Cursor.
pub const NATIVE_SWITCH_ENV: &str = "GOAT2_CURSOR_NATIVE";

/// Whether `GOAT2_CURSOR_NATIVE` turns the native driver on: `1`, `true`, `yes` or `on` (any case).
pub fn native_enabled(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// [native_enabled] for the host's own environment.
pub fn native_enabled_from_env() -> bool {
    native_enabled(std::env::var(NATIVE_SWITCH_ENV).ok().as_deref())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_switch_takes_only_truthy_values() {
        for on in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(super::native_enabled(Some(on)), "{on}");
        }
        for off in ["", "0", "false", "no", "native", "2"] {
            assert!(!super::native_enabled(Some(off)), "{off}");
        }
        assert!(!super::native_enabled(None));
    }
}
