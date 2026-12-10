//! Resolving which helper and driver to launch, cached or packaged.

use super::*;

/// Resolves a direct `cua-driver` executable through [crate::cua::provision::provision_driver] for
/// non-macOS-bundle hosts (`WL-103` / `WL-205`):
/// - Packaged hosts (`resources/bin/`, Linux AppImage `/tmp/.mount_*`, server core archive with
///   `runtime-manifest.json`) MUST pass `provision_driver` (verifying regular non-symlink driver,
///   required platform companions, and `--version`) and fail closed without ever consulting
///   `GOAT2_CUA_DRIVER`.
/// - Unpackaged hosts try `provision_driver` (bundled beside `host_exe` -> verified SHA-256 cache
///   `<data_dir>/cua-driver/<ver>/<platform>/` -> opt-in HTTPS auto-install) and fall back to
///   [crate::cua::driver::choose_executable] for local dev/test binaries or explicit `GOAT2_CUA_DRIVER`.
pub(crate) async fn resolve_direct_driver_with_ops(
    data_dir: &Path,
    host_exe: &Path,
    driver_env: Option<&OsStr>,
    platform: Option<crate::cua::provision::TargetPlatform>,
    auto_install: bool,
    ops: &dyn crate::cua::provision::ProvisionOps,
) -> (Option<PathBuf>, Option<String>) {
    let packaged = crate::cua::driver::is_packaged_executable(host_exe);
    let Some(platform) = platform else {
        if packaged {
            return (
                None,
                Some("Computer use driver is not supported on this host architecture.".into()),
            );
        }
        return (
            crate::cua::driver::choose_executable(
                Some(host_exe),
                driver_env.map(OsStr::to_os_string),
            ),
            None,
        );
    };

    let req = crate::cua::provision::ProvisionRequest {
        data_dir,
        host_exe: Some(host_exe),
        platform,
        packaged,
        auto_install: (!packaged
            || !crate::cua::provision::platform_bundles_driver_in_package(platform))
            && auto_install,
    };
    match crate::cua::provision::provision_driver(&req, ops).await {
        Ok(provisioned) => (Some(provisioned.executable), None),
        Err(err) if packaged => (None, Some(err.to_string())),
        Err(err) => {
            let fallback = crate::cua::driver::choose_executable(
                Some(host_exe),
                driver_env.map(OsStr::to_os_string),
            );
            if fallback.is_some() {
                (fallback, None)
            } else {
                (None, Some(err.to_string()))
            }
        }
    }
}

/// Formats an honest diagnostic when a host executable running outside a `.app` bundle (for
/// example a standalone or service binary such as `~/.local/bin/goat2-host`) has neither a
/// configured helper nor a direct `cua-driver` binary.
pub(crate) fn format_non_bundled_driver_missing_diagnostic(
    host_exe: &Path,
    provision_reason: Option<&str>,
) -> String {
    let exe_name = host_exe
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("goat2-host");
    let base = format!(
        "{exe_name} is running outside a GOAT 2 app bundle, so no bundled Computer Use helper is available here."
    );
    match provision_reason.map(str::trim).filter(|s| !s.is_empty()) {
        Some(detail) => format!("{base} Direct driver lookup also failed: {detail}"),
        None => base,
    }
}

/// Resolves the active computer use helper (and direct driver when unpackaged) using the
/// process-global stat-fingerprint cache (`DF-102`).
pub(crate) async fn resolve_launch_cached(
    data_dir: &Path,
    host_exe: Option<&Path>,
    helper_env: Option<&OsStr>,
    driver_env: Option<&OsStr>,
    busy: bool,
) -> CachedLaunchResolution {
    static RESOLVE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = RESOLVE_LOCK.lock().await;

    let key = HelperCacheLookupKey {
        data_dir: data_dir.to_path_buf(),
        host_exe: host_exe.map(Path::to_path_buf),
        helper_env: helper_env.map(OsStr::to_os_string),
        driver_env: driver_env.map(OsStr::to_os_string),
        policy: HelperPolicyKey::from_env(),
    };
    let now = std::time::Instant::now();
    let peer_locked = inspect_helper_peer_lock(&data_dir.join(MANAGED_HELPER_DIR)).is_some();
    if let Some(hit) = HELPER_RESOLUTION_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key, busy || peer_locked, now)
    {
        return hit;
    }

    let Some(host_exe_path) = host_exe else {
        return CachedLaunchResolution {
            helper: HelperResolution {
                helper: None,
                diagnostic_reason: None,
            },
            direct_driver: None,
        };
    };

    let (resolved, app_bundle, source_bundle) =
        if let Some(app_bundle) = crate::cua::driver::enclosing_bundle(host_exe_path) {
            let app_for_scan = app_bundle.clone();
            let verified = tokio::task::spawn_blocking(move || {
                crate::cua::driver::find_bundled_helper_with_sigs(&app_for_scan)
            })
            .await
            .ok()
            .flatten();
            let source_bundle = verified.as_ref().map(|v| v.helper.app.clone());
            let (bundled, preverified) = match verified {
                Some(v) => (
                    Some(v.helper),
                    PreverifiedSignatures {
                        app_sig: v.app_sig,
                        source_sig: Some(v.source_sig),
                        source_verified_requirement: Some(v.verified_requirement),
                    },
                ),
                None => (None, PreverifiedSignatures::default()),
            };
            let helper = resolve_packaged_helper_with_preverified(
                PackagedHelperInput {
                    app_bundle: app_bundle.clone(),
                    bundled,
                    data_dir,
                    busy,
                },
                &MacInstallerOps,
                preverified,
            )
            .await;
            (
                CachedLaunchResolution {
                    helper,
                    direct_driver: None,
                },
                Some(app_bundle),
                source_bundle,
            )
        } else {
            let helper_env_owned = helper_env
                .filter(|v| !v.is_empty())
                .map(OsStr::to_os_string);
            let helper = match helper_env_owned {
                Some(p) => tokio::task::spawn_blocking(move || HelperApp::at(Path::new(&p)))
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            let (direct_driver, diagnostic_reason) = if helper.is_some() {
                (None, None)
            } else {
                let (direct_driver, provision_reason) = resolve_direct_driver_with_ops(
                    data_dir,
                    host_exe_path,
                    driver_env,
                    crate::cua::provision::TargetPlatform::current(),
                    crate::cua::provision::auto_install_enabled_from_env(),
                    &crate::cua::provision::SystemProvisionOps,
                )
                .await;
                let diagnostic_reason = if direct_driver.is_none() {
                    Some(format_non_bundled_driver_missing_diagnostic(
                        host_exe_path,
                        provision_reason.as_deref(),
                    ))
                } else {
                    provision_reason
                };
                (direct_driver, diagnostic_reason)
            };
            (
                CachedLaunchResolution {
                    helper: HelperResolution {
                        helper,
                        diagnostic_reason,
                    },
                    direct_driver,
                },
                None,
                None,
            )
        };

    let fps = collect_resolution_fingerprints(
        data_dir,
        Some(host_exe_path),
        app_bundle.as_deref(),
        source_bundle.as_deref(),
        &resolved,
        helper_env,
    );
    let peer_locked_after = inspect_helper_peer_lock(&data_dir.join(MANAGED_HELPER_DIR)).is_some();
    HELPER_RESOLUTION_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .put(
            key,
            resolved.clone(),
            fps,
            busy || peer_locked_after,
            std::time::Instant::now(),
        );
    resolved
}

// ============================================================================
// Shared Helper Service Manager & `openSession` Multiplexing (`DF-106`)
// ============================================================================

/// Resolves the active computer use helper for a host with zero legacy fallback:
/// 1. Packaged host:
///    - GOAT 2's bundled helper (`<app>/Contents/Helpers/*.app`) installed atomically at
///      `<dataDir>/computer-use-helper/GOAT Computer Use.app` (for Developer ID builds), or run in
///      place (`Bundled`) for ad-hoc dev builds / busy-or-error fallback.
///    - If GOAT 2's own helper is missing or unusable, fails closed with an actionable diagnostic
///      and never scans or adopts legacy helper directories.
/// 2. Unpackaged host: `GOAT2_CUA_HELPER` if set and valid.
///
/// Serialized per process and backed by the stat-fingerprint cache so concurrent status checks and
/// engine starts never trigger subprocess storms or race installer directories.
pub async fn resolve_helper(
    data_dir: &Path,
    host_exe: Option<&Path>,
    _home_dir: Option<&Path>,
    helper_env: Option<&OsStr>,
    busy: bool,
) -> HelperResolution {
    resolve_launch_cached(data_dir, host_exe, helper_env, None, busy)
        .await
        .helper
}

/// What [resolve_packaged_helper] needs about a packaged host.
pub struct PackagedHelperInput<'a> {
    /// The enclosing GOAT 2 `.app`.
    pub app_bundle: PathBuf,
    /// GOAT 2's own helper in `Contents/Helpers/`, if the bundle has one.
    pub bundled: Option<HelperApp>,
    pub data_dir: &'a Path,
    pub busy: bool,
}

/// Packaged-host resolution order: GOAT 2's own helper (managed install or bundled in place).
/// When GOAT 2's bundled helper is missing or fails verification, fails closed with an actionable
/// diagnostic and never falls back to legacy helper paths.
pub async fn resolve_packaged_helper(
    input: PackagedHelperInput<'_>,
    installer_ops: &dyn InstallerOps,
) -> HelperResolution {
    resolve_packaged_helper_with_preverified(input, installer_ops, PreverifiedSignatures::default())
        .await
}

pub(crate) async fn resolve_packaged_helper_with_preverified(
    input: PackagedHelperInput<'_>,
    installer_ops: &dyn InstallerOps,
    preverified: PreverifiedSignatures,
) -> HelperResolution {
    let mut notes = Vec::new();

    if let Some(bundled) = input.bundled {
        let managed_root = input.data_dir.join(MANAGED_HELPER_DIR);
        let install_input = HelperInstallInput {
            app: input.app_bundle,
            source: bundled.app.clone(),
            bundle_id: bundled.bundle_id.clone(),
            root: managed_root.clone(),
            busy: input.busy,
        };
        // `DF-703`: a valid bundled helper inside `Contents/Helpers/GOAT 2 Computer Use*.app`
        // runs directly in place (`HelperSource::Bundled`) without duplicating into
        // `<dataDir>/computer-use-helper/generations/`. Managed copy is reserved for headless /
        // explicit opt-in fallback.
        if !force_managed_helper_copy_from_env() {
            match verify_bundled_source(&install_input, installer_ops, preverified).await {
                Ok(verified) => {
                    if verified.app_sig.team_id.is_some()
                        && (!is_valid_cdhash(&verified.source_sig.cdhash)
                            || !installer_ops.driver_version_ok(&install_input.source).await)
                    {
                        notes.push(format!(
                            "{} in GOAT 2 is not signed by team {} as {} with the pinned driver.",
                            verified.app_name,
                            verified.app_sig.team_id.as_deref().unwrap_or("none"),
                            install_input.bundle_id
                        ));
                    } else {
                        let _ =
                            cleanup_legacy_managed_helper(&managed_root, input.busy, installer_ops);
                        if let Some(note) = verified.gatekeeper_note {
                            notes.push(note);
                        }
                        let diagnostic_reason = (!notes.is_empty()).then(|| notes.join("; "));
                        return HelperResolution {
                            helper: Some(HelperApp {
                                source: HelperSource::Bundled,
                                ..bundled
                            }),
                            diagnostic_reason,
                        };
                    }
                }
                Err(message) => notes.push(message),
            }
        } else {
            // Legacy opt-in managed-copy path (`GOAT2_FORCE_MANAGED_HELPER_COPY=1`): retained
            // strictly for explicit opt-in/headless fallback; default DF-703 packaged hosts run
            // `HelperSource::Bundled` in-place above and never fall through here.
            tracing::warn!(
                target: "goat2_host::cua::helper",
                env = FORCE_MANAGED_HELPER_COPY_ENV,
                "legacy managed helper copy opt-in enabled; prefer DF-703 in-place bundled helper"
            );
            match install_managed_helper_with_preverified(
                &install_input,
                installer_ops,
                preverified,
            )
            .await
            {
                HelperInstallResult::Found { path, source, note } => {
                    if let Some(note) = note {
                        notes.push(note);
                    }
                    let diagnostic_reason = (!notes.is_empty()).then(|| notes.join("; "));
                    if path == bundled.app {
                        return HelperResolution {
                            helper: Some(HelperApp { source, ..bundled }),
                            diagnostic_reason,
                        };
                    }
                    if let Some(executable) = installer_ops.resolve_executable(&path).await {
                        return HelperResolution {
                            helper: Some(HelperApp {
                                app: path,
                                executable,
                                bundle_id: bundled.bundle_id,
                                source,
                            }),
                            diagnostic_reason,
                        };
                    }
                    // Managed copy lost its executable: fail closed unless bundled source itself
                    // verifies cleanly, never falling back blindly.
                    notes.push("installed helper executable was missing".into());
                }
                HelperInstallResult::Unusable { message } => notes.push(message),
            }
        }
    } else {
        notes.push(
            "GOAT 2 is missing its bundled GOAT 2 Computer Use helper in Contents/Helpers; reinstall a complete GOAT 2 build."
                .into(),
        );
    }

    HelperResolution {
        helper: None,
        diagnostic_reason: (!notes.is_empty()).then(|| notes.join("; ")),
    }
}
