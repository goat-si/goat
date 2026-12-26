//! Native OpenCode driver (both generations), replacing the `apps/engine-helper` OpenCode engines.
//!
//! One OpenCode server per GOAT thread: GOAT starts `opencode serve` on loopback with a fresh
//! password ([runtime::server]) or connects to a configured external server, then speaks the
//! server's authenticated HTTP API and listens on its SSE bus ([runtime::http], [runtime::sse]).
//! The installed (or external) server's version picks the generation: 1.x ([v1], the
//! `@opencode-ai/sdk@1.15.13` API ported from `apps/engine-helper/src/engines/opencode/`) or 2.x
//! ([v2], the `@opencode/client@2.0.28` `/api` surface ported from
//! `apps/engine-helper/src/engines/opencode2/`). [seam] holds the interfaces between the shared
//! core and the generations.
//!
//! The host registers this native driver for OpenCode.

mod account_files;
pub(crate) mod common;
mod factory;
pub(crate) mod runtime;
pub(crate) mod seam;
pub(crate) mod select;
pub(crate) mod session;
pub(crate) mod sink;
pub(crate) mod v1;
pub(crate) mod v2;

pub use factory::OpencodeFactory;
