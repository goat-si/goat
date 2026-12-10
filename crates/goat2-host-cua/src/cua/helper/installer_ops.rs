//! Bundle checks and the [InstallerOps] file operations the installer runs through.

use super::*;

/// Checks that `path` is a regular file (not a symlink) inside a bundle.
pub(super) fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

/// Checks that `path` is a real directory (not a symlink).
pub(super) fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Verifies the `cua-driver` binary inside a ALREADY SIGNATURE-VERIFIED helper bundle reports
/// the exact version pinned in `cua/pin.rs`. Never call before code signature verification!
#[cfg(target_os = "macos")]
pub(super) fn verify_bundled_driver_version_sync(bundle: &Path) -> Result<(), String> {
    let driver = helper_driver_path(bundle);
    if !is_regular_non_symlink_file(&driver) {
        return Err("helper bundle lacks a regular cua-driver executable".into());
    }
    #[cfg(test)]
    let mut version_cmd = crate::cua::test_script::std_command_for_test_executable(&driver);
    #[cfg(not(test))]
    let mut version_cmd = std::process::Command::new(&driver);
    let out = crate::cua::permissions::run_bounded(
        version_cmd.env_clear().arg("--version"),
        VERSION_TIMEOUT,
    )
    .ok_or_else(|| "cua-driver --version timed out or could not start".to_owned())?;
    if !out.status.success() {
        return Err("cua-driver --version exited non-zero".into());
    }
    let got = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let want = format!("cua-driver {}", pin::DRIVER_VERSION);
    if got != want {
        return Err(format!(
            "cua-driver version mismatch (found '{got}', expected '{want}')"
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn verify_bundled_driver_version_sync(_bundle: &Path) -> Result<(), String> {
    Err("helper verification is macOS only".into())
}

/// Resolves `Contents/MacOS/<CFBundleExecutable>` inside `bundle`, refusing symlinks or traversal.
pub(super) async fn resolve_bundle_executable(bundle: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let name = crate::cua::permissions::bundle_executable(&bundle)?;
            if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                return None;
            }
            let exe = bundle.join("Contents").join("MacOS").join(&name);
            is_regular_non_symlink_file(&exe).then_some(exe)
        })
        .await
        .ok()
        .flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bundle;
        None
    }
}

/// Operations for GOAT 2's atomic update-and-rollback helper installer. Abstracted for full
/// deterministic unit testing.
#[async_trait]
pub trait InstallerOps: Send + Sync {
    async fn assess_gatekeeper(
        &self,
        _bundle: &Path,
        _info: &CodeSignatureInfo,
        _mode: BundleTrustMode,
    ) -> GatekeeperAssessment {
        GatekeeperAssessment::Unavailable {
            reason: "not checked".into(),
        }
    }
    fn gatekeeper_policy(&self) -> GatekeeperPolicy {
        GatekeeperPolicy::from_env()
    }
    async fn bundle_version(&self, _bundle: &Path) -> Option<String> {
        None
    }
    async fn bundle_display_name(&self, _bundle: &Path) -> Option<String> {
        None
    }
    fn allow_downgrade(&self) -> bool {
        std::env::var(ALLOW_HELPER_DOWNGRADE_ENV)
            .ok()
            .is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
    }

    async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo>;
    async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool;
    async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String>;
    async fn driver_version_ok(&self, bundle: &Path) -> bool;
    async fn same_driver(&self, a: &Path, b: &Path) -> bool;
    async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String>;
    async fn grants(&self, bundle: &Path, bundle_id: &str) -> Option<HelperGrants>;
    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf>;
    /// Live busy check sampled both at entry and immediately before swapping `active`.
    fn is_busy(&self) -> bool;
    /// Whether a peer lock's recorded PID is still alive (`DF-106`).
    fn is_process_alive(&self, pid: u32) -> bool {
        default_process_alive(pid)
    }
    /// Epoch ms of the most recent OS boot; lock files older than this are pruned as stale (`DF-106`).
    fn boot_time_ms(&self) -> u64 {
        default_boot_time_ms()
    }
}

/// Real macOS installer operations (`codesign`, `ditto --noextattr --noqtn`, SHA-256, protocol 1).
pub struct MacInstallerOps;

#[async_trait]
impl InstallerOps for MacInstallerOps {
    async fn assess_gatekeeper(
        &self,
        bundle: &Path,
        info: &CodeSignatureInfo,
        mode: BundleTrustMode,
    ) -> GatekeeperAssessment {
        let bundle = bundle.to_path_buf();
        let info = info.clone();
        let policy = self.gatekeeper_policy();
        tokio::task::spawn_blocking(move || {
            crate::cua::permissions::assess_gatekeeper_with_policy(&bundle, &info, mode, policy)
        })
        .await
        .unwrap_or_else(|e| GatekeeperAssessment::Unavailable {
            reason: format!("assessment failed: {e}"),
        })
    }
    async fn bundle_version(&self, bundle: &Path) -> Option<String> {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || {
            crate::cua::permissions::read_bundle_short_version(&bundle)
        })
        .await
        .ok()
        .flatten()
    }
    async fn bundle_display_name(&self, bundle: &Path) -> Option<String> {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || {
            crate::cua::permissions::read_bundle_display_name(&bundle)
        })
        .await
        .ok()
        .flatten()
    }

    async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo> {
        #[cfg(target_os = "macos")]
        {
            // Verified, never read alone: a bundle whose seal (or, for a GOAT bundle id, team
            // requirement) fails yields no signature, so its fields can never vouch for anything.
            let bundle = bundle.to_path_buf();
            tokio::task::spawn_blocking(move || {
                crate::cua::permissions::signed_bundle_info(
                    &bundle,
                    crate::cua::permissions::BundleTrustMode::AllowAdHocDevOnly,
                )
            })
            .await
            .ok()
            .flatten()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = bundle;
            None
        }
    }

    async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool {
        #[cfg(target_os = "macos")]
        {
            let bundle = bundle.to_path_buf();
            let req = requirement.to_owned();
            tokio::task::spawn_blocking(move || {
                crate::cua::permissions::verify_bundle_signature_strict_deep(&bundle, Some(&req))
            })
            .await
            .unwrap_or(false)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (bundle, requirement);
            false
        }
    }

    async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            let from = from.to_path_buf();
            let to = to.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let out = crate::cua::permissions::run_bounded(
                    std::process::Command::new("/usr/bin/ditto")
                        .args(["--noextattr", "--noqtn"])
                        .arg(&from)
                        .arg(&to),
                    COPY_TIMEOUT,
                )
                .ok_or_else(|| "ditto timed out or could not start".to_owned())?;
                if out.status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "ditto failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                }
            })
            .await
            .map_err(|e| format!("copy failed: {e}"))?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (from, to);
            Err("bundle copy is macOS only".into())
        }
    }

    async fn driver_version_ok(&self, bundle: &Path) -> bool {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || verify_bundled_driver_version_sync(&bundle).is_ok())
            .await
            .unwrap_or(false)
    }

    async fn same_driver(&self, a: &Path, b: &Path) -> bool {
        let a = helper_driver_path(a);
        let b = helper_driver_path(b);
        tokio::task::spawn_blocking(move || {
            let hash_file = |path: &Path| -> Option<[u8; 32]> {
                if !is_regular_non_symlink_file(path) {
                    return None;
                }
                let bytes = std::fs::read(path).ok()?;
                Some(Sha256::digest(&bytes).into())
            };
            match (hash_file(&a), hash_file(&b)) {
                (Some(ha), Some(hb)) => ha == hb,
                _ => false,
            }
        })
        .await
        .unwrap_or(false)
    }

    async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String> {
        let exe = self
            .resolve_executable(bundle)
            .await
            .ok_or_else(|| "helper executable missing".to_owned())?;
        let deadline = tokio::time::Instant::now() + PROBE_DEADLINE;
        let hello = probe_hello(&exe, bundle_id, deadline)
            .await
            .map_err(|e| e.to_string())?;
        require_goat2_helper_features(&hello)
    }

    async fn grants(&self, bundle: &Path, bundle_id: &str) -> Option<HelperGrants> {
        let exe = self.resolve_executable(bundle).await?;
        let app = HelperApp {
            app: bundle.to_path_buf(),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Installed,
        };
        let deadline = tokio::time::Instant::now() + PROBE_DEADLINE;
        grants(&app, false, deadline).await
    }

    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
        resolve_bundle_executable(bundle).await
    }

    fn is_busy(&self) -> bool {
        crate::cua::driver::is_helper_busy()
    }
}
