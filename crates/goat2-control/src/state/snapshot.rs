use super::*;

/// Encodes `state` into the bounded, versioned binary zstd format:
/// `SNAPSHOT_MAGIC` (4 bytes) || `SNAPSHOT_VERSION` (2-byte LE) || `zstd(JSON)`.
///
/// Fails with [`std::io::ErrorKind::InvalidData`] if the serialized JSON exceeds
/// [`MAX_SNAPSHOT_UNCOMPRESSED_BYTES`] or the encoded output exceeds
/// [`MAX_SNAPSHOT_COMPRESSED_BYTES`].
pub fn try_encode_snapshot(state: &ControlState) -> std::io::Result<Vec<u8>> {
    let bad = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
    let json = serde_json::to_vec(state).map_err(|e| bad(e.to_string()))?;
    if json.len() > MAX_SNAPSHOT_UNCOMPRESSED_BYTES {
        return Err(bad(format!(
            "snapshot uncompressed payload ({} bytes) exceeds limit ({MAX_SNAPSHOT_UNCOMPRESSED_BYTES})",
            json.len()
        )));
    }
    let compressed = zstd::encode_all(&json[..], 3)?;
    let total = SNAPSHOT_MAGIC.len() + 2 + compressed.len();
    if total > MAX_SNAPSHOT_COMPRESSED_BYTES {
        return Err(bad(format!(
            "snapshot compressed size ({total} bytes) exceeds limit ({MAX_SNAPSHOT_COMPRESSED_BYTES})"
        )));
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&SNAPSHOT_MAGIC);
    out.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
    out.extend_from_slice(&compressed);
    Ok(out)
}

/// Encodes `state` into the versioned binary zstd snapshot format.
/// Panics only if `state` exceeds the snapshot size caps; prefer [`try_encode_snapshot`] on
/// fallible paths.
pub fn encode_snapshot(state: &ControlState) -> Vec<u8> {
    try_encode_snapshot(state).expect("control snapshot encodes within bounds")
}

/// Decodes a bounded snapshot written by this build (binary zstd v2) or an earlier JSON v1
/// snapshot; refuses newer format versions, invalid headers, oversized inputs, and oversized
/// decompressed payloads (defending against decompression bombs).
pub fn decode_snapshot(bytes: &[u8]) -> std::io::Result<ControlState> {
    use std::io::Read;

    let bad = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
    if bytes.is_empty() {
        return Err(bad("snapshot is empty".to_owned()));
    }
    if bytes[0] == b'{' {
        if bytes.len() > MAX_SNAPSHOT_UNCOMPRESSED_BYTES {
            return Err(bad(format!(
                "JSON snapshot size ({} bytes) exceeds limit ({MAX_SNAPSHOT_UNCOMPRESSED_BYTES})",
                bytes.len()
            )));
        }
        #[derive(Deserialize)]
        struct JsonDoc {
            v: u16,
            state: serde_json::Value,
        }
        let doc: JsonDoc = serde_json::from_slice(bytes).map_err(|e| bad(e.to_string()))?;
        if doc.v > SNAPSHOT_VERSION {
            return Err(bad(format!(
                "snapshot format {} is newer than this build ({SNAPSHOT_VERSION})",
                doc.v
            )));
        }
        if doc.v != 1 {
            return Err(bad(format!(
                "JSON snapshot format {} is not supported (expected 1)",
                doc.v
            )));
        }
        return serde_json::from_value::<ControlState>(doc.state)
            .map_err(|e| bad(e.to_string()))?
            .validate_hub_snapshot();
    }

    if bytes.len() > MAX_SNAPSHOT_COMPRESSED_BYTES {
        return Err(bad(format!(
            "snapshot compressed size ({} bytes) exceeds limit ({MAX_SNAPSHOT_COMPRESSED_BYTES})",
            bytes.len()
        )));
    }
    let header_len = SNAPSHOT_MAGIC.len() + 2;
    if bytes.len() < header_len {
        return Err(bad("snapshot header truncated".to_owned()));
    }
    if bytes[..SNAPSHOT_MAGIC.len()] != SNAPSHOT_MAGIC {
        return Err(bad("invalid snapshot header magic".to_owned()));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version < 2 || version > SNAPSHOT_VERSION {
        return Err(bad(format!(
            "binary snapshot format {version} is not supported by this build (supported: 2..={SNAPSHOT_VERSION})"
        )));
    }
    let decoder = zstd::stream::read::Decoder::new(&bytes[header_len..])
        .map_err(|e| bad(format!("invalid snapshot compression stream: {e}")))?;
    let mut limited = decoder.take((MAX_SNAPSHOT_UNCOMPRESSED_BYTES + 1) as u64);
    let mut json = Vec::new();
    limited
        .read_to_end(&mut json)
        .map_err(|e| bad(format!("snapshot decompression failed: {e}")))?;
    if json.len() > MAX_SNAPSHOT_UNCOMPRESSED_BYTES {
        return Err(bad(format!(
            "snapshot decompressed payload exceeds limit ({MAX_SNAPSHOT_UNCOMPRESSED_BYTES} bytes)"
        )));
    }
    serde_json::from_slice::<ControlState>(&json)
        .map_err(|e| bad(e.to_string()))?
        .validate_hub_snapshot()
}
