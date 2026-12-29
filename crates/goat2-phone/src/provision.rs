//! Atomic, SHA-256-verified cross-OS `agent-iphone` sidecar provisioning.
//!
//! Deterministic resolution order ([`provision_sidecar`]):
//! 1. Bundled `agent-iphone(.exe)` beside `host_exe` (regular non-symlink file, verified
//!    `--version` matching [`crate::pin::SIDECAR_VERSION`]).
//! 2. Verified SHA-256 cache `<data_dir>/tools/agent-iphone/<version>/<platform>/`
//!    (`.verified-manifest.json` matching the pinned SHA-256 and current file SHA-256).
//! 3. Opt-in atomic HTTPS auto-install (`GOAT2_PHONE_AUTO_INSTALL=1`, strictly HTTPS,
//!    bounded size & timeout, SHA-256 verified BEFORE extraction, rejecting `..`, symlinks,
//!    hardlinks, and zip bombs, atomic rename under exclusive lock). Fails closed when the
//!    pinned `sha256` is `None` (unreleased) or auto-install is off.
//! 4. Unpackaged dev override (`GOAT2_PHONE_BIN` / `AGENT_IPHONE_BIN`) ONLY when
//!    `!is_packaged_host(host_exe)` (never on packaged hosts — fail-closed).

mod archive;
mod cache;
mod types;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use goat2_engine_api::process::scrub_host_runtime_env;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::sidecar_failure::{self, SidecarFailure, SidecarFailureKind};

pub use archive::{safe_extract_archive, validate_archive_entry_path, validate_zip_archive};
#[cfg(test)]
pub(crate) use cache::sha256_file_sync;
#[cfg(test)]
pub(crate) use types::parse_auto_install_override;
pub use types::{
    ANDROID_DEX_ENV, ANDROID_DEX_FILE, AUTO_INSTALL_ENV, DEV_BIN_ENV, DOWNLOAD_TIMEOUT,
    LEGACY_DEV_BIN_ENV, MAX_ARCHIVE_BYTES, MAX_EXTRACTED_BYTES, ProvisionError, ProvisionOps,
    ProvisionRequest, ProvisionSource, ProvisionedSidecar, TOOL_TIMEOUT, TargetPlatform,
    VERIFIED_MANIFEST_FILE, auto_install_enabled_from_env, auto_install_override_from_env,
    cache_dir_for, dev_bin_override_from_env, dev_dex_override_from_env, is_packaged_host,
    validate_https_url,
};

use cache::{
    auto_install_pinned, create_private_file, hex_lower, is_regular_non_symlink_file,
    resolve_companion_dex, verify_cached_sidecar,
};
use types::{expected_version_line, version_matches};

/// Production provisioning operations backed by system `curl` over HTTPS and `<exe> --version`.
pub struct SystemProvisionOps;

fn curl_program() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/usr/bin/curl")
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let sys = PathBuf::from(root).join("System32").join("curl.exe");
            if sys.is_file() {
                return sys;
            }
        }
        PathBuf::from("curl.exe")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        for candidate in ["/usr/bin/curl", "/bin/curl"] {
            let p = Path::new(candidate);
            if p.is_file() {
                return p.to_path_buf();
            }
        }
        PathBuf::from("curl")
    }
}

#[async_trait]
impl ProvisionOps for SystemProvisionOps {
    async fn download_to_file(
        &self,
        url: &str,
        dest_file: &Path,
        max_bytes: u64,
        timeout: Duration,
    ) -> Result<String, ProvisionError> {
        validate_https_url(url)?;
        let secs = timeout.as_secs().max(1).to_string();
        let max_bytes_str = max_bytes.to_string();
        let mut std_cmd = std::process::Command::new(curl_program());
        std_cmd.no_console_window();
        std_cmd.env_clear();
        for (k, v) in std::env::vars() {
            if [
                "PATH",
                "SYSTEMROOT",
                "WINDIR",
                "HTTPS_PROXY",
                "https_proxy",
                "NO_PROXY",
                "no_proxy",
                "SSL_CERT_FILE",
                "SSL_CERT_DIR",
            ]
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&k))
            {
                std_cmd.env(k, v);
            }
        }
        scrub_host_runtime_env(&mut std_cmd);
        let mut cmd = tokio::process::Command::from(std_cmd);
        NoConsoleWindow::no_console_window(&mut cmd);
        cmd.args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "15",
            "--max-time",
            &secs,
            "--max-filesize",
            &max_bytes_str,
            "--",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = spawn_locked(|| cmd.spawn())
            .map_err(|e| ProvisionError::DownloadFailed(format!("failed to start curl: {e}")))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| ProvisionError::DownloadFailed("curl stdout unavailable".into()))?;
        let mut stderr = child.stderr.take();

        let std_file = create_private_file(dest_file)?;
        let mut out_file = tokio::fs::File::from_std(std_file);

        let stream_result = tokio::time::timeout(timeout, async {
            let mut hasher = Sha256::new();
            let mut total: u64 = 0;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = stdout
                    .read(&mut buf)
                    .await
                    .map_err(|e| ProvisionError::DownloadFailed(e.to_string()))?;
                if n == 0 {
                    break;
                }
                total = total.saturating_add(n as u64);
                if total > max_bytes {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return Err(ProvisionError::DownloadTooLarge { max_bytes });
                }
                hasher.update(&buf[..n]);
                out_file
                    .write_all(&buf[..n])
                    .await
                    .map_err(|e| ProvisionError::Io(e.to_string()))?;
            }
            out_file
                .flush()
                .await
                .map_err(|e| ProvisionError::Io(e.to_string()))?;
            let status = child
                .wait()
                .await
                .map_err(|e| ProvisionError::DownloadFailed(e.to_string()))?;
            if !status.success() {
                let mut err_buf = Vec::new();
                if let Some(ref mut s) = stderr {
                    let _ = s.take(2048).read_to_end(&mut err_buf).await;
                }
                let msg = String::from_utf8_lossy(&err_buf).trim().to_owned();
                return Err(ProvisionError::DownloadFailed(if msg.is_empty() {
                    format!("curl exited with status {status}")
                } else {
                    msg
                }));
            }
            Ok(hex_lower(&hasher.finalize()))
        })
        .await;

        match stream_result {
            Ok(res) => res,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(ProvisionError::DownloadFailed(format!(
                    "download timed out after {}s",
                    timeout.as_secs()
                )))
            }
        }
    }

    async fn read_sidecar_version(&self, sidecar_exe: &Path) -> Result<String, ProvisionError> {
        let mut std_cmd = std::process::Command::new(sidecar_exe);
        std_cmd.no_console_window();
        std_cmd.env_clear();
        for (k, v) in std::env::vars() {
            if k.eq_ignore_ascii_case("SYSTEMROOT") || k.eq_ignore_ascii_case("WINDIR") {
                std_cmd.env(k, v);
            }
        }
        scrub_host_runtime_env(&mut std_cmd);
        let mut cmd = tokio::process::Command::from(std_cmd);
        NoConsoleWindow::no_console_window(&mut cmd);
        cmd.arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = spawn_locked(|| cmd.spawn()).map_err(|e| {
            ProvisionError::Unrunnable(sidecar_failure::classify_spawn_error(&e, sidecar_exe))
        })?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| ProvisionError::Io("sidecar stdout unavailable".into()))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| ProvisionError::Io("sidecar stderr unavailable".into()))?;
        let out = tokio::time::timeout(TOOL_TIMEOUT, async {
            let mut buf = Vec::new();
            let mut err_buf = Vec::new();
            // Drain both pipes together so a chatty loader cannot block on a full stderr pipe.
            let (out_read, err_read) = tokio::join!(
                read_capped_then_drain(&mut stdout, &mut buf),
                read_capped_then_drain(&mut stderr, &mut err_buf),
            );
            out_read.map_err(|e| ProvisionError::Io(e.to_string()))?;
            err_read.map_err(|e| ProvisionError::Io(e.to_string()))?;
            let status = child
                .wait()
                .await
                .map_err(|e| ProvisionError::Io(e.to_string()))?;
            if !status.success() {
                // A binary that cannot even print its version (an old glibc on Ubuntu 22.04,
                // a missing shared library) is classified from the loader's stderr (#5820).
                return Err(ProvisionError::Unrunnable(sidecar_failure::classify_exit(
                    &String::from_utf8_lossy(&err_buf),
                    status.code(),
                )));
            }
            Ok(String::from_utf8_lossy(&buf).trim().to_owned())
        })
        .await;

        match out {
            Ok(res) => res,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(ProvisionError::Unrunnable(SidecarFailure::new(
                    SidecarFailureKind::Launch,
                    "version_timed_out",
                )))
            }
        }
    }
}

/// Keeps the first 4 KiB of `pipe` in `buf` and discards the rest, so a chatty child never
/// blocks on a full pipe before it exits (the caller bounds the whole read with a timeout).
async fn read_capped_then_drain<R: tokio::io::AsyncRead + Unpin>(
    pipe: &mut R,
    buf: &mut Vec<u8>,
) -> std::io::Result<()> {
    (&mut *pipe).take(4096).read_to_end(buf).await?;
    tokio::io::copy(pipe, &mut tokio::io::sink()).await?;
    Ok(())
}

pub(super) async fn run_tool_bounded(
    program: &Path,
    args: &[&Path],
) -> Result<std::process::Output, ProvisionError> {
    let mut std_cmd = std::process::Command::new(program);
    std_cmd.no_console_window();
    scrub_host_runtime_env(&mut std_cmd);
    let mut cmd = tokio::process::Command::from(std_cmd);
    NoConsoleWindow::no_console_window(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let child = spawn_locked(|| cmd.spawn())
        .map_err(|e| ProvisionError::ExtractFailed(format!("spawn {}: {e}", program.display())))?;
    match tokio::time::timeout(TOOL_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(ProvisionError::ExtractFailed(e.to_string())),
        Err(_) => Err(ProvisionError::ExtractFailed(format!(
            "{} timed out after {}s",
            program.display(),
            TOOL_TIMEOUT.as_secs()
        ))),
    }
}

/// Resolves and verifies the `agent-iphone` sidecar binary using production [`SystemProvisionOps`].
pub async fn provision_sidecar(
    req: &ProvisionRequest<'_>,
) -> Result<ProvisionedSidecar, ProvisionError> {
    provision_sidecar_with_ops(req, &SystemProvisionOps).await
}

/// Deterministic 4-step sidecar resolution and verification:
/// 1. Bundled beside `host_exe`
/// 2. Verified SHA-256 cache `<data_dir>/tools/agent-iphone/<version>/<platform>/`
/// 3. Opt-in atomic HTTPS auto-install (`GOAT2_PHONE_AUTO_INSTALL=1`, fail-closed if `sha256` is `None`)
/// 4. Unpackaged dev override (`GOAT2_PHONE_BIN` / `AGENT_IPHONE_BIN`, refused on packaged hosts)
pub async fn provision_sidecar_with_ops(
    req: &ProvisionRequest<'_>,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedSidecar, ProvisionError> {
    let packaged = req.host_exe.is_some_and(is_packaged_host);
    let bin_name = req.platform.binary_file_name();
    let archive = req
        .archive_override
        .unwrap_or_else(|| req.platform.archive());

    // 1. Bundled binary beside `host_exe`.
    if let Some(host_exe) = req.host_exe
        && let Some(host_dir) = host_exe.parent()
    {
        let bundled = host_dir.join(bin_name);
        if std::fs::symlink_metadata(&bundled).is_ok() {
            if !is_regular_non_symlink_file(&bundled) {
                return Err(ProvisionError::NotProvisioned(format!(
                    "bundled {} is not a regular non-symlink file",
                    bundled.display()
                )));
            }
            let got = ops.read_sidecar_version(&bundled).await?;
            if !version_matches(&got) {
                return Err(ProvisionError::VersionMismatch {
                    expected: expected_version_line(),
                    actual: got,
                });
            }
            let dex_path =
                resolve_companion_dex(host_dir, packaged, req.dev_dex_override.as_deref());
            return Ok(ProvisionedSidecar {
                executable: bundled,
                root_dir: host_dir.to_path_buf(),
                dex_path,
                source: ProvisionSource::Bundled,
                platform: req.platform,
            });
        }
    }

    // 2. Verified SHA-256 cache `<data_dir>/tools/agent-iphone/<version>/<platform>/`.
    let cache_dir = cache_dir_for(req.data_dir, req.platform);
    if archive.sha256.is_some() {
        match verify_cached_sidecar(&cache_dir, req.platform, archive, ops).await {
            Ok(exe) => {
                let dex_path =
                    resolve_companion_dex(&cache_dir, packaged, req.dev_dex_override.as_deref());
                return Ok(ProvisionedSidecar {
                    executable: exe,
                    root_dir: cache_dir,
                    dex_path,
                    source: ProvisionSource::VerifiedCache,
                    platform: req.platform,
                });
            }
            // The verified pinned binary cannot load on this OS: downloading the same bytes
            // again cannot help, so report why (#5820).
            Err(ProvisionError::Unrunnable(failure))
                if failure.kind == SidecarFailureKind::HostAbi =>
            {
                return Err(ProvisionError::Unrunnable(failure));
            }
            Err(_) => {}
        }
    }

    // 3. Opt-in atomic HTTPS auto-install (strictly fail-closed when pin sha256 is None).
    if req.auto_install {
        if let Some(expected_sha) = archive.sha256 {
            let exe = auto_install_pinned(req, archive, expected_sha, ops).await?;
            let dex_path =
                resolve_companion_dex(&cache_dir, packaged, req.dev_dex_override.as_deref());
            return Ok(ProvisionedSidecar {
                executable: exe,
                root_dir: cache_dir,
                dex_path,
                source: ProvisionSource::AutoInstalled,
                platform: req.platform,
            });
        }
        // On packaged hosts, never fall back to dev overrides; fail closed immediately.
        if packaged || req.dev_bin_override.is_none() {
            return Err(ProvisionError::UnpinnedRelease {
                platform: req.platform.key().to_owned(),
            });
        }
    }

    // 4. Unpackaged dev override (`GOAT2_PHONE_BIN` / `AGENT_IPHONE_BIN`) — NEVER on packaged hosts.
    if !packaged
        && let Some(override_bin) = req.dev_bin_override.as_deref()
        && is_regular_non_symlink_file(override_bin)
    {
        let root_dir = override_bin
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let dex_path = resolve_companion_dex(&root_dir, false, req.dev_dex_override.as_deref());
        return Ok(ProvisionedSidecar {
            executable: override_bin.to_path_buf(),
            root_dir,
            dex_path,
            source: ProvisionSource::DevOverride,
            platform: req.platform,
        });
    }

    if archive.sha256.is_none() {
        Err(ProvisionError::UnpinnedRelease {
            platform: req.platform.key().to_owned(),
        })
    } else {
        Err(ProvisionError::NotProvisioned(format!(
            "enable {AUTO_INSTALL_ENV}=1 or bundle {bin_name} beside the host"
        )))
    }
}
