//! A small MCP client over a line-delimited JSON-RPC stream (the MCP stdio transport): the
//! handshake, `tools/list` and `tools/call`. Generic over the reader and writer so tests drive it
//! through in-memory pipes; [super::aside] gives it a child process's stdout and stdin.

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::Instant;

/// The MCP protocol version this client asks for.
pub(super) const PROTOCOL_VERSION: &str = "2025-06-18";

/// Longest line read from the server; a longer one ends the session.
const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;
/// Most text one tool answer may carry (its text parts joined); more fails the call.
pub(super) const MAX_TOOL_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

/// Why a call did not produce an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum McpError {
    /// The request was not (fully) written: the server never saw it, and the session is over.
    NotSent,
    /// The server closed its output (it exited) after the request was written: the session is
    /// over and the request may have run.
    Closed,
    /// No answer before the deadline. The written request may still run; a partly read answer
    /// is kept, so the session stays usable.
    Timeout,
    /// The server broke the protocol (bad JSON, an overlong line, a missing result).
    Protocol(&'static str),
    /// A JSON-RPC error answer, with its message.
    Rpc(String),
}

/// A tool's answer: its text content joined by newlines, and whether it reported an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ToolOutput {
    pub(super) text: String,
    pub(super) is_error: bool,
}

pub(super) type BoxedReader = Box<dyn AsyncRead + Send + Unpin>;
pub(super) type BoxedWriter = Box<dyn AsyncWrite + Send + Unpin>;

/// One MCP session. Calls take `&mut self`, so one session serves one call at a time.
pub(super) struct McpStdio {
    reader: BufReader<BoxedReader>,
    writer: BoxedWriter,
    /// Bytes of a line not finished yet. Kept across a read deadline, so a late answer is still
    /// framed correctly when the next call reads it.
    partial: Vec<u8>,
    next_id: u64,
}

impl McpStdio {
    pub(super) fn new(reader: BoxedReader, writer: BoxedWriter) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
            partial: Vec::new(),
            next_id: 1,
        }
    }

    /// The MCP handshake (`initialize`, then `notifications/initialized`) followed by
    /// `tools/list`. Answers the names of the server's tools.
    pub(super) async fn initialize(
        &mut self,
        client_name: &str,
        deadline: Instant,
    ) -> Result<Vec<String>, McpError> {
        self.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": client_name, "version": env!("CARGO_PKG_VERSION")},
            }),
            deadline,
        )
        .await?;
        self.write(
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            deadline,
        )
        .await?;
        let listed = self.request("tools/list", json!({}), deadline).await?;
        let tools = listed
            .get("tools")
            .and_then(Value::as_array)
            .ok_or(McpError::Protocol("tools/list answered without tools"))?;
        Ok(tools
            .iter()
            .filter_map(|tool| tool.get("name").and_then(Value::as_str).map(str::to_owned))
            .collect())
    }

    /// Calls one tool and answers its text content, at most [MAX_TOOL_OUTPUT_BYTES].
    pub(super) async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
        deadline: Instant,
    ) -> Result<ToolOutput, McpError> {
        let result = self
            .request(
                "tools/call",
                json!({"name": name, "arguments": arguments}),
                deadline,
            )
            .await?;
        let parts: Vec<&str> = result
            .get("content")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect()
            })
            .ok_or(McpError::Protocol("tools/call answered without content"))?;
        let joined_len =
            parts.iter().map(|p| p.len()).sum::<usize>() + parts.len().saturating_sub(1);
        if joined_len > MAX_TOOL_OUTPUT_BYTES {
            return Err(McpError::Protocol("tool output too large"));
        }
        let text = parts.join("\n");
        Ok(ToolOutput {
            text,
            is_error: result.get("isError").and_then(Value::as_bool) == Some(true),
        })
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, McpError> {
        let id = self.next_id;
        self.next_id += 1;
        self.write(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
            deadline,
        )
        .await?;
        loop {
            let message = self.read_message(deadline).await?;
            // Notifications and answers to calls that timed out earlier are skipped.
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                let text = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("error without a message");
                return Err(McpError::Rpc(text.to_owned()));
            }
            return message
                .get("result")
                .cloned()
                .ok_or(McpError::Protocol("answer without a result"));
        }
    }

    async fn write(&mut self, message: &Value, deadline: Instant) -> Result<(), McpError> {
        let mut line = serde_json::to_vec(message).map_err(|_| McpError::NotSent)?;
        line.push(b'\n');
        let writing = async {
            self.writer.write_all(&line).await?;
            self.writer.flush().await
        };
        // A failed or cut write never reached the server whole: it cannot have run it.
        match tokio::time::timeout_at(deadline, writing).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) | Err(_) => Err(McpError::NotSent),
        }
    }

    async fn read_message(&mut self, deadline: Instant) -> Result<Value, McpError> {
        loop {
            // read_until appends to `partial` as bytes arrive, so a deadline keeps them.
            let limit = (MAX_LINE_BYTES + 1).saturating_sub(self.partial.len() as u64);
            let mut limited = (&mut self.reader).take(limit);
            let reading = limited.read_until(b'\n', &mut self.partial);
            let read = match tokio::time::timeout_at(deadline, reading).await {
                Ok(Ok(read)) => read,
                Ok(Err(_)) => return Err(McpError::Closed),
                Err(_) => return Err(McpError::Timeout),
            };
            if read == 0 && self.partial.last() != Some(&b'\n') {
                return Err(McpError::Closed);
            }
            if self.partial.last() != Some(&b'\n') {
                if self.partial.len() as u64 > MAX_LINE_BYTES {
                    return Err(McpError::Protocol("line too long"));
                }
                continue;
            }
            let line = std::mem::take(&mut self.partial);
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            return serde_json::from_slice(&line).map_err(|_| McpError::Protocol("not JSON"));
        }
    }
}

#[cfg(test)]
pub(super) mod fake {
    //! An in-memory MCP server for tests: answers the handshake itself and hands every
    //! `tools/call` to a script.

    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{DuplexStream, duplex};

    /// What the fake answers to one `tools/call` (its params). None never answers it; an answer
    /// of [CLOSE] ends the server (its process exited).
    pub(crate) type CallScript = Arc<dyn Fn(&Value) -> Option<Value> + Send + Sync>;

    /// The answer that makes the fake server exit.
    pub(crate) const CLOSE: &str = "__close";

    /// A tool result with text content.
    pub(crate) fn tool_text(text: &str, is_error: bool) -> Value {
        json!({"content": [{"type": "text", "text": text}], "isError": is_error})
    }

    /// Starts a fake server listing `tools` and answering calls with `script`. Answers the
    /// client's reader and writer, a count of the calls it received, and a handle that ends the
    /// server (its process died).
    pub(crate) fn serve(
        tools: &'static [&'static str],
        script: CallScript,
    ) -> (
        BoxedReader,
        BoxedWriter,
        Arc<AtomicUsize>,
        tokio::task::AbortHandle,
    ) {
        let (client_side, server_side) = duplex(1 << 20);
        let calls = Arc::new(AtomicUsize::new(0));
        let server = tokio::spawn(run(server_side, tools, script, calls.clone()));
        let (read, write) = tokio::io::split(client_side);
        (
            Box::new(read),
            Box::new(write),
            calls,
            server.abort_handle(),
        )
    }

    async fn run(
        stream: DuplexStream,
        tools: &'static [&'static str],
        script: CallScript,
        calls: Arc<AtomicUsize>,
    ) {
        let (read, mut write) = tokio::io::split(stream);
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let Some(id) = message.get("id").cloned() else {
                continue;
            };
            let result = match message["method"].as_str() {
                Some("initialize") => Some(
                    json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {"tools": {}}}),
                ),
                Some("tools/list") => Some(json!({
                    "tools": tools.iter().map(|name| json!({"name": name})).collect::<Vec<_>>()
                })),
                Some("tools/call") => {
                    calls.fetch_add(1, Ordering::SeqCst);
                    script(&message["params"])
                }
                _ => None,
            };
            if result.as_ref().is_some_and(|r| r.get(CLOSE).is_some()) {
                return;
            }
            if let Some(result) = result {
                let mut out =
                    serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
                        .unwrap();
                out.push(b'\n');
                if write.write_all(&out).await.is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "mcp_stdio_tests.rs"]
mod tests;
