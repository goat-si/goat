//! Native Cursor engine: drives the `cursor-agent` CLI (installed as `agent`, older installs only
//! `cursor-agent`) in print mode, one process per turn, reading its `stream-json` NDJSON from stdout.
//!
//! Why the CLI and not the protocol `@cursor/sdk` speaks: the SDK (1.2.0) embeds Cursor's agent runtime
//! in-process and talks to `api2.cursor.sh` over a private bidirectional ConnectRPC/protobuf stream
//! (`agent.v1.AgentService/Run`); a clean-room Rust port of that is not possible from public sources.
//! The CLI's print mode is documented: `--output-format stream-json --stream-partial-output`,
//! `--resume <chatId>`, `--model`, `--force`, `--list-models`, `status`/`login`/`logout`.
//!
//! What the transport cannot do, the capabilities say ([capabilities::native]): no live steering (the
//! host steers by interrupt and restart), no approval callbacks (print mode either runs every tool,
//! `--force`, or refuses those not allowed by the CLI's own permissions), no snapshot reads.
//!
//! The host registers this driver instead of the engine-helper one only when `GOAT2_CURSOR_NATIVE=1`
//! ([native_enabled]); the helper stays the default until the native driver is verified live.
//!
//! Module map:
//! - [wire], stdout record parser.
//! - [items], TurnItem JSON builders (the engine-helper item shapes) and their conversion.
//! - [projection], per-turn state machine from wire records to [goat2_engine_api::EngineEvent]s.
//! - [failure], classify a failed run (sign-in, usage limit, transport) from positive evidence.
//! - [args], the argv and environment of one turn's process.
//! - [turn], one turn's process: spawn, pump stdout, interrupt, exit.
//! - [session], [goat2_engine_api::EngineSession] over successive turn processes.
//! - [probe], version, sign-in state and models without a session.
//! - [usage], Cursor account usage limits (dashboard API) for the provider entry.
//! - [auth], sign-in through `cursor-agent login` / `logout`.
//! - [factory], [goat2_engine_api::EngineFactory].

pub mod args;
pub mod auth;
pub mod capabilities;
pub mod factory;
pub mod failure;
pub mod items;
pub mod probe;
pub mod projection;
pub mod session;
pub mod turn;
pub mod usage;
pub mod wire;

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
