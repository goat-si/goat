//! Connection catalog, 1-hop socket governor, lifecycle coordination, and route racing (`M1-A`).
//!
//! Disjoint lane ownership: `M1-A` owns `crates/goat2-client-core/src/supervisor/**` and
//! `crates/goat2-client-ffi/src/supervisor_ffi.rs`.

use crate::contracts::{CoreContractError, SecretStoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Hard cap on simultaneous active mobile host sockets (`mobile-socket-governor.ts`).
pub const MAX_ACTIVE_MOBILE_SOCKETS: u32 = 2;

/// Transport family used to reach a paired environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineConnectionKind {
    Pen,
    DirectLan,
    Tailscale,
    CloudRelay,
}

/// High-level connection state reported by the supervisor for an environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Suspended,
    Revoked,
}

/// Non-secret summary record of a machine in the connection catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogMachineSummary {
    pub environment_id: String,
    pub display_name: String,
    pub connection_kind: MachineConnectionKind,
    pub is_hub: bool,
    pub last_seen_ms: Option<u64>,
}

/// Typed error surface for `M1-A` supervisor operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SupervisorError {
    #[error("invalid supervisor input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("machine `{environment_id}` was not found in catalog")]
    MachineNotFound { environment_id: String },
    #[error("active socket cap ({limit}) reached")]
    SocketCapReached { limit: u32 },
    #[error(transparent)]
    SecretStore(#[from] SecretStoreError),
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
