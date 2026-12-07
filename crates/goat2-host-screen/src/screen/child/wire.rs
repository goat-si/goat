//! The cell wire: framed JSON writes and cancel-safe reads, and parsing `goat.call` frames.

use super::*;

pub(super) async fn send_frame<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    frame: &Value,
) -> Result<(), ChildError> {
    let mut bytes = serde_json::to_vec(frame).map_err(|_| ChildError::Protocol)?;
    if bytes.len() as u64 > FRAME_LIMIT {
        return Err(ChildError::Protocol);
    }
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Cancel-safe frame reader for `tokio::select!`. Partial bytes stay in `buf` if the future is
/// dropped before a newline arrives.
pub(super) async fn read_frame_cancel_safe<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> Result<Value, ChildError> {
    loop {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            if pos as u64 > FRAME_LIMIT {
                buf.clear();
                return Err(ChildError::Protocol);
            }
            let line: Vec<u8> = buf.drain(..=pos).collect();
            return serde_json::from_slice(&line).map_err(|_| ChildError::Protocol);
        }
        if buf.len() as u64 > FRAME_LIMIT {
            buf.clear();
            return Err(ChildError::Protocol);
        }
        let remaining = (FRAME_LIMIT as usize + 2).saturating_sub(buf.len());
        let n = reader.take(remaining as u64).read_until(b'\n', buf).await?;
        if n == 0 {
            return Err(ChildError::Protocol);
        }
    }
}

pub(super) struct ParsedGoatCall {
    pub(super) path: String,
    pub(super) args: Value,
    pub(super) is_describe: bool,
    pub(super) is_task: bool,
    pub(super) parallel: bool,
    pub(super) line: Option<u32>,
}

pub(super) fn parse_goat_call(method_name: &str, frame: &Value) -> Option<ParsedGoatCall> {
    let parallel = frame
        .get("parallel")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let line = frame
        .get("callLine")
        .or_else(|| frame.get("line"))
        .or_else(|| frame.get("callerLine"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let arr = frame.get("args").and_then(Value::as_array);
    match method_name {
        "goat.call" | "goat_call" => {
            // Check top-level `frame["path"]` FIRST (the wire format emitted by goat2-screen-cell)
            // so a tool argument named `path` (e.g. `workspace.read({ path: "README.md" })`) is
            // never confused with the tool path.
            let (path, args) = if let Some(p) = frame.get("path").and_then(Value::as_str) {
                (
                    p.to_owned(),
                    arr.and_then(|a| a.first())
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                )
            } else if let Some(p) = arr.and_then(|a| a.first()).and_then(Value::as_str) {
                (
                    p.to_owned(),
                    arr.and_then(|a| a.get(1))
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                )
            } else if let Some(obj) = arr.and_then(|a| a.first()).and_then(Value::as_object)
                && let Some(p) = obj.get("path").and_then(Value::as_str)
            {
                (
                    p.to_owned(),
                    obj.get("args").cloned().unwrap_or_else(|| json!({})),
                )
            } else {
                return Some(ParsedGoatCall {
                    path: String::new(),
                    args: json!({}),
                    is_describe: false,
                    is_task: false,
                    parallel,
                    line,
                });
            };
            let is_task = path == "task.create";
            Some(ParsedGoatCall {
                path,
                args,
                is_describe: false,
                is_task,
                parallel,
                line,
            })
        }
        "goat.describe" | "goat_describe" => {
            let first = arr.and_then(|a| a.first());
            let args = match first {
                Some(Value::String(query)) => json!({"query": query}),
                Some(other) => other.clone(),
                None => json!({}),
            };
            Some(ParsedGoatCall {
                path: "goat.describe".to_owned(),
                args,
                is_describe: true,
                is_task: false,
                parallel,
                line,
            })
        }
        "goat.task" | "goat_task" => {
            let args = arr
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or_else(|| json!({}));
            Some(ParsedGoatCall {
                path: "task.create".to_owned(),
                args,
                is_describe: false,
                is_task: true,
                parallel,
                line,
            })
        }
        _ => None,
    }
}
