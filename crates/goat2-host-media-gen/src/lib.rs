//! GOAT 2 Layer 2 media generation & editing engine (`goat2-host-media-gen`).
//!
//! Strictly ToS-safe official BYOK execution engine (Google GenAI / Vertex AI, OpenAI Images,
//! xAI Imagine Image & Video) wired directly into `goat2-host-mcp` and `goat2-host-ws` without
//! adding dependencies, fields, or locks to `goat2-host-core`.

pub mod byos;
pub mod capabilities;
pub mod circuit_breaker;
mod context;
pub mod download;
pub mod error;
pub mod file_tokens;
pub mod idempotency;
pub mod imaging;
pub mod inputs;
pub mod library;
pub mod provider_prefs;
pub mod providers;
pub mod save_path;
pub mod service;
pub mod validate;

#[cfg(test)]
mod byos_tests;
#[cfg(all(test, unix))]
mod fenced_tests;
#[cfg(test)]
mod options_tests;
#[cfg(test)]
mod tests;

pub use byos::probe::{ByosRuntime, LiveRoutesSnapshot};
pub use byos::{ByosCliRunner, CliCommandOutput, CliCommandSpec};
pub use capabilities::{
    MODEL_PROFILES, ModelProfile, SECRET_GEMINI_API_KEY, SECRET_OPENAI_API_KEY,
    SECRET_VERTEX_ACCESS_TOKEN, SECRET_VERTEX_LOCATION, SECRET_VERTEX_PROJECT, SECRET_XAI_API_KEY,
    build_capabilities, default_model_for, find_model,
};
pub use circuit_breaker::{
    ByokCircuitBreaker, ByokCircuitConfig, ByokCircuitConfigError, ByokCircuitOpen,
    ByokCircuitPermit, ByokCircuitSnapshot,
};
pub use context::{MediaExecutionContext, MediaReceiverCheck};
pub use error::MediaGenError;
pub use providers::ProviderEndpoints;
pub use service::{MediaGenService, validate_thread_id};

// Linked so its isolation runs before the tests: the vault stays out of the system keyring.
#[cfg(test)]
use goat2_host_testkit as _;
