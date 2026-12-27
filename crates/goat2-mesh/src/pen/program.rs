//! The Pen 2 program this host runs: `goat2-pen-rust`, one per channel. GOAT shipped a Go `goat2-pen` as well until Phase 4c
//! (docs/design/devlog/2026-12-27-pen-go-retirement-4c-part3.md). A machine can still have that one running or installed as a
//! service, so the host tells the two apart in the one status request of its probe ([STATUS_PROBE_LINE], [marked_rust])
//! and moves the node to Rust. Every other request goes out alone, which a daemon of either program serves.

use super::home::PenChannel;

/// The probe's request. A Rust daemon answers a compact status that starts with `"impl":"rust"`; Go ignores `continue` and
/// answers its whole status without `impl`.
pub const STATUS_PROBE_LINE: &[u8] = b"{\"op\":\"status\",\"continue\":true}\n";

/// The Rust-only op that stops a daemon without writing the `down` marker.
pub const YIELD_LINE: &[u8] = b"{\"op\":\"impl.yield\"}\n";

/// What diagnostics say while a Go daemon that this host cannot replace serves the node.
pub const LEGACY_GO_DAEMON: &str = "a Go goat2-pen from an earlier GOAT version runs this Pen node";

/// The executable's file name for a channel: `goat2-pen-rust` or `goat2-dev-pen-rust`, plus `.exe` on Windows.
pub fn binary_name(channel: PenChannel) -> String {
    let base = match channel {
        PenChannel::Release => "goat2-pen-rust",
        PenChannel::Dev => "goat2-dev-pen-rust",
    };
    format!("{base}{}", std::env::consts::EXE_SUFFIX)
}

/// True when a status reply comes from a Rust daemon: Go sends `impl` nowhere.
pub fn marked_rust(status: &serde_json::Value) -> bool {
    status.get("impl").and_then(serde_json::Value::as_str) == Some("rust")
}
