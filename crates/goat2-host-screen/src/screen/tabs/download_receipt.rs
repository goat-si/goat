//! Request parsing and sanitized non-executable receipt normalization for `tab.waitForDownload()`.

use super::*;
use crate::direct_cdp::ops_download::{
    DownloadVerifyError, MAX_DOWNLOAD_BYTES, is_blocked_program, verify_and_hash_download_file,
};
use goat2_contracts::screen_relay::ScreenTabDownloadWaitMs;

const DOWNLOAD_WAIT_DEFAULT_MS: u32 = 30_000;

fn options(args: &Value) -> Value {
    let mut object = args.as_object().cloned().unwrap_or_default();
    object.remove("targetRef");
    Value::Object(object)
}

/// Builds `ScreenTabRequest::WaitForDownload` for `tab.waitForDownload({ timeoutMs?, filenameGlob? })`.
pub(super) fn wait_for_download_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    let opts = options(args);
    let bad = || {
        invalid_arg(
            "waitForDownload takes timeoutMs (0..120000), filenameGlob (or filename), and urlIncludes (or url); nothing was sent.",
            "Click what starts the download, then await tab.waitForDownload({ filenameGlob: '*.csv', timeoutMs: 30000 }).",
        )
    };
    let Some(map) = opts.as_object() else {
        return Err(bad());
    };
    if map.keys().any(|k| {
        !matches!(
            k.as_str(),
            "timeoutMs" | "filenameGlob" | "filename" | "urlIncludes" | "url"
        )
    }) {
        return Err(bad());
    }
    if map.contains_key("filenameGlob") && map.contains_key("filename") {
        return Err(bad());
    }
    if map.contains_key("urlIncludes") && map.contains_key("url") {
        return Err(bad());
    }
    let parse_short = |v: Option<&Value>| -> Result<Option<ScreenRelayShortText>, ()> {
        match v {
            None => Ok(None),
            Some(v) => v
                .as_str()
                .and_then(ScreenRelayShortText::new)
                .map(Some)
                .ok_or(()),
        }
    };
    let (Ok(filename), Ok(url_includes)) = (
        parse_short(map.get("filenameGlob").or_else(|| map.get("filename"))),
        parse_short(map.get("urlIncludes").or_else(|| map.get("url"))),
    ) else {
        return Err(bad());
    };
    let timeout = match map.get("timeoutMs") {
        None => ScreenTabDownloadWaitMs::new(DOWNLOAD_WAIT_DEFAULT_MS),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .and_then(ScreenTabDownloadWaitMs::new),
    };
    let Some(timeout_ms) = timeout else {
        return Err(bad());
    };
    Ok(ScreenTabRequest::WaitForDownload {
        tab_ref: tab_ref.clone(),
        filename,
        url_includes,
        timeout_ms: Some(timeout_ms),
    })
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn classify_blocked_reason(
    suggested_filename: &str,
    bytes: u64,
    state: &str,
    raw_reason: Option<&str>,
) -> Option<String> {
    if is_blocked_program(suggested_filename)
        || state == "blocked_executable"
        || matches!(
            raw_reason,
            Some("program_blocked" | "dangerous_data_uri" | "blocked_executable")
        )
    {
        return Some("blocked_executable".to_owned());
    }
    if bytes > MAX_DOWNLOAD_BYTES
        || state == "too_large"
        || matches!(raw_reason, Some("too_large" | "data_uri_too_large"))
    {
        return Some("too_large".to_owned());
    }
    raw_reason.filter(|r| !r.is_empty()).map(str::to_owned)
}

/// Normalizes a backend `WaitForDownload` reply into a sanitized non-executable receipt:
/// `{ status, met, path, suggestedFilename, filename, bytes, mimeType, sha256, state, url, blockedReason?, download }`.
pub(super) async fn finalize_wait_for_download_reply(value: Value) -> Value {
    if value.get("met") != Some(&Value::Bool(true)) {
        return if value.is_object() {
            value
        } else {
            json!({ "status": "timeout", "met": false })
        };
    }
    let dl = value.get("download").unwrap_or(&value);
    let raw_name = dl
        .get("suggestedFilename")
        .or_else(|| dl.get("filename"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let suggested_filename = if raw_name.is_empty() {
        String::new()
    } else {
        crate::direct_cdp::download_filename::sanitize_download_filename(raw_name)
    };
    let mut bytes = dl.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    let mime_type = dl
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let raw_state = dl
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let url = dl
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let raw_reason = dl
        .get("blockedReason")
        .or_else(|| dl.get("reason"))
        .and_then(Value::as_str);

    let mut blocked_reason =
        classify_blocked_reason(&suggested_filename, bytes, &raw_state, raw_reason);
    let (state, path, sha256) = if let Some(ref blocked) = blocked_reason {
        let normalized_state = match blocked.as_str() {
            "blocked_executable" => "blocked_executable".to_owned(),
            "too_large" => "too_large".to_owned(),
            _ if raw_state.is_empty() => "cancelled".to_owned(),
            _ => raw_state,
        };
        (normalized_state, String::new(), String::new())
    } else {
        let normalized_state = if raw_state.is_empty() {
            "completed".to_owned()
        } else {
            raw_state
        };
        if normalized_state != "completed" {
            (normalized_state, String::new(), String::new())
        } else {
            let raw_path = dl
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let existing_sha = dl
                .get("sha256")
                .and_then(Value::as_str)
                .filter(|s| is_valid_sha256_hex(s))
                .map(str::to_ascii_lowercase);
            if let Some(sha) = existing_sha {
                (normalized_state, raw_path, sha)
            } else if !raw_path.is_empty() {
                let hash_path = std::path::PathBuf::from(&raw_path);
                match tokio::task::spawn_blocking(move || verify_and_hash_download_file(&hash_path))
                    .await
                {
                    Ok(Ok((disk_bytes, sha))) => {
                        bytes = bytes.max(disk_bytes);
                        (normalized_state, raw_path, sha)
                    }
                    Ok(Err(DownloadVerifyError::TooLarge)) => {
                        blocked_reason = Some("too_large".to_owned());
                        ("too_large".to_owned(), String::new(), String::new())
                    }
                    _ => {
                        blocked_reason = Some("verification_failed".to_owned());
                        ("interrupted".to_owned(), String::new(), String::new())
                    }
                }
            } else {
                (normalized_state, String::new(), String::new())
            }
        }
    };

    let mut receipt = json!({
        "path": path,
        "suggestedFilename": suggested_filename,
        "filename": suggested_filename,
        "bytes": bytes,
        "mimeType": mime_type,
        "sha256": sha256,
        "state": state,
        "url": url,
    });
    if let Some(ref blocked) = blocked_reason {
        receipt["blockedReason"] = json!(blocked);
    }

    let mut out = json!({
        "status": "met",
        "met": true,
        "path": receipt["path"],
        "suggestedFilename": receipt["suggestedFilename"],
        "filename": receipt["filename"],
        "bytes": receipt["bytes"],
        "mimeType": receipt["mimeType"],
        "sha256": receipt["sha256"],
        "state": receipt["state"],
        "url": receipt["url"],
        "download": receipt,
    });
    if let Some(blocked) = blocked_reason {
        out["blockedReason"] = json!(blocked);
    }
    out
}
