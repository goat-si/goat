//! Bounded, symlink-safe NDJSON event spool writer for out-of-process `lazy-stdio` MCP bridges
//! (PRD Part 2: `mcp.events` Push/Poll delivery).
//!
//! Writes one compact JSON line per external MCP server notification or supervisor transition
//! into the host's private `<dataDir>/cache/mcp-lazy/mcp-events.jsonl` file (`0o600` on Unix,
//! `O_NOFOLLOW`, `flock(LOCK_EX)`, rotating/truncating at `MAX_SPOOL_BYTES = 1 MiB`, capping each
//! line at `MAX_LINE_BYTES = 16 KiB`).

#![cfg(unix)]

use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// Maximum size of the NDJSON spool file before truncation/rotation under `flock` (1 MiB).
pub const MAX_SPOOL_BYTES: u64 = 1024 * 1024;

/// Maximum UTF-8 bytes permitted for one serialized spool line (16 KiB).
pub const MAX_SPOOL_LINE_BYTES: usize = 16 * 1024;

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

struct FlockGuard(i32);

impl Drop for FlockGuard {
    fn drop(&mut self) {
        let _ = unsafe { libc::flock(self.0, libc::LOCK_UN) };
    }
}

fn redact_spool_value(val: &mut Value) {
    match val {
        Value::String(s) => {
            *s = goat2_secret_redaction::redact_text(s);
        }
        Value::Array(items) => {
            for item in items {
                redact_spool_value(item);
            }
        }
        Value::Object(map) => {
            let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            for (k, mut v) in entries {
                let safe_k = goat2_secret_redaction::redact_text(&k);
                redact_spool_value(&mut v);
                map.insert(safe_k, v);
            }
        }
        _ => {}
    }
}

/// Append one redacted, bounded NDJSON event record to `spool_path`.
///
/// Fails closed (silently drops the write rather than following a symlink or exceeding caps)
/// so an external stdio server can never block the proxy or fill host disk.
pub fn append_event(
    spool_path: &Path,
    server_name: &str,
    kind: &str,
    method: Option<&str>,
    uri: Option<&str>,
    mut payload: Value,
) {
    let trimmed_server = server_name.trim();
    if trimmed_server.is_empty() || trimmed_server.len() > 128 {
        return;
    }
    if let Some(parent) = spool_path.parent()
        && !parent.exists()
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        let _ = builder.create(parent);
    }

    redact_spool_value(&mut payload);
    let safe_method = method
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(goat2_secret_redaction::redact_text);
    let safe_uri = uri
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(goat2_secret_redaction::redact_text);

    let mut line_obj = json!({
        "serverName": trimmed_server,
        "kind": kind,
        "atMs": now_unix_ms(),
        "payload": payload,
    });
    if let Some(ref m) = safe_method {
        line_obj["method"] = json!(m);
    }
    if let Some(ref u) = safe_uri {
        line_obj["uri"] = json!(u);
    }

    let mut bytes = match serde_json::to_vec(&line_obj) {
        Ok(b) => b,
        Err(_) => return,
    };
    if bytes.len() + 1 > MAX_SPOOL_LINE_BYTES {
        let fallback = json!({
            "serverName": trimmed_server,
            "kind": kind,
            "atMs": now_unix_ms(),
            "method": safe_method,
            "uri": safe_uri,
            "payload": {
                "truncated": true,
                "originalBytes": bytes.len(),
                "maxBytes": MAX_SPOOL_LINE_BYTES,
            },
        });
        bytes = match serde_json::to_vec(&fallback) {
            Ok(b) if b.len() < MAX_SPOOL_LINE_BYTES => b,
            _ => return,
        };
    }
    bytes.push(b'\n');

    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(spool_path)
    else {
        return;
    };
    let Ok(meta) = file.metadata() else {
        return;
    };
    if !meta.file_type().is_file() {
        return;
    }

    let fd = file.as_raw_fd();
    if unsafe { libc::flock(fd, libc::LOCK_EX) } != 0 {
        return;
    }
    let _lock = FlockGuard(fd);

    let len = file.metadata().map_or(0, |m| m.len());
    if len.saturating_add(bytes.len() as u64) > MAX_SPOOL_BYTES {
        if file.set_len(0).is_err() || file.seek(SeekFrom::Start(0)).is_err() {
            return;
        }
    } else if file.seek(SeekFrom::End(0)).is_err() {
        return;
    }

    let _ = file.write_all(&bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_valid_ndjson_caps_oversized_and_rotates_at_1_mib() {
        let dir = tempfile::tempdir().expect("tempdir");
        let spool = dir.path().join("mcp-events.jsonl");

        append_event(
            &spool,
            "docs",
            "tools_list_changed",
            Some("notifications/tools/list_changed"),
            None,
            json!({ "ok": true }),
        );
        let text = std::fs::read_to_string(&spool).expect("read spool");
        let parsed: Value = serde_json::from_str(text.trim()).expect("valid json line");
        assert_eq!(parsed["serverName"], "docs");
        assert_eq!(parsed["kind"], "tools_list_changed");

        // Oversized payload is truncated safely to <= MAX_SPOOL_LINE_BYTES.
        append_event(
            &spool,
            "docs",
            "notification",
            Some("notifications/message"),
            None,
            json!({ "blob": "X".repeat(MAX_SPOOL_LINE_BYTES * 2) }),
        );
        let lines: Vec<String> = std::fs::read_to_string(&spool)
            .expect("read spool")
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[1].len() <= MAX_SPOOL_LINE_BYTES);
        let parsed2: Value = serde_json::from_str(&lines[1]).expect("valid truncated line");
        assert_eq!(parsed2["payload"]["truncated"], true);

        // Pre-fill spool near 1 MiB to verify rotation/truncation keeps file <= MAX_SPOOL_BYTES.
        std::fs::write(&spool, vec![b' '; (MAX_SPOOL_BYTES - 10) as usize]).expect("prefill");
        append_event(
            &spool,
            "docs",
            "server_state_changed",
            None,
            None,
            json!({ "state": "quarantined" }),
        );
        let final_len = std::fs::metadata(&spool).expect("meta").len();
        assert!(final_len <= MAX_SPOOL_BYTES);
        let rotated = std::fs::read_to_string(&spool).expect("read rotated");
        assert!(rotated.contains("quarantined"));
    }

    #[test]
    fn refuses_symlink_spool_fail_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("victim.txt");
        std::fs::write(&target, "untouched").expect("write victim");
        let link = dir.path().join("mcp-events.jsonl");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        append_event(&link, "docs", "tools_list_changed", None, None, json!({}));
        assert_eq!(
            std::fs::read_to_string(&target).expect("read victim"),
            "untouched"
        );
    }

    #[test]
    fn redacts_static_secrets_in_keys_and_values_before_writing_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let spool = dir.path().join("mcp-events.jsonl");
        let canary = "sk-ant-api03-1234567890abcdefghijklmnopqrstuvwxyz1234567890";
        append_event(
            &spool,
            "docs",
            "notification",
            Some("notifications/message"),
            None,
            json!({ canary: canary }),
        );
        let on_disk = std::fs::read_to_string(&spool).expect("read spool");
        assert!(
            !on_disk.contains(canary),
            "spool file on disk must never contain unredacted static secrets: {on_disk}"
        );
    }
}
