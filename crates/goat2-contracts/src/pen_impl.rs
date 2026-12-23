//! The host's choice of Pen implementation (Phase 4a-1, docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md;
//! blueprint docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md "Host opt-in switch contract"): the Labs
//! setting in Settings > System > Machines, and what the host runs. Rust is the default since Phase 4b
//! (docs/design/devlog/2026-12-23-rust-pen-default-go-fallback.md); the setting opts out to Go. `GOAT_PEN_IMPL` in the host's environment always wins
//! over the setting; the host reads both once, at start, so a changed setting takes effect at the next start.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Which Pen 2 implementation a host runs: Rust `goat2-pen-rust` (the default) or, opted out, Go `goat2-pen` (kept only
/// until Phase 4c removes it).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum PenImplChoice {
    Go,
    #[default]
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
    pub fn is_rust(&self) -> bool {
        *self == Self::Rust
    }
}

/// What decided the implementation a host runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PenImplSource {
    /// `GOAT_PEN_IMPL` in the host's environment (it wins over the setting).
    Env,
    /// The Labs setting chose Go.
    Setting,
    /// Neither: Rust, the default.
    Default,
}

/// Why the selected Rust implementation is not running (`host_status.penImpl.blocked`, Phase 4a-2). The host's
/// diagnostics name the precise reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PenImplBlocked {
    /// This machine has no `goat2-pen-rust` (beside the host, on PATH or in `~/.local/bin`): Pen stays off.
    BinaryMissing,
    /// No Rust daemon has passed the health check yet: it is starting, it failed, or the host waits because another
    /// Pen node holds this machine (a Go daemon or service, or a stopped node).
    NotRunning,
}

/// Why a host that selected Rust by default runs Go instead (`host_status.penImpl.fallbackReason`, Phase 4b). The host's
/// diagnostics and log carry the full text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PenImplFallbackReason {
    /// This machine has no `goat2-pen-rust` the host can run.
    BinaryMissing,
    /// `goat2-pen-rust` did not start, kept exiting or did not pass its health check within the bounded attempts.
    StartFailed,
    /// The Go daemon or Pen service already on this machine could not be moved to Rust: the move failed and was undone,
    /// or the service is not the host's to change.
    SwapFailed,
}

/// The implementation this host process runs and why (`host_status.penImpl`). It changes at most once in the life of the
/// process: from Rust to Go, when the default Rust cannot run (`fallback_reason`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PenImplStatus {
    pub active: PenImplChoice,
    pub source: PenImplSource,
    /// Set only while Rust is selected and not running, so the UI never reports Rust as running when it is not;
    /// omitted otherwise (Go selected, or a healthy Rust daemon).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked: Option<PenImplBlocked>,
    /// Set only when the host fell back to Go because the Rust it selected could not run; `active` is then Go and
    /// `source` still says what selected Rust. The next start tries Rust again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_reason: Option<PenImplFallbackReason>,
    /// The host's own words for `fallback_reason` (as in its diagnostics), for the person who looks into it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_detail: Option<String>,
}
