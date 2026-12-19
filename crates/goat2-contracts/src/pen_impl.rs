//! The host's choice of Pen implementation (Phase 4a-1, docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md;
//! blueprint docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md "Host opt-in switch contract"): the Labs
//! setting in Settings > System > Machines, and what the host runs. `GOAT_PEN_IMPL` in the host's environment always wins
//! over the setting; the host reads both once, at start, so a changed setting takes effect at the next start.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Which Pen 2 implementation a host runs: Go `goat2-pen` (the default) or the opt-in Rust `goat2-pen-rust`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum PenImplChoice {
    #[default]
    Go,
    Rust,
}

impl PenImplChoice {
    /// The wire text: "go" or "rust".
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Go => "go",
            Self::Rust => "rust",
        }
    }

    /// True for the default, which settings.json does not write.
    pub fn is_go(&self) -> bool {
        *self == Self::Go
    }
}

/// What decided the implementation a host runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PenImplSource {
    /// `GOAT_PEN_IMPL` in the host's environment (it wins over the setting).
    Env,
    /// The Labs setting chose Rust.
    Setting,
    /// Neither: Go, the default.
    Default,
}

/// The implementation this host process runs and why (`host_status.penImpl`), fixed for the life of the process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PenImplStatus {
    pub active: PenImplChoice,
    pub source: PenImplSource,
}
