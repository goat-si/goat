//! JSON-RPC notifications to a pooled server: `notifications/initialized` ends the MCP handshake, and
//! servers of the Python SDK answer nothing before it.

use serde_json::{Value, json};

use super::{PooledStdioLease, StdioPoolError};

impl PooledStdioLease {
    /// Sends `method` to the subprocess this lease holds now. There is no answer to wait for.
    pub async fn notify(&self, method: &str, params: Value) -> Result<(), StdioPoolError> {
        let slot = self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        let mut frame = serde_json::to_vec(&message)
            .map_err(|_| StdioPoolError::InvalidRequest("failed to serialize JSON-RPC request"))?;
        frame.push(b'\n');
        let sent = slot.writer_sender().await?.send(frame).await;
        sent.map_err(|_| StdioPoolError::ProcessCrashed {
            server_name: slot.server_name.clone(),
            reason: "subprocess stdin writer closed".to_owned(),
        })
    }
}
