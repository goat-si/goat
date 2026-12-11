//! Engine drivers for GOAT v1 providers that only work through a Node SDK or a JSONL RPC mode.
//!
//! - [helper]: Cursor (`@cursor/sdk`), OpenCode (`@opencode-ai/sdk/v2`) and Muse
//!   (`@muse-code/sdk`) run inside `apps/engine-helper`, one Node process per thread, spoken to
//!   over one stdio JSONL shape (`apps/engine-helper/PROTOCOL.md`).
//! - Pi and OmO (`--mode rpc`) are driven from Rust directly: v1 `provider-pi/src/server/rpc.ts` is
//!   plain LF-delimited JSON request/response plus events, so a Node hop would add nothing.
//!   Use [PiFactory::for_driver] to select either kind and
//!   [PiFactory::with_attachment_resolver] to supply saved files for a thread. Binary overrides
//!   are available through [PiFactory::with_binary] and per-session launch settings.
//!
//! One engine process (and its process group) per thread: a crash ends only that thread's run.

pub mod attachments;
pub mod capabilities;
pub mod catalog;
/// Redaction of helper-compatible engine events and diagnostics.
pub mod event_redaction;
pub mod helper;
mod jsonl;
pub mod muse;
pub mod pi;
pub mod process;
mod terminal;

pub use attachments::AttachmentResolver;
pub use goat2_engine_api::native_switch;
pub use helper::{HELPER_CHILD_NODE_OPTIONS, HelperEngine, HelperFactory, HelperLaunch};
pub use muse::MuseFactory;
pub use pi::{PiFactory, PiProfile};
