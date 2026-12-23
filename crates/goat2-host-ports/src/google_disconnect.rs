//! The port between the disconnect routes (goat2-host-ws) and the host that owns threads, memory and
//! engine sessions.

use async_trait::async_trait;
use goat2_contracts::{GoogleDisconnectPreview, GoogleDisconnectResult};

use crate::api::Refusal;

#[async_trait]
pub trait GoogleDisconnectApi: Send + Sync + 'static {
    /// What a confirmed disconnect of `connector_id` would remove now. Changes nothing.
    async fn preview(&self, connector_id: &str) -> Result<GoogleDisconnectPreview, Refusal>;
    /// Sign the connector out and remove its data. The caller has the person's confirmation. The
    /// work goes on when the caller goes away, and an unfinished one goes on after a restart.
    async fn purge(&self, connector_id: &str) -> Result<GoogleDisconnectResult, Refusal>;
}
