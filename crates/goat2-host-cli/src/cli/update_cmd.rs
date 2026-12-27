//! Local `goat2 update` CLI subcommands (`check`, `apply`).
//!
//! Inspects installed/staged versions under `<prefix>/versions` and delegates verified staging
//! and application to `crate::update`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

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
    let url = goat2_host_service::update::validate_release_base_url(raw)
        .map_err(|err| CliOutcome::error("invalid_base_url", err))?;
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

async fn fetch_remote_url(url: &url::Url, timeout: Duration) -> HttpGetResult {
    if !matches!(url.scheme(), "http" | "https") {
        return HttpGetResult::NetworkError("unsupported URL scheme".into());
    }
    let client = match reqwest::Client::builder()
        .timeout(timeout)
        .redirect(goat2_host_service::update::release_source::redirect_policy())
        .user_agent("goat2-cli")
        .build()
    {
        Ok(c) => c,
        Err(err) => return HttpGetResult::NetworkError(format!("http client init failed: {err}")),
    };

    let mut resp = match client
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            if err.is_timeout() {
                return HttpGetResult::NetworkError("request timed out".into());
            }
            return HttpGetResult::NetworkError(format!("request failed: {err}"));
        }
    };

    let status = resp.status().as_u16();
    if let Some(len) = resp.content_length()
        && len > MAX_REMOTE_BODY_BYTES as u64
    {
        return HttpGetResult::NetworkError("remote manifest exceeds size cap".into());
    }

    let mut body = Vec::new();
    while let Some(chunk) = match resp.chunk().await {
        Ok(c) => c,
        Err(err) => return HttpGetResult::NetworkError(format!("read failed: {err}")),
    } {
        if body.len().saturating_add(chunk.len()) > MAX_REMOTE_BODY_BYTES {
            return HttpGetResult::NetworkError("remote manifest exceeds size cap".into());
        }
        body.extend_from_slice(&chunk);
    }

    HttpGetResult::Response { status, body }
}

/// The newest release a release source names, resolved as the fleet updater and `goat2 update` do
/// (goat2_host_service::update::release_source): a host feed's tag, else `latest`, then
/// `manifest.json`, then `latest.json` under the base.
async fn check_remote_release(
    base: &str,
    current_version: &str,
    requested_version: Option<&str>,
) -> Value {
    use goat2_host_service::update::release_source::{self, VersionDocument};
    let source = match url::Url::parse(base) {
        Ok(u) => u,
        Err(_) => {
            return json!({
                "reachable": false,
                "url": base,
                "error": "invalid release base URL",
            });
        }
    };
    let mut last_url = source.to_string();
    let mut last_error = "no release manifest found".to_owned();
    for (target_url, document) in release_source::version_sources(&source) {
        last_url = target_url.to_string();
        match fetch_remote_url(&target_url, REMOTE_CHECK_TIMEOUT).await {
            HttpGetResult::Response { status: 200, body } => {
                let manifest = match document {
                    VersionDocument::Named("latest") => None,
                    _ => match serde_json::from_slice::<Value>(&body) {
                        Ok(manifest) => Some(manifest),
                        Err(_) => {
                            return json!({
                                "reachable": false,
                                "url": last_url,
                                "error": "remote manifest is not valid JSON",
                            });
                        }
                    },
                };
                let latest = release_source::version_from(document, &body);
                match document {
                    // A `latest` that names no version: try the manifests.
                    VersionDocument::Named("latest") if latest.is_none() => {
                        last_error = format!("no release version at {last_url}");
                        continue;
                    }
                    VersionDocument::HostFeed if latest.is_none() => {
                        return json!({
                            "reachable": false,
                            "url": last_url,
                            "error": "release feed names no valid tag",
                        });
                    }
                    _ => {}
                }
                let update_available = latest.as_deref().map(|v| {
                    v != current_version
                        && release_source::check_update_target(
                            v,
                            current_version,
                            Default::default(),
                        )
                        .is_ok()
                });
                let requested_available = requested_version.map(|req| {
                    latest.as_deref() == Some(req)
                        || manifest
                            .as_ref()
                            .and_then(|m| m.get("versions"))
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

    // --base-url, else GOAT2_RELEASE_BASE_URL, else this build's channel default.
    let resolved_base = goat2_host_service::update::release_source::release_base_here(base_url);
    let validated_base = match resolved_base {
        Some(ref raw) => match validate_base_url(raw) {
            Ok(url) => Some(url),
            Err(err) => return err,
        },
        None => None,
    };

    let current_version = goat2_host_kit::build_info::version();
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
    // GOAT2_RELEASE_MLDSA65_POLICY applies here as it does to `goat2-host update`: an opt-in
    // require must never fall back to the build's prefer default, and a malformed value stops here.
    let mldsa65_policy = match crate::update::pq::policy_from_env() {
        Ok(policy) => policy,
        Err(err) => return CliOutcome::error("invalid_mldsa65_policy", err),
    };
    execute_apply_with_policy(
        data_dir,
        archive,
        sha256,
        base_url,
        version,
        prefix_arg,
        stage_only,
        yes,
        mldsa65_policy,
    )
    .await
}

/// [execute_apply] with the ML-DSA-65 policy already read from the environment.
#[allow(clippy::too_many_arguments)] // reason: execute_apply's arguments plus the policy it read, split so tests pass it
async fn execute_apply_with_policy(
    data_dir: &Path,
    archive: Option<&Path>,
    sha256: Option<&str>,
    base_url: Option<&str>,
    version: Option<&str>,
    prefix_arg: Option<&Path>,
    stage_only: bool,
    yes: bool,
    mldsa65_policy: Option<crate::update::pq::Policy>,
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
        // --base-url, else GOAT2_RELEASE_BASE_URL, else this build's channel default.
        goat2_host_service::update::release_source::release_base_here(base_url)
    };

    if archive.is_none() && resolved_base.is_none() {
        return CliOutcome::error(
            "missing_update_source",
            "provide --archive <path> or --base-url <url> (or set GOAT2_RELEASE_BASE_URL): this build has no default release source",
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
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy,
        base_url: validated_base,
        version: target_version,
        prefix: prefix.clone(),
        data_dir: abs_data_dir,
        yes,
        stage_only,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: crate::update::delta_disabled_by_env(),
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn update_rejects_remote_http_base() {
        assert!(validate_base_url("http://example.invalid/releases").is_err());
        assert!(validate_base_url("http://127.0.0.1:8080/releases").is_ok());
        assert!(validate_base_url("https://example.invalid/releases").is_ok());
    }

    #[tokio::test]
    async fn update_check_does_not_offer_older_or_same_release() {
        for (latest, available) in [
            ("goat2-v1.1.0", false),
            ("goat2-v1.2.0", false),
            ("goat2-v1.3.0", true),
        ] {
            let (addr, server) = spawn_http_stub(vec![("/latest", "200 OK", latest)]).await;
            let result =
                check_remote_release(&format!("http://{addr}/"), "goat2-v1.2.0", None).await;
            server.await.unwrap();
            assert_eq!(result["updateAvailable"], available, "{latest}");
        }
    }

    fn make_test_archive(dir: &Path, version: &str) -> (PathBuf, String) {
        let source = dir.join("archive-src");
        fs::create_dir_all(&source).unwrap();
        goat2_host_service::update::write_test_server_pieces(&source).unwrap();
        let script = format!("#!/bin/sh\necho '{{\"version\":\"{version}\"}}'\n");
        fs::write(source.join("goat2-host"), script).unwrap();

        let archive = dir.join(format!("goat2-host-{version}.tar.gz"));
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let status = std::process::Command::new("tar")
            .no_console_window()
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg(".")
            .status()
            .unwrap();
        assert!(status.success());

        let bytes = fs::read(&archive).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        (archive, sha)
    }

    /// Run the named test again in its own process with a release trusted by a new Ed25519 key:
    /// SHA256SUMS lists the archive and only Ed25519 signs it. The child gets the scratch folder.
    fn with_ed25519_signed_release(name: &str, version: &str) -> Option<PathBuf> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        use ring::signature::KeyPair as _;
        const MARK: &str = "GOAT2_TEST_SIGNED_RELEASE_DIR";
        if let Some(dir) = std::env::var_os(MARK) {
            return Some(PathBuf::from(dir));
        }
        let dir = tempfile::tempdir().unwrap();
        let (archive, sha) = make_test_archive(dir.path(), version);
        let archive_name = archive.file_name().unwrap().to_str().unwrap();
        let sums = format!("{sha}  {archive_name}\n");
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let key = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let public_key = dir.path().join("release.pub");
        fs::write(&public_key, key.public_key().as_ref()).unwrap();
        fs::write(dir.path().join("SHA256SUMS"), &sums).unwrap();
        let signature = key.sign(sums.as_bytes());
        fs::write(dir.path().join("SHA256SUMS.sig"), signature.as_ref()).unwrap();
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        goat2_engine_api::process::scrub_host_runtime_env(&mut again);
        let output = again
            .no_console_window()
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(MARK, dir.path())
            .env("GOAT2_RELEASE_PUBLIC_KEY_PATH", &public_key)
            .env_remove("GOAT2_RELEASE_PUBLIC_KEY")
            .env_remove(crate::update::pq::PUBLIC_KEY_PATH_ENV)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{text}\n{errors}");
        assert!(text.contains("1 passed"), "{text}");
        None
    }

    /// R4-UPDATE-MLDSA review: `goat2 update apply` gives the policy it read to the update. On a
    /// release that only Ed25519 signs, require refuses for the missing ML-DSA-65 signature and
    /// stages nothing; the default prefer stages that same release.
    #[tokio::test]
    async fn update_apply_carries_the_ml_dsa_policy_into_the_update() {
        use crate::update::pq::Policy;
        let Some(dir) = with_ed25519_signed_release(
            "cli::update_cmd::tests::update_apply_carries_the_ml_dsa_policy_into_the_update",
            "2.4.1",
        ) else {
            return;
        };
        let data_dir = dir.join("data");
        let prefix = dir.join("prefix");
        fs::create_dir_all(&data_dir).unwrap();
        let archive = dir.join("goat2-host-2.4.1.tar.gz");
        let apply = |policy: Option<Policy>| {
            execute_apply_with_policy(
                &data_dir,
                Some(&archive),
                None,
                None,
                None,
                Some(&prefix),
                true,
                false,
                policy,
            )
        };
        let staged = prefix.join("versions/2.4.1/goat2-host");
        match apply(Some(Policy::Require)).await {
            CliOutcome::Error { code, message, .. } => {
                assert_eq!(code, "update_failed", "{message}");
                assert!(
                    message.contains("requires the ML-DSA-65 release signature"),
                    "{message}"
                );
            }
            other => panic!("expected update_failed, got {other:?}"),
        }
        assert!(!staged.exists());
        let preferred = apply(None).await;
        assert!(matches!(preferred, CliOutcome::Applied(_)), "{preferred:?}");
        assert!(staged.exists());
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

        // 2. Signed releases are required on this tip: an unsigned local archive with --stage-only
        // fails closed (no trusted public key / signature) and stages nothing.
        let stage_cmd = CliCommand::UpdateApply {
            archive: Some(archive.clone()),
            sha256: Some(sha),
            base_url: None,
            version: None,
            prefix: Some(prefix.clone()),
            stage_only: true,
            yes: false,
        };
        let unsigned = execute(&data_dir, &stage_cmd).await;
        assert!(
            matches!(unsigned, CliOutcome::Error { ref code, .. } if code == "update_failed"),
            "{unsigned:?}"
        );
        assert!(!prefix.join("versions/2.4.0/goat2-host").exists());

        // 3. update check sees no staged version under <prefix>/versions.
        let check_cmd = CliCommand::UpdateCheck {
            version: Some("2.4.0".into()),
            base_url: None,
            prefix: Some(prefix.clone()),
        };
        let CliOutcome::Applied(checked) = execute(&data_dir, &check_cmd).await else {
            panic!("expected update check to succeed");
        };
        assert_eq!(checked["requestedStaged"], false);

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
                if code == "update_failed"
                    && (message.contains("checksum mismatch")
                        || message.contains("trusted release public key is required"))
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

        // 1. `latest` is tried first (404 here), then manifest.json returns 200 OK with version and
        //    versions list.
        let (addr1, srv1) = spawn_http_stub(vec![
            ("/releases/latest", "404 Not Found", ""),
            (
                "/releases/manifest.json",
                "200 OK",
                r#"{"version":"3.1.0","versions":["3.0.0","3.1.0"]}"#,
            ),
        ])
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

        // 2. latest and manifest.json return 404 -> falls back to latest.json.
        let (addr2, srv2) = spawn_http_stub(vec![
            ("/latest", "404 Not Found", ""),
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

    /// `goat2 update check` resolves a release as the fleet updater and `goat2 update` do
    /// (goat2_host_service::update::release_source): a stable base's `latest` names the tag, also
    /// behind GitHub's redirect, and a nightly host feed names it as its `tag`.
    #[tokio::test]
    async fn update_check_reads_latest_behind_a_redirect_and_the_nightly_host_feed() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let prefix = dir.path().join("prefix");
        fs::create_dir_all(&data_dir).unwrap();

        let (addr, srv) = spawn_http_stub(vec![
            (
                "/releases/latest/download/latest",
                // GitHub redirects to a signed asset URL with a query string.
                "302 Found\r\nLocation: /releases/download/goat2-v0.3.0/latest?X-Amz-Signature=abc",
                "",
            ),
            (
                "/releases/download/goat2-v0.3.0/latest",
                "200 OK",
                "goat2-v0.3.0\n",
            ),
        ])
        .await;
        let stable = CliCommand::UpdateCheck {
            version: None,
            base_url: Some(format!("http://{addr}/releases/latest/download/")),
            prefix: Some(prefix.clone()),
        };
        let CliOutcome::Applied(out) = execute(&data_dir, &stable).await else {
            panic!("expected Applied for the stable check");
        };
        srv.await.unwrap();
        assert_eq!(out["remote"]["reachable"], true, "{out}");
        assert_eq!(out["remote"]["latestVersion"], "goat2-v0.3.0");
        assert_eq!(out["remote"]["updateAvailable"], true);

        let tag = "goat2-v0.3.0-nightly.20261204.1";
        let feed: &'static str = Box::leak(
            serde_json::json!({
                "schemaVersion": 1,
                "tag": tag,
                "version": "0.3.0-nightly.20261204.1",
                "channel": "nightly",
                "commit": "0".repeat(40),
                "shortSha": "0".repeat(12),
                "sha256sumsUrl": format!("https://github.com/goat-si/goat2-releases/releases/download/{tag}/SHA256SUMS"),
                "archives": {},
            })
            .to_string()
            .into_boxed_str(),
        );
        let (addr, srv) =
            spawn_http_stub(vec![("/main/feeds/host-nightly.json", "200 OK", feed)]).await;
        let nightly = CliCommand::UpdateCheck {
            version: Some(tag.into()),
            base_url: Some(format!("http://{addr}/main/feeds/host-nightly.json")),
            prefix: Some(prefix),
        };
        let CliOutcome::Applied(out) = execute(&data_dir, &nightly).await else {
            panic!("expected Applied for the nightly feed check");
        };
        srv.await.unwrap();
        assert_eq!(out["remote"]["reachable"], true, "{out}");
        assert_eq!(out["remote"]["latestVersion"], tag);
        assert_eq!(out["remote"]["requestedAvailable"], true);
    }
}
