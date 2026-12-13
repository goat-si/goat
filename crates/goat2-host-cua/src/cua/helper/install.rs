//! The atomic update-and-rollback installer for GOAT 2's managed helper copy.

use super::*;

/// Input to [install_managed_helper].
#[derive(Debug, Clone)]
pub struct HelperInstallInput {
    /// Enclosing GOAT 2 `.app` bundle; its Developer ID team anchors the requirement.
    pub app: PathBuf,
    /// Bundled helper `.app` inside `Contents/Helpers/`.
    pub source: PathBuf,
    /// Expected bundle id of the bundled helper.
    pub bundle_id: String,
    /// Fixed user-data root (`<dataDir>/computer-use-helper`).
    pub root: PathBuf,
    /// True when a helper is currently running; a swap waits until it stops.
    pub busy: bool,
}

/// Result of [install_managed_helper].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperInstallResult {
    Found {
        path: PathBuf,
        source: HelperSource,
        note: Option<String>,
    },
    Unusable {
        message: String,
    },
}

pub(super) fn lost_grant(before: HelperGrants, after: Option<HelperGrants>) -> bool {
    let Some(after) = after else {
        return before.accessibility || before.screen_recording;
    };
    (before.accessibility && !after.accessibility)
        || (before.screen_recording && !after.screen_recording)
}

/// Ensures `dir` exists as a real (non-symlink) directory owned by the current user with 0700 perms.
pub(super) fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        builder.mode(0o700);
        builder
            .create(dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))?;
        let meta =
            std::fs::symlink_metadata(dir).map_err(|e| format!("stat {}: {e}", dir.display()))?;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.file_type().is_dir() || meta.uid() != me {
            return Err(format!(
                "{} is not a directory owned by this user",
                dir.display()
            ));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("chmod {}: {e}", dir.display()))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        builder
            .create(dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))
    }
}

/// Reads a generation symlink (`previous` / `rejected`) written by this installer; anything else
/// (missing, non-symlink, traversal, or missing target directory) reads as None.
pub(super) fn read_generation_link(root: &Path, name: &str) -> Option<String> {
    let target = std::fs::read_link(root.join(name)).ok()?;
    let target_str = target.to_str()?;
    let generation = target_str.strip_prefix("generations/")?;
    if !is_valid_cdhash(generation) {
        return None;
    }
    let gen_dir = root.join("generations").join(generation);
    is_real_directory(&gen_dir).then(|| generation.to_owned())
}

/// Atomically updates (or removes) a generation symlink (`previous` / `rejected`).
pub(super) fn write_generation_link(
    root: &Path,
    name: &str,
    generation: Option<&str>,
) -> Result<(), String> {
    let link = root.join(name);
    let Some(generation) = generation else {
        if std::fs::symlink_metadata(&link).is_ok() {
            std::fs::remove_file(&link).map_err(|e| format!("remove {name}: {e}"))?;
        }
        return Ok(());
    };
    if !is_valid_cdhash(generation) {
        return Err(format!("invalid generation name: {generation}"));
    }
    #[cfg(unix)]
    {
        let fresh = root.join(format!(".{name}-{}", uuid::Uuid::new_v4().simple()));
        std::os::unix::fs::symlink(Path::new("generations").join(generation), &fresh)
            .map_err(|e| format!("symlink {name}: {e}"))?;
        if let Err(err) = std::fs::rename(&fresh, &link) {
            let _ = std::fs::remove_file(&fresh);
            return Err(format!("rename {name}: {err}"));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (link, generation);
        Ok(())
    }
}

/// Moves a bundle directory by renaming it, replacing any existing entry at `to`.
pub(super) fn move_bundle(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(to).is_ok() {
        let meta = std::fs::symlink_metadata(to).map_err(|e| format!("stat dest: {e}"))?;
        if meta.file_type().is_dir() {
            std::fs::remove_dir_all(to).map_err(|e| format!("remove old {}: {e}", to.display()))?;
        } else {
            std::fs::remove_file(to).map_err(|e| format!("remove old {}: {e}", to.display()))?;
        }
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    std::fs::rename(from, to)
        .map_err(|e| format!("rename {} -> {}: {e}", from.display(), to.display()))
}

/// Removes a staging directory unconditionally on drop.
pub(super) struct StagingGuard(PathBuf);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether an installed generation speaks GOAT 2's helper features (the installer's probe gates
/// them: [MacInstallerOps::probe]).
pub(super) async fn active_is_current(
    ops: &dyn InstallerOps,
    active: &Path,
    bundle_id: &str,
) -> Result<(), String> {
    ops.probe(active, bundle_id).await
}

/// Keeps the installed generation where the installer would (busy, rejected update, failed swap)
/// only while it is current; an older generation is never kept in place of GOAT 2's own helper
/// (owner 2026-12-05), so GOAT 2's bundled helper runs in place instead, without touching the
/// installed one.
pub(super) async fn keep_active_if_current(
    ops: &dyn InstallerOps,
    input: &HelperInstallInput,
    app_name: &str,
    active: PathBuf,
    note: Option<String>,
) -> HelperInstallResult {
    match active_is_current(ops, &active, &input.bundle_id).await {
        Ok(()) => HelperInstallResult::Found {
            path: active,
            source: HelperSource::Installed,
            note,
        },
        // The probe's own reason says whether the installed copy is older than GOAT 2 needs or
        // did not answer (review r1 P2: never call a transient failure an old generation).
        Err(why) => HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using GOAT 2's bundled {app_name}; the installed one failed its check ({why})."
            )),
        },
    }
}

/// Verified bundled helper outcome shared by [resolve_packaged_helper_with_preverified] (bundled
/// in-place 1st priority, `DF-703`) and [install_managed_helper_with_preverified] (managed-copy
/// fallback).
pub(super) struct VerifiedBundledSource {
    pub(super) app_sig: CodeSignatureInfo,
    pub(super) source_sig: CodeSignatureInfo,
    pub(super) required_req: Option<String>,
    pub(super) app_name: String,
    pub(super) gatekeeper_note: Option<String>,
}

pub(super) async fn verify_bundled_source(
    input: &HelperInstallInput,
    ops: &dyn InstallerOps,
    preverified: PreverifiedSignatures,
) -> Result<VerifiedBundledSource, String> {
    let display_name = ops.bundle_display_name(&input.source).await;
    let app_name = helper_app_dir_name(display_name.as_deref(), &input.source, &input.bundle_id);

    // 1. Verify host app's signature under GOAT's Team-ID policy:
    //    - Release/nightly apps ALWAYS require GOAT_DEVELOPER_ID_TEAM.
    //    - Dev apps signed with a Team ID are pinned to that team (any maintainer's certificate).
    //    - Unsigned/unreadable host apps fail closed.
    let app_sig = match preverified.app_sig {
        Some(sig) => sig,
        None => ops
            .signature(&input.app)
            .await
            .ok_or_else(|| format!("Could not verify GOAT 2 code signature for {app_name}."))?,
    };
    if !crate::cua::permissions::GOAT_APP_BUNDLE_IDS.contains(&app_sig.bundle_id.as_str()) {
        return Err(format!(
            "GOAT 2 host bundle '{}' is not an allowed GOAT app bundle for {app_name}.",
            app_sig.bundle_id
        ));
    }
    if let Err(refusal) =
        evaluate_goat_signature(&app_sig, None, BundleTrustMode::AllowAdHocDevOnly)
    {
        return Err(format!(
            "GOAT 2 host bundle failed signature verification for {app_name}: {refusal}."
        ));
    }

    // 2. Verify the bundled source helper against the policy derived from the enclosing app:
    let trust_mode = mode_for_enclosing_app(Some(&app_sig));
    let source_sig = match preverified.source_sig {
        Some(sig) => sig,
        None => ops.signature(&input.source).await.ok_or_else(|| {
            format!(
                "{app_name} in GOAT 2 has no readable code signature for {}.",
                input.bundle_id
            )
        })?,
    };
    if !crate::cua::permissions::helper_matches_app_channel(
        &app_sig.bundle_id,
        &source_sig.bundle_id,
    ) {
        return Err(format!(
            "{app_name} bundle '{}' does not match host app channel '{}'.",
            source_sig.bundle_id, app_sig.bundle_id
        ));
    }
    if let Err(refusal) = crate::cua::permissions::helper_team_matches_app(&app_sig, &source_sig) {
        return Err(format!(
            "{app_name} in GOAT 2 is not signed by GOAT 2's own team: {refusal}."
        ));
    }
    let required_req = required_goat_requirement(&source_sig, Some(&input.bundle_id), trust_mode)
        .map_err(|refusal| {
        format!(
            "{app_name} in GOAT 2 failed signature policy for {}: {refusal}.",
            input.bundle_id
        )
    })?;

    if let Some(ref req) = required_req {
        let already_verified =
            preverified.source_verified_requirement.as_ref() == Some(&Some(req.clone()));
        if !already_verified && !ops.satisfies(&input.source, req).await {
            return Err(format!(
                "{app_name} in GOAT 2 failed designated requirement check for team {}.",
                source_sig.team_id.as_deref().unwrap_or("none")
            ));
        }
    }

    let policy = ops.gatekeeper_policy();
    let assessment = ops
        .assess_gatekeeper(&input.source, &source_sig, trust_mode)
        .await
        .classify_for_policy(&source_sig, policy);
    let gatekeeper_note = assessment.diagnostic_note(&input.bundle_id);
    if assessment.is_blocking(&input.bundle_id, policy) {
        return Err(gatekeeper_note.unwrap_or_else(|| "Gatekeeper rejected the helper".into()));
    }
    if let Some(note) = &gatekeeper_note
        && crate::cua::permissions::should_log_gatekeeper_warning(&source_sig.cdhash)
    {
        if matches!(assessment, GatekeeperAssessment::Advisory { .. }) {
            tracing::info!(target: "goat2_host::cua::helper", "{note}");
        } else {
            tracing::warn!(target: "goat2_host::cua::helper", "{note}");
        }
    }

    Ok(VerifiedBundledSource {
        app_sig,
        source_sig,
        required_req,
        app_name,
        gatekeeper_note,
    })
}

/// Pre-verified signature metadata carried over from [crate::cua::driver::find_bundled_helper_with_sigs]
/// so [install_managed_helper] never invokes duplicate `codesign` subprocesses for the same app
/// and bundled helper (`DF-102`).
#[derive(Debug, Clone, Default)]
pub(crate) struct PreverifiedSignatures {
    pub app_sig: Option<CodeSignatureInfo>,
    pub source_sig: Option<CodeSignatureInfo>,
    /// When `Some(req)`, `verify_bundle_signature_strict_deep(source, req.as_deref())` already
    /// succeeded during bundled-helper discovery for this exact requirement.
    pub source_verified_requirement: Option<Option<String>>,
}

/// Installs/updates GOAT 2's managed `GOAT Computer Use.app` at `<root>/GOAT Computer Use.app`
/// using atomic staging and rollback.
///
/// - Ad-hoc host apps (no Developer ID team) run the bundled helper in place (`HelperSource::Bundled`).
/// - Developer ID host apps stage, verify (`cdhash`, deep `-R=` requirement, driver version, protocol 1
///   greeting), atomically swap to the fixed path, keep the previous generation in `generations/<cdhash>/`,
///   and roll back automatically if an upgrade loses Accessibility or Screen Recording grants!
pub async fn install_managed_helper(
    input: &HelperInstallInput,
    ops: &dyn InstallerOps,
) -> HelperInstallResult {
    install_managed_helper_with_preverified(input, ops, PreverifiedSignatures::default()).await
}

pub(crate) async fn install_managed_helper_with_preverified(
    input: &HelperInstallInput,
    ops: &dyn InstallerOps,
    preverified: PreverifiedSignatures,
) -> HelperInstallResult {
    let verified = match verify_bundled_source(input, ops, preverified).await {
        Ok(v) => v,
        Err(message) => return HelperInstallResult::Unusable { message },
    };
    let VerifiedBundledSource {
        app_sig,
        source_sig,
        required_req,
        app_name,
        gatekeeper_note,
    } = verified;

    // Ad-hoc `.dev` host apps run their verified bundled `.dev` helper in place.
    if app_sig.team_id.is_none() {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: gatekeeper_note,
        };
    }

    let team = app_sig.team_id.clone().unwrap_or_default();
    let Some(requirement) = required_req else {
        return HelperInstallResult::Unusable {
            message: format!(
                "Invalid signing team or bundle id for {} ({}).",
                app_name, input.bundle_id
            ),
        };
    };

    // 3. Verify the bundled source helper satisfies the pinned `-R=` requirement and pinned driver.
    let wanted = Some(source_sig.cdhash);
    let source_ok = match wanted.as_deref() {
        Some(cdhash) if is_valid_cdhash(cdhash) => ops.driver_version_ok(&input.source).await,
        _ => false,
    };
    let Some(wanted) = wanted.filter(|_| source_ok) else {
        return HelperInstallResult::Unusable {
            message: format!(
                "{app_name} in GOAT 2 is not signed by team {team} as {} with the pinned driver.",
                input.bundle_id
            ),
        };
    };

    let active = input.root.join(&app_name);
    let generations = input.root.join("generations");
    let bundle_of = |generation: &str| generations.join(generation).join(&app_name);

    let check_valid_active = || async {
        if !is_real_directory(&active) {
            return None;
        }
        let cdhash = ops.signature(&active).await?.cdhash;
        if !is_valid_cdhash(&cdhash) {
            return None;
        }
        if !ops.satisfies(&active, &requirement).await {
            return None;
        }
        if !ops.driver_version_ok(&active).await {
            return None;
        }
        Some(cdhash)
    };

    let busy_now = || input.busy || ops.is_busy();
    let check_peer_lock = || {
        inspect_helper_peer_lock_with(
            &input.root,
            |pid| ops.is_process_alive(pid),
            || ops.boot_time_ms(),
        )
    };
    match super::upgrade_journal::recover_interrupted_helper_upgrade(
        &input.root,
        &app_name,
        |pid| ops.is_process_alive(pid),
        ops.boot_time_ms(),
    ) {
        Ok(super::upgrade_journal::Recovery::Deferred) => {
            let running = check_valid_active().await;
            return if running.is_some() {
                keep_active_if_current(
                    ops,
                    input,
                    &app_name,
                    active,
                    Some("Kept the installed helper; another upgrade is still in progress.".into()),
                )
                .await
            } else {
                HelperInstallResult::Found {
                    path: input.source.clone(),
                    source: HelperSource::Bundled,
                    note: Some(
                        "Using the bundled helper; another upgrade is still in progress.".into(),
                    ),
                }
            };
        }
        Ok(_) => {}
        Err(err) => {
            return HelperInstallResult::Unusable {
                message: format!("Refusing to upgrade the helper: {err}"),
            };
        }
    }

    let running = check_valid_active().await;
    let existing_floor = read_version_floor(&input.root);
    let active_version = if running.is_some() {
        ops.bundle_version(&active)
            .await
            .filter(|v| version_parts(v).is_some())
    } else {
        None
    };
    let effective_floor = match (existing_floor.clone(), active_version) {
        (Some(a), Some(b)) => Some(
            if compare_helper_versions(&a, &b) == Some(std::cmp::Ordering::Less) {
                b
            } else {
                a
            },
        ),
        (a, b) => a.or(b),
    };
    let source_version = ops
        .bundle_version(&input.source)
        .await
        .filter(|v| version_parts(v).is_some());
    if !ops.allow_downgrade()
        && let (Some(source_version), Some(floor)) = (&source_version, &effective_floor)
        && compare_helper_versions(source_version, floor) == Some(std::cmp::Ordering::Less)
    {
        if running.is_some() {
            if let Err(why) = active_is_current(ops, &active, &input.bundle_id).await {
                return HelperInstallResult::Unusable {
                    message: format!(
                        "Refused helper downgrade from {floor} to {source_version}, and the installed {app_name} failed its check ({why})."
                    ),
                };
            }
            return HelperInstallResult::Found {
                path: active,
                source: HelperSource::Installed,
                note: Some(format!(
                    "Refused helper downgrade from {floor} to {source_version}; kept existing installed helper."
                )),
            };
        }
        return HelperInstallResult::Unusable {
            message: format!(
                "Refused helper downgrade from {floor} to {source_version} for {app_name}."
            ),
        };
    }

    // 3. Fast paths: already up to date, busy, peer-locked, or wanted build was previously rejected for grant loss.
    if let Some(ref current_gen) = running {
        if current_gen == &wanted {
            return HelperInstallResult::Found {
                path: active,
                source: HelperSource::Installed,
                note: gatekeeper_note.clone(),
            };
        }
        if busy_now() || read_generation_link(&input.root, "rejected").as_deref() == Some(&wanted) {
            return keep_active_if_current(ops, input, &app_name, active, gatekeeper_note.clone())
                .await;
        }
        if let Some(holder) = check_peer_lock() {
            return keep_active_if_current(
                ops,
                input,
                &app_name,
                active,
                combine_optional_notes(
                    gatekeeper_note.clone(),
                    Some(deferred_by_peer_note(&app_name, &holder)),
                ),
            )
            .await;
        }
    } else if busy_now() {
        // Busy while active copy is missing/invalid: fall back safely to the sealed bundled copy.
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(
                "Using bundled computer use helper while an active helper session is running."
                    .into(),
            ),
        };
    } else if let Some(holder) = check_peer_lock() {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(deferred_by_peer_note(&app_name, &holder)),
        };
    }

    // 4. Atomic stage -> verify -> probe -> swap -> grant-loss rollback.
    if let Err(err) =
        ensure_private_dir(&input.root).and_then(|()| ensure_private_dir(&generations))
    {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not prepare install directory ({err})."
            )),
        };
    }

    let staging_dir = generations.join(format!(".staging-{}", uuid::Uuid::new_v4().simple()));
    if let Err(err) = ensure_private_dir(&staging_dir) {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not create staging directory ({err})."
            )),
        };
    }
    let _staging_guard = StagingGuard(staging_dir.clone());

    let staged = staging_dir.join(&app_name);
    if let Err(err) = ops.copy_bundle(&input.source, &staged).await {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; staging copy failed ({err})."
            )),
        };
    }

    let staged_cdhash = ops.signature(&staged).await.map(|s| s.cdhash);
    if staged_cdhash.as_deref() != Some(wanted.as_str())
        || !ops.satisfies(&staged, &requirement).await
        || !ops.driver_version_ok(&staged).await
    {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(
                "Using bundled computer use helper; staged copy failed signature or driver check."
                    .into(),
            ),
        };
    }

    if let Err(err) = ops.probe(&staged, &input.bundle_id).await {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; staged helper probe failed ({err})."
            )),
        };
    }

    // Re-check busy and cross-process peer locks right before swapping `active`: a helper session
    // or another GOAT 2 process may have started during slow ditto/codesign/probe staging.
    if busy_now() {
        return if running.is_some() {
            keep_active_if_current(ops, input, &app_name, active, None).await
        } else {
            HelperInstallResult::Found {
                path: input.source.clone(),
                source: HelperSource::Bundled,
                note: Some(
                    "Using bundled computer use helper because a helper session started during installation."
                        .into(),
                ),
            }
        };
    }
    if let Some(holder) = check_peer_lock() {
        let note = Some(deferred_by_peer_note(&app_name, &holder));
        return if running.is_some() {
            keep_active_if_current(ops, input, &app_name, active, note).await
        } else {
            HelperInstallResult::Found {
                path: input.source.clone(),
                source: HelperSource::Bundled,
                note,
            }
        };
    }

    // Move previous active generation aside for rollback, then swap staged into fixed active path.
    let staging_name = staging_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_owned();
    let _journal = match super::upgrade_journal::arm_journal(
        &input.root,
        &super::upgrade_journal::UpgradeJournal {
            pid: std::process::id(),
            started_ms: super::upgrade_journal::now_ms(),
            boot_time_ms: ops.boot_time_ms(),
            previous_generation: running.clone(),
            wanted_generation: wanted.clone(),
            app_name: app_name.clone(),
            staging_dir: staging_name,
        },
    ) {
        Ok(guard) => guard,
        Err(err) => {
            return HelperInstallResult::Found {
                path: input.source.clone(),
                source: HelperSource::Bundled,
                note: Some(format!(
                    "Using bundled computer use helper; could not record the upgrade ({err})."
                )),
            };
        }
    };
    let mut kept: Option<String> = None;
    let mut moved_active_to_gen = false;
    if let Some(ref prev) = running {
        if let Err(err) = move_bundle(&active, &bundle_of(prev)) {
            return keep_active_if_current(
                ops,
                input,
                &app_name,
                active,
                Some(format!(
                    "Kept existing installed helper; could not archive previous generation ({err})."
                )),
            )
            .await;
        }
        kept = Some(prev.clone());
        moved_active_to_gen = true;
    } else if let Some(prev) = read_generation_link(&input.root, "previous")
        && prev != wanted
        && ops.satisfies(&bundle_of(&prev), &requirement).await
    {
        kept = Some(prev);
    }

    if let Err(err) = write_generation_link(&input.root, "previous", kept.as_deref()) {
        if moved_active_to_gen && let Some(ref prev) = kept {
            let _ = move_bundle(&bundle_of(prev), &active);
        }
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not update previous link ({err})."
            )),
        };
    }

    if let Err(err) = move_bundle(&staged, &active) {
        // Restore previous active generation so we never leave the fixed path empty.
        if moved_active_to_gen && let Some(ref prev) = kept {
            let _ = move_bundle(&bundle_of(prev), &active);
            return keep_active_if_current(
                ops,
                input,
                &app_name,
                active,
                Some(format!(
                    "Kept existing installed helper; atomic swap failed ({err})."
                )),
            )
            .await;
        }
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; atomic swap failed ({err})."
            )),
        };
    }

    if let Err(err) = ops.probe(&active, &input.bundle_id).await {
        if let Some(ref prev) = kept {
            if move_bundle(&active, &bundle_of(&wanted)).is_ok()
                && move_bundle(&bundle_of(prev), &active).is_ok()
            {
                return HelperInstallResult::Found {
                    path: active,
                    source: HelperSource::Installed,
                    note: Some(format!(
                        "The updated helper failed its health check ({err}), so GOAT rolled back to the previous helper."
                    )),
                };
            }
        }
        super::upgrade_journal::remove_failed_fresh_install(&active);
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Removed the new helper after its health check failed ({err}); using the bundled helper."
            )),
        };
    }

    // Drop staging dir now and prune any obsolete generation directories other than `kept`.
    drop(_staging_guard);
    if let Ok(entries) = std::fs::read_dir(&generations) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let keep = kept
                .as_deref()
                .is_some_and(|k| OsStr::new(k) == name.as_os_str());
            // A sibling installer may still be filling `.staging-*`. Never delete those here.
            if name.to_string_lossy().starts_with(".staging-") {
                continue;
            }
            if !keep {
                let path = entry.path();
                if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir()) {
                    let _ = std::fs::remove_dir_all(&path);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    // 5. Grant-loss rollback: if the new generation lost a grant that `kept` still holds (and
    // `kept` carries the same driver and answers hello), roll back and mark `wanted` rejected.
    if let Some(ref prev) = kept {
        let after = ops.grants(&active, &input.bundle_id).await;
        let needs_prev_check = !after.as_ref().is_some_and(|g| g.complete());
        let before = if needs_prev_check {
            ops.grants(&bundle_of(prev), &input.bundle_id).await
        } else {
            None
        };
        if let Some(before) = before
            && lost_grant(before, after)
            && ops.same_driver(&input.source, &bundle_of(prev)).await
            && ops.probe(&bundle_of(prev), &input.bundle_id).await.is_ok()
        {
            // Re-check cross-process peer locks before rolling back `active`: a peer may have
            // started using `active` while the post-swap grant probes were running (`DF-106`).
            if let Some(holder) = check_peer_lock() {
                return HelperInstallResult::Found {
                    path: active,
                    source: HelperSource::Installed,
                    note: Some(deferred_by_peer_note(&app_name, &holder)),
                };
            }
            match move_bundle(&active, &bundle_of(&wanted)) {
                Ok(()) => match move_bundle(&bundle_of(prev), &active) {
                    Ok(()) => {
                        let _ = std::fs::remove_dir_all(generations.join(prev));
                        let _ = write_generation_link(&input.root, "previous", Some(&wanted));
                        let _ = write_generation_link(&input.root, "rejected", Some(&wanted));
                        return HelperInstallResult::Found {
                            path: active,
                            source: HelperSource::Installed,
                            note: Some(
                                "The updated GOAT Computer Use helper lost an Accessibility or Screen Recording grant the previous one holds, so GOAT rolled back to the previous helper."
                                    .into(),
                            ),
                        };
                    }
                    Err(err) => {
                        // Restore the newly staged helper back to `active` so `active` is never
                        // left missing after a partial rollback failure.
                        if move_bundle(&bundle_of(&wanted), &active).is_ok() {
                            return HelperInstallResult::Found {
                                path: active,
                                source: HelperSource::Installed,
                                note: Some(format!(
                                    "Could not restore previous GOAT Computer Use helper ({err}); kept the updated helper active."
                                )),
                            };
                        }
                        return HelperInstallResult::Found {
                            path: input.source.clone(),
                            source: HelperSource::Bundled,
                            note: Some(format!(
                                "Rollback failed ({err}) and the active helper could not be restored; fell back to the bundled helper."
                            )),
                        };
                    }
                },
                Err(err) => {
                    return HelperInstallResult::Found {
                        path: active,
                        source: HelperSource::Installed,
                        note: Some(format!(
                            "Could not move updated GOAT Computer Use helper aside for rollback ({err}); kept the updated helper active."
                        )),
                    };
                }
            }
        }
    }

    // Safe upgrade cleanup: remove stale legacy `GOAT Computer Use.app` if distinct from `app_name`.
    if app_name != LEGACY_MANAGED_HELPER_APP_NAME {
        let _ = cleanup_legacy_managed_helper(&input.root, busy_now(), ops);
    }

    let _ = write_generation_link(&input.root, "rejected", None);
    let mut final_note = gatekeeper_note;
    if let Some(version) = source_version
        && let Err(err) = write_version_floor(&input.root, &version)
    {
        let note = format!("Could not update helper version floor: {err}");
        final_note = Some(match final_note {
            Some(existing) => format!("{existing}; {note}"),
            None => note,
        });
    }
    HelperInstallResult::Found {
        path: active,
        source: HelperSource::Installed,
        note: final_note,
    }
}
