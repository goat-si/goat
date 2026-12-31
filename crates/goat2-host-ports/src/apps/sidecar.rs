//! The local MCP program of a level 2 app, as the hub sees it. goat2-host-mcp runs it on the shared stdio
//! pool.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::SecretPlaintext;
use serde_json::Value;

/// Secret values by the name of their variable.
pub type Env = BTreeMap<String, SecretPlaintext>;

/// Another spec is another program: the one before it ends first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarSpec {
    pub app_id: String,
    pub bundle_id: String,
    pub command: String,
    pub args: Vec<String>,
    /// How long it may stand unused before it ends.
    pub idle_timeout: Duration,
    /// What the owner bound for it. Neither an answer nor an error of the program holds one of the values.
    pub env: Env,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidecarError {
    /// It did not start, was stopped, ended before it answered, or sent an answer that says nothing.
    Unavailable(String),
    Timeout,
    /// The program's own JSON-RPC error.
    Refused(String),
}

/// Writes the program's files and answers their folder. It may block.
pub type Unpack = Arc<dyn Fn() -> Result<PathBuf, SidecarError> + Send + Sync>;

/// Which programs are meant.
pub type Which = fn(&SidecarSpec) -> bool;

#[async_trait]
pub trait SidecarRunner: Send + Sync {
    /// The program of `spec`, which starts with its first call. After [Self::stop] what this answered
    /// before can start nothing any more.
    async fn open(
        &self,
        spec: SidecarSpec,
        unpack: Unpack,
    ) -> Result<Arc<dyn Sidecar>, SidecarError>;
    /// Ends the program of an app and returns once it is gone.
    async fn stop(&self, app_id: &str);
    async fn stop_where(&self, ends: Which);
    /// Ends every program and starts none after that, also none for a call that is still on its way.
    async fn close(&self);
}

#[async_trait]
pub trait Sidecar: Send + Sync {
    async fn call(&self, tool: &str, args: Value) -> Result<Value, SidecarError>;
}
