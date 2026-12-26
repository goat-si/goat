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
//! The host registers this native driver for Cursor. For parity details and upstream ACP
//! limits, see `docs/design/devlog/2026-12-11-cursor-native-parity.md`.
//!
//! Module map:
//! - [flavor], the Cursor [goat2_engine_acp::AcpFlavor].
//! - [ext], Cursor's ACP extension requests and notifications (the todo list per session).
//! - [mcp_identity], Cursor's MCP call shapes for screen approval identity.
//! - [subagents], Cursor's task calls and subagent child sessions.
//! - [capabilities], the flags before the agent's own `initialize` answer refines them.
//! - [factory], [goat2_engine_api::EngineFactory] for Cursor.
//! - [args], the program and environment of a `cursor-agent` process.
//! - [model_write], the selected model and its options as Cursor's picker takes them.
//! - [diff_normalize], Cursor's file diffs without the header lines it leaves in them.
//! - [error_watch], failures the CLI reports only as reply text.
//! - [disposable], the files a session leaves on disk and when GOAT may remove them.
//! - [probe], parsers for `--version` and `status` text.
//! - [selection], credential-free version checks for Cursor command names.
//! - [unified], whether the Cursor program is the unified Grok Build binary behind `grok`.
//! - [auth], sign-in through `cursor-agent login` / `logout`.
//! - [stored_sign_in], GOAT's stored browser sign-in and each instance's credential scope.
//! - [usage], Cursor account usage limits (dashboard API with GOAT-held credentials only).

pub mod args;
pub mod auth;
pub mod capabilities;
pub mod diff_normalize;
pub mod disposable;
pub mod error_watch;
pub mod ext;
pub mod factory;
pub mod flavor;
pub mod mcp_identity;
pub mod model_write;
pub mod probe;
mod selection;
pub mod stored_sign_in;
pub mod subagents;
pub mod unified;
pub mod usage;

/// A Cursor program for every instance, read by the host's factory (otherwise [args::DEFAULT_PROGRAM]
/// from PATH).
pub const BIN_ENV: &str = "GOAT2_CURSOR_BIN";

/// Cursor's own page for its CLI and its installers. The engine helper bundled Cursor's SDK; the
/// native driver needs `cursor-agent`, so an upgraded host without it points the person here (setup
/// documentation link, the "not installed" probe message). On macOS and Linux the host also offers an
/// in-app install with Cursor's `cursor.com/install` (goat2-host-engines `install_recipes`).
pub const INSTALL_DOCS_URL: &str = "https://cursor.com/cli";
