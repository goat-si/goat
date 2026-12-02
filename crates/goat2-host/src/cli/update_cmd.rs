//! Local `goat2 update` CLI subcommands (`check`, `apply`).
//!
//! Inspects installed/staged versions under `<prefix>/versions` and delegates verified staging
//! and application to `crate::update`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::CliOutcome;
use super::args::CliCommand;

const REMOTE_CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REMOTE_BODY_BYTES: usize = 64 * 1024;

/// Executes a `goat2 update` subcommand locally without requiring a running host WebSocket.
pub async fn execute(data_dir: &Path, command: &CliCommand) -> CliOutcome {
    match command {
        CliCommand::UpdateCheck {
            version,
            base_url,
            prefix,
        } => execute_check(version.as_deref(), base_url.as_deref(), prefix.as_deref()).await,
        CliCommand::UpdateApply {
            archive,
            sha256,
            base_url,
            version,
            prefix,
            stage_only,
            yes,
        } => {
            execute_apply(
                data_dir,
                archive.as_deref(),
                sha256.as_deref(),
                base_url.as_deref(),
                version.as_deref(),
                prefix.as_deref(),
                *stage_only,
                *yes,
            )
            .await
        }
        _ => CliOutcome::error("invalid_command", "not an update command"),
    }
}

fn default_prefix() -> Result<PathBuf, CliOutcome> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("goat2-host"))
            .ok_or_else(|| {
                CliOutcome::error("missing_prefix", "no LOCALAPPDATA for the default prefix")
            })
    }
    #[cfg(not(windows))]
    {
        crate::config::home_dir()
            .map(|h| h.join(".local/share/goat2-host"))
            .ok_or_else(|| CliOutcome::error("missing_prefix", "no HOME for the default prefix"))
    }
}

fn resolve_prefix(explicit: Option<&Path>) -> Result<PathBuf, CliOutcome> {
    let raw = match explicit {
        Some(p) => p.to_path_buf(),
        None => default_prefix()?,
    };
    std::path::absolute(&raw)
        .map_err(|err| CliOutcome::error("invalid_prefix", format!("invalid --prefix: {err}")))
}

fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version != "."
        && version != ".."
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn validate_base_url(raw: &str) -> Result<String, CliOutcome> {
    let url = url::Url::parse(raw)
        .map_err(|_| CliOutcome::error("invalid_base_url", "invalid release base URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(CliOutcome::error(
            "invalid_base_url",
            "release base URL must be http/https without credentials, query, or fragment",
        ));
    }
    Ok(url.to_string())
}

fn list_staged_versions(prefix: &Path) -> Vec<String> {
    let versions_dir = prefix.join("versions");
    let Ok(entries) = fs::read_dir(&versions_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') || !valid_version(name_str) {
            continue;
        }
        let path = entry.path();
        let binary_name = if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        };
        if path.is_dir() && path.join(binary_name).is_file() {
            found.push(name_str.to_owned());
        }
    }
    found.sort();
    found
}

enum HttpGetResult {
    Response { status: u16, body: Vec<u8> },
    NetworkError(String),
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Err("truncated chunked HTTP response".into());
        };
        let size_line = std::str::from_utf8(&raw[pos..pos + rel_end])
            .map_err(|_| "invalid chunked size header".to_owned())?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_size =
            usize::from_str_radix(size_hex, 16).map_err(|_| "malformed chunked size".to_owned())?;
        pos += rel_end + 2;
        if chunk_size == 0 {
            break;
        }
        if pos + chunk_size + 2 > raw.len() {
            return Err("truncated chunked HTTP payload".into());
        }
        if out.len().saturating_add(chunk_size) > MAX_REMOTE_BODY_BYTES {
            return Err("remote manifest exceeds size cap".into());
        }
        out.extend_from_slice(&raw[pos..pos + chunk_size]);
        pos += chunk_size + 2;
    }
    Ok(out)
}

async fn http_get_plain(url: &url::Url, timeout: Duration) -> HttpGetResult {
    let Some(host) = url.host_str() else {
        return HttpGetResult::NetworkError("URL missing host".into());
    };
    let port = url.port_or_known_default().unwrap_or(80);
    let connect_addr = format!("{host}:{port}");
    let host_header = if url.port().is_some() {
        format!("{host}:{port}")
    } else {
        host.to_owned()
    };
    let path = if url.path().is_empty() {
        "/"
    } else {
        url.path()
    };

    let work = async {
        let mut stream = tokio::net::TcpStream::connect(&connect_addr)
            .await
            .map_err(|err| format!("connect failed: {err}"))?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: goat2-cli\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|err| format!("write failed: {err}"))?;
        let _ = stream.shutdown().await;

        let mut raw = Vec::new();
        let mut limited = stream.take((MAX_REMOTE_BODY_BYTES + 8192) as u64);
        limited
            .read_to_end(&mut raw)
            .await
            .map_err(|err| format!("read failed: {err}"))?;

        let Some(header_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            return Err("malformed HTTP response (missing headers)".into());
        };
        let header_str = std::str::from_utf8(&raw[..header_end])
            .map_err(|_| "non-UTF-8 HTTP response headers".to_owned())?;
        let mut lines = header_str.split("\r\n");
        let status_line = lines.next().ok_or("empty HTTP response")?;
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or("invalid HTTP status line")?;

        let mut is_chunked = false;
        for line in lines {
            if let Some((name, val)) = line.split_once(':')
                && name.trim().eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }

        let body_slice = &raw[header_end + 4..];
        let body = if is_chunked {
            decode_chunked_body(body_slice)?
        } else {
            if body_slice.len() > MAX_REMOTE_BODY_BYTES {
                return Err("remote manifest exceeds size cap".into());
            }
            body_slice.to_vec()
        };

        Ok((status, body))
    };

    match tokio::time::timeout(timeout, work).await {
        Ok(Ok((status, body))) => HttpGetResult::Response { status, body },
        Ok(Err(err)) => HttpGetResult::NetworkError(err),
        Err(_) => HttpGetResult::NetworkError("request timed out".into()),
    }
}

async fn http_get_https(url: &url::Url, timeout: Duration) -> HttpGetResult {
    let max_time = timeout.as_secs().max(1).to_string();
    let max_size = MAX_REMOTE_BODY_BYTES.to_string();
    let mut cmd = tokio::process::Command::new("curl");
    cmd.args([
        "-sS",
        "-L",
        "--max-time",
        &max_time,
        "--max-filesize",
        &max_size,
        "-w",
        "\n%{http_code}",
        "--",
        url.as_str(),
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);

    let output = match tokio::time::timeout(timeout + Duration::from_secs(1), cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => {
            return HttpGetResult::NetworkError(format!("https fetch unavailable: {err}"));
        }
        Err(_) => return HttpGetResult::NetworkError("request timed out".into()),
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if stderr.is_empty() {
            "https fetch failed".to_owned()
        } else {
            stderr
        };
        return HttpGetResult::NetworkError(detail);
    }

    let stdout = output.stdout;
    let Some(split_idx) = stdout.iter().rposition(|&b| b == b'\n') else {
        return HttpGetResult::NetworkError("missing HTTP status from curl".into());
    };
    let status_str = std::str::from_utf8(&stdout[split_idx + 1..])
        .unwrap_or("")
        .trim();
    let Ok(status) = status_str.parse::<u16>() else {
        return HttpGetResult::NetworkError("invalid HTTP status from curl".into());
    };
    let body = stdout[..split_idx].to_vec();
    if body.len() > MAX_REMOTE_BODY_BYTES {
        return HttpGetResult::NetworkError("remote manifest exceeds size cap".into());
    }
    HttpGetResult::Response { status, body }
}

async fn fetch_remote_url(url: &url::Url, timeout: Duration) -> HttpGetResult {
    match url.scheme() {
        "http" => http_get_plain(url, timeout).await,
        "https" => http_get_https(url, timeout).await,
        _ => HttpGetResult::NetworkError("unsupported URL scheme".into()),
    }
}

fn extract_manifest_version(manifest: &Value) -> Option<String> {
    for key in ["version", "latestVersion", "latest", "tag"] {
        if let Some(raw) = manifest.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if valid_version(trimmed) {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

async fn check_remote_release(
    base: &str,
    current_version: &str,
    requested_version: Option<&str>,
) -> Value {
    let mut base_url = match url::Url::parse(base) {
        Ok(u) => u,
        Err(_) => {
            return json!({
                "reachable": false,
                "url": base,
                "error": "invalid release base URL",
            });
        }
    };
    if !base_url.path().ends_with('/') {
        let with_slash = format!("{}/", base_url.path());
        base_url.set_path(&with_slash);
    }

    let candidates = ["manifest.json", "latest.json"];
    let mut last_url = base_url.to_string();
    let mut last_error = "no release manifest found".to_owned();

    for file in candidates {
        let Ok(target_url) = base_url.join(file) else {
            continue;
        };
        last_url = target_url.to_string();
        match fetch_remote_url(&target_url, REMOTE_CHECK_TIMEOUT).await {
            HttpGetResult::Response { status: 200, body } => {
                let Ok(manifest) = serde_json::from_slice::<Value>(&body) else {
                    return json!({
                        "reachable": false,
                        "url": last_url,
                        "error": "remote manifest is not valid JSON",
                    });
                };
                let latest = extract_manifest_version(&manifest);
                let update_available = latest.as_deref().map(|v| v != current_version);
                let requested_available = requested_version.map(|req| {
                    if latest.as_deref() == Some(req) {
                        return true;
                    }
                    manifest
                        .get("versions")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(req)))
                });
                return json!({
                    "reachable": true,
                    "url": last_url,
                    "latestVersion": latest,
                    "updateAvailable": update_available,
                    "requestedAvailable": requested_available,
                });
            }
            HttpGetResult::Response { status: 404, .. } => {
                last_error = format!("HTTP 404 at {last_url}");
                continue;
            }
            HttpGetResult::Response { status, .. } => {
                return json!({
                    "reachable": false,
                    "url": last_url,
                    "error": format!("remote server returned HTTP {status}"),
                });
            }
            HttpGetResult::NetworkError(err) => {
                return json!({
                    "reachable": false,
                    "url": last_url,
                    "error": err,
                });
            }
        }
    }

    json!({
        "reachable": false,
        "url": last_url,
        "error": last_error,
    })
}

async fn execute_check(
    requested_version: Option<&str>,
    base_url: Option<&str>,
    prefix_arg: Option<&Path>,
) -> CliOutcome {
    let prefix = match resolve_prefix(prefix_arg) {
        Ok(p) => p,
        Err(err) => return err,
    };

    if let Some(ver) = requested_version
        && !valid_version(ver)
    {
        return CliOutcome::error("invalid_version", format!("invalid version: {ver}"));
    }

    let resolved_base = base_url.map(str::to_owned).or_else(|| {
        std::env::var("GOAT2_RELEASE_BASE_URL")
            .ok()
            .filter(|s| !s.is_empty())
    });
    let validated_base = match resolved_base {
        Some(ref raw) => match validate_base_url(raw) {
            Ok(url) => Some(url),
            Err(err) => return err,
        },
        None => None,
    };

    let current_version = crate::server::version();
    let staged_versions = list_staged_versions(&prefix);
    let requested_staged = requested_version.map(|v| staged_versions.iter().any(|s| s == v));
    let remote = match validated_base.as_deref() {
        Some(base) => Some(check_remote_release(base, &current_version, requested_version).await),
        None => None,
    };

    CliOutcome::Applied(json!({
        "action": "check",
        "currentVersion": current_version,
        "packageVersion": env!("CARGO_PKG_VERSION"),
        "prefix": prefix.to_string_lossy(),
        "versionsDir": prefix.join("versions").to_string_lossy(),
        "stagedVersions": staged_versions,
        "requestedVersion": requested_version,
        "requestedStaged": requested_staged,
        "baseUrl": validated_base,
        "remote": remote,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn execute_apply(
    data_dir: &Path,
    archive: Option<&Path>,
    sha256: Option<&str>,
    base_url: Option<&str>,
    version: Option<&str>,
    prefix_arg: Option<&Path>,
    stage_only: bool,
    yes: bool,
) -> CliOutcome {
    if stage_only && yes {
        return CliOutcome::error(
            "invalid_arguments",
            "cannot combine --stage-only with --yes",
        );
    }
    if archive.is_some() && base_url.is_some() {
        return CliOutcome::error(
            "invalid_arguments",
            "choose either --archive or --base-url, not both",
        );
    }

    let resolved_base = if archive.is_some() {
        None
    } else {
        base_url.map(str::to_owned).or_else(|| {
            std::env::var("GOAT2_RELEASE_BASE_URL")
                .ok()
                .filter(|s| !s.is_empty())
        })
    };

    if archive.is_none() && resolved_base.is_none() {
        return CliOutcome::error(
            "missing_update_source",
            "provide --archive <path> or --base-url <url> (or set GOAT2_RELEASE_BASE_URL)",
        );
    }

    let validated_base = match resolved_base {
        Some(ref raw) => match validate_base_url(raw) {
            Ok(url) => Some(url),
            Err(err) => return err,
        },
        None => None,
    };

    let target_version = version.unwrap_or("latest").to_owned();
    if !valid_version(&target_version) {
        return CliOutcome::error(
            "invalid_version",
            format!("invalid version: {target_version}"),
        );
    }

    if let Some(hex) = sha256
        && (hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return CliOutcome::error("invalid_sha256", "--sha256 must be 64 hex characters");
    }

    let prefix = match resolve_prefix(prefix_arg) {
        Ok(p) => p,
        Err(err) => return err,
    };
    let abs_data_dir = match std::path::absolute(data_dir) {
        Ok(d) => d,
        Err(err) => {
            return CliOutcome::error("invalid_data_dir", format!("invalid data directory: {err}"));
        }
    };

    // Applying a live update (switching launchers / restarting running services) requires explicit
    // approval via `--yes` (or `--stage-only` for non-disruptive staging).
    if !stage_only && !yes {
        return CliOutcome::NeedsApproval {
            handoff_id: None,
            message: "Applying an update switches launchers and may restart a running goat2-host service. Re-run with --yes to apply, or --stage-only to verify and stage without switching.".into(),
            details: Some(json!({
                "action": "apply",
                "prefix": prefix.to_string_lossy(),
                "version": target_version,
                "archive": archive.map(|p| p.to_string_lossy().into_owned()),
                "baseUrl": validated_base,
            })),
        };
    }

    let opts = crate::update::Options {
        archive: archive.map(Path::to_path_buf),
        sha256: sha256.map(str::to_owned),
        // Signed-release verification (tip): the trusted key resolves from GOAT2_RELEASE_PUBLIC_KEY[_PATH]
        // and the update fails closed without it.
        signature: None,
        public_key: None,
        base_url: validated_base,
        version: target_version,
        prefix: prefix.clone(),
        data_dir: abs_data_dir,
        yes,
        stage_only,
    };

    // Run `crate::update` on a clean OS thread outside the Tokio runtime context because
    // `ProcessRunner` builds its own current-thread runtime for `tar`/`curl`.
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let res = if opts.stage_only {
            crate::update::stage_and_publish(&opts).map(|staged| {
                json!({
                    "action": "apply",
                    "stageOnly": true,
                    "version": staged.version,
                    "target": staged.target.to_string_lossy(),
                    "message": format!(
                        "Staged {} at {}; launchers and service unchanged.",
                        staged.version,
                        staged.target.display()
                    ),
                })
            })
        } else {
            crate::update::run(&opts).map(|message| {
                json!({
                    "action": "apply",
                    "stageOnly": false,
                    "prefix": opts.prefix.to_string_lossy(),
                    "message": message,
                })
            })
        };
        let _ = tx.send(res);
    });

    match rx.await {
        Ok(Ok(payload)) => CliOutcome::Applied(payload),
        Ok(Err(err)) => CliOutcome::error("update_failed", err),
        Err(_) => CliOutcome::error("update_failed", "update worker terminated unexpectedly"),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn make_test_archive(dir: &Path, version: &str) -> (PathBuf, String) {
        let source = dir.join("archive-src");
        fs::create_dir_all(&source).unwrap();
        let script = format!("#!/bin/sh\necho '{{\"version\":\"{version}\"}}'\n");
        fs::write(source.join("goat2-host"), script).unwrap();

        let archive = dir.join(format!("goat2-host-{version}.tar.gz"));
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("goat2-host")
            .status()
            .unwrap();
        assert!(status.success());

        let bytes = fs::read(&archive).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        (archive, sha)
    }

    #[tokio::test]
    async fn update_apply_requires_approval_without_yes_and_stages_with_stage_only() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let prefix = dir.path().join("prefix");
        fs::create_dir_all(&data_dir).unwrap();
        let (archive, sha) = make_test_archive(dir.path(), "2.4.0");

        // 1. Apply without --yes or --stage-only returns NeedsApproval (exit code 2).
        let needs_cmd = CliCommand::UpdateApply {
            archive: Some(archive.clone()),
            sha256: Some(sha.clone()),
            base_url: None,
            version: None,
            prefix: Some(prefix.clone()),
            stage_only: false,
            yes: false,
        };
        let outcome = execute(&data_dir, &needs_cmd).await;
        assert!(matches!(outcome, CliOutcome::NeedsApproval { .. }));
        assert_eq!(outcome.exit_code(), super::super::EXIT_NEEDS_APPROVAL);

        // 2. Apply with --stage-only verifies SHA-256 and stages under <prefix>/versions/2.4.0.
        let stage_cmd = CliCommand::UpdateApply {
            archive: Some(archive.clone()),
            sha256: Some(sha),
            base_url: None,
            version: None,
            prefix: Some(prefix.clone()),
            stage_only: true,
            yes: false,
        };
        let CliOutcome::Applied(staged) = execute(&data_dir, &stage_cmd).await else {
            panic!("expected staged update to succeed");
        };
        assert_eq!(staged["version"], "2.4.0");
        assert_eq!(staged["stageOnly"], true);
        assert!(prefix.join("versions/2.4.0/goat2-host").is_file());

        // 3. `update check` sees the newly staged version under <prefix>/versions.
        let check_cmd = CliCommand::UpdateCheck {
            version: Some("2.4.0".into()),
            base_url: None,
            prefix: Some(prefix.clone()),
        };
        let CliOutcome::Applied(checked) = execute(&data_dir, &check_cmd).await else {
            panic!("expected update check to succeed");
        };
        assert_eq!(checked["requestedStaged"], true);
        let staged_list = checked["stagedVersions"].as_array().unwrap();
        assert_eq!(staged_list.len(), 1);
        assert_eq!(staged_list[0], "2.4.0");

        // 4. Bad checksum fails cleanly with update_failed.
        let bad_cmd = CliCommand::UpdateApply {
            archive: Some(archive),
            sha256: Some("0".repeat(64)),
            base_url: None,
            version: None,
            prefix: Some(dir.path().join("bad-prefix")),
            stage_only: true,
            yes: false,
        };
        let bad_out = execute(&data_dir, &bad_cmd).await;
        assert!(matches!(
            bad_out,
            CliOutcome::Error { ref code, ref message }
                if code == "update_failed" && message.contains("checksum mismatch")
        ));
    }

    async fn spawn_http_stub(
        responses: Vec<(&'static str, &'static str, &'static str)>,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            for (expected_path, status_line, body) in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut req_buf = vec![0u8; 2048];
                let n = stream.read(&mut req_buf).await.unwrap();
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                assert!(
                    first_line.contains(expected_path),
                    "expected request path {expected_path}, got {first_line:?}"
                );
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).await.unwrap();
                let _ = stream.shutdown().await;
            }
        });
        (addr, handle)
    }

    #[tokio::test]
    async fn update_check_queries_remote_manifest_and_falls_back_to_latest_json() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let prefix = dir.path().join("prefix");
        fs::create_dir_all(&data_dir).unwrap();

        // 1. manifest.json returns 200 OK with version and versions list.
        let (addr1, srv1) = spawn_http_stub(vec![(
            "/releases/manifest.json",
            "200 OK",
            r#"{"version":"3.1.0","versions":["3.0.0","3.1.0"]}"#,
        )])
        .await;
        let cmd1 = CliCommand::UpdateCheck {
            version: Some("3.0.0".into()),
            base_url: Some(format!("http://{addr1}/releases")),
            prefix: Some(prefix.clone()),
        };
        let CliOutcome::Applied(out1) = execute(&data_dir, &cmd1).await else {
            panic!("expected Applied for manifest.json check");
        };
        srv1.await.unwrap();
        assert_eq!(out1["remote"]["reachable"], true);
        assert_eq!(out1["remote"]["latestVersion"], "3.1.0");
        assert_eq!(out1["remote"]["updateAvailable"], true);
        assert_eq!(out1["remote"]["requestedAvailable"], true);

        // 2. manifest.json returns 404 -> falls back to latest.json.
        let (addr2, srv2) = spawn_http_stub(vec![
            (
                "/manifest.json",
                "404 Not Found",
                r#"{"error":"not found"}"#,
            ),
            ("/latest.json", "200 OK", r#"{"latestVersion":"3.2.0"}"#),
        ])
        .await;
        let cmd2 = CliCommand::UpdateCheck {
            version: None,
            base_url: Some(format!("http://{addr2}")),
            prefix: Some(prefix.clone()),
        };
        let CliOutcome::Applied(out2) = execute(&data_dir, &cmd2).await else {
            panic!("expected Applied for latest.json fallback");
        };
        srv2.await.unwrap();
        assert_eq!(out2["remote"]["reachable"], true);
        assert_eq!(out2["remote"]["latestVersion"], "3.2.0");
        assert!(
            out2["remote"]["url"]
                .as_str()
                .unwrap()
                .ends_with("/latest.json")
        );

        // 3. Unreachable server reports network error gracefully without breaking local output.
        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);
        let cmd3 = CliCommand::UpdateCheck {
            version: None,
            base_url: Some(format!("http://{dead_addr}")),
            prefix: Some(prefix.clone()),
        };
        let CliOutcome::Applied(out3) = execute(&data_dir, &cmd3).await else {
            panic!("expected Applied with graceful remote error");
        };
        assert_eq!(out3["remote"]["reachable"], false);
        assert!(
            out3["remote"]["error"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(out3["stagedVersions"].is_array());

        // 4. Offline check without --base-url leaves remote null.
        let cmd4 = CliCommand::UpdateCheck {
            version: None,
            base_url: None,
            prefix: Some(prefix),
        };
        let CliOutcome::Applied(out4) = execute(&data_dir, &cmd4).await else {
            panic!("expected Applied for offline check");
        };
        assert!(out4["remote"].is_null());
    }
}
