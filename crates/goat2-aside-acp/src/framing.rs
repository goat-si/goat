//! Bounded newline-delimited JSON-RPC frame reader for `aside-acp` stdio.

use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// Maximum bytes accepted for a single inbound JSON-RPC line on stdio (64 MiB, matching
/// `goat2-engine-acp` and accommodating base64-encoded media prompts up to 20 MiB raw).
pub(crate) const MAX_STDIN_LINE_BYTES: usize = 64 * 1024 * 1024;

/// Read one `\n`-delimited line from `reader` bounded to [`MAX_STDIN_LINE_BYTES`].
pub(crate) async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<String>> {
    read_bounded_line_with_cap(reader, MAX_STDIN_LINE_BYTES).await
}

/// Read one `\n`-delimited line from `reader` bounded to `max_bytes`, failing immediately with
/// `InvalidData` on oversized or newline-less streams instead of exhausting RAM.
pub(crate) async fn read_bounded_line_with_cap<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        let newline = available.iter().position(|&b| b == b'\n');
        let content_len = newline.unwrap_or(available.len());
        if buf.len().saturating_add(content_len) > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "ACP stdio line exceeds maximum frame size",
            ));
        }
        buf.extend_from_slice(&available[..content_len]);
        reader.consume(content_len + usize::from(newline.is_some()));
        if newline.is_some() {
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::read_bounded_line_with_cap;

    #[tokio::test]
    async fn rejects_newline_less_oversized_stdin_frames() {
        let exact = format!("{}\n", "a".repeat(32));
        let mut r = tokio::io::BufReader::with_capacity(8, exact.as_bytes());
        assert_eq!(
            read_bounded_line_with_cap(&mut r, 32)
                .await
                .unwrap()
                .unwrap()
                .len(),
            32
        );
        let overflow = "x".repeat(33);
        let mut r = tokio::io::BufReader::with_capacity(8, overflow.as_bytes());
        assert_eq!(
            read_bounded_line_with_cap(&mut r, 32)
                .await
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
    }
}
