//! Connect Apps: one typed list from the host's catalog, installed connectors and channels.
//!
//! [project_connect_apps] takes the body of `GET /api/connectors/snapshot` and a [ConnectAppsQuery] as JSON. It is pure:
//! the same input gives the same list. It returns codes and never display text. The rules replace the separate ones in the
//! Swift, Kotlin and TypeScript clients. `tests/fixtures/connect_apps_projection.json` holds the shared cases.

mod actions;
mod google;
mod project;
mod query;
mod state;
mod taxonomy;
mod types;
mod wire;

#[cfg(test)]
mod tests;

pub use query::{ConnectAppLocalState, ConnectAppsQuery};
pub use types::{
    ConnectAppAccount, ConnectAppAction, ConnectAppApproval, ConnectAppCategory, ConnectAppItem,
    ConnectAppKind, ConnectAppSetup, ConnectAppSetupKind, ConnectAppState, ConnectAppStateReason,
    ConnectAppsCategoryCount, ConnectAppsEmptyReason, ConnectAppsMachine, ConnectAppsProjection,
    ConnectAppsSection, ConnectAppsSectionKind, ConnectAppsStatus, ConnectAppsView,
    GoogleAiTransferFingerprint, GoogleAiTransferPolicy, GoogleAiTransferState,
};

/// Version of the JSON this module returns.
pub const CONNECT_APPS_SCHEMA_VERSION: i32 = 1;

/// Input that cannot be projected. The text names a place in the input and never repeats its content.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectAppsError {
    #[error("{0}")]
    InvalidSnapshot(String),
    #[error("{0}")]
    InvalidQuery(String),
}

impl ConnectAppsError {
    /// Stable code for the FFI envelope.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidSnapshot(_) => "invalid_snapshot",
            Self::InvalidQuery(_) => "invalid_query",
        }
    }
}

/// serde's own message can quote the input, so only the position is kept.
fn json_position(what: &str, error: &serde_json::Error) -> String {
    format!(
        "{what} is not valid at line {} column {}",
        error.line(),
        error.column()
    )
}

/// Projects one computer's connectors snapshot. Empty text or `null` as the snapshot means none was loaded.
pub fn project_connect_apps(
    snapshot_json: &str,
    query_json: &str,
) -> Result<ConnectAppsProjection, ConnectAppsError> {
    let query = query::parse(query_json)?;
    let snapshot = wire::parse(snapshot_json)?;
    Ok(project::project(snapshot.as_ref(), &query))
}
