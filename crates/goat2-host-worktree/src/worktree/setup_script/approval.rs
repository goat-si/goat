//! Approving, seeding, syncing and verifying setup script and repository hook digests.

use super::*;

/// Namespaced approval key stored inside `ApprovedScriptDigests` for a repository hook.
pub fn hook_approval_key(hook_name: &str) -> String {
    format!("hook:{hook_name}")
}

pub(super) fn is_hook_approval_key(key: &str) -> bool {
    key.starts_with("hook:")
}

/// Approves a project's setup script (hashing command metadata plus any local relative script
/// files in `worktree`) and persists it to `<data_dir>/approved-setup-scripts.json`.
pub fn approve_project_setup_script(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
    script: &ProjectScriptSpec,
) -> Result<String, ScriptDigestError> {
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    let digest = approved.approve_project_script(project_root, worktree, script)?;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(digest)
}

/// Approves a repository git hook (such as `"post-checkout"`) scoped to `project_root` and
/// persists its SHA-256 digest to `<data_dir>/approved-setup-scripts.json`.
pub fn approve_project_worktree_hook(
    data_dir: &Path,
    project_root: &Path,
    hook_name: &str,
    hook_path: &Path,
) -> Result<String, ScriptDigestError> {
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    let digest = approved.approve_project_hook(project_root, hook_name, hook_path)?;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(digest)
}

/// Why a person's approval from a refusal card was not recorded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShownApprovalError {
    /// The digest the client sent is not a SHA-256 hex digest.
    #[error("The approval does not name a SHA-256 digest.")]
    InvalidDigest,
    /// The project no longer selects a script or hook to approve.
    #[error("There is nothing to approve for this project any more.")]
    NothingToApprove,
    /// The script or hook changed after the card showed it; nothing was approved.
    #[error(
        "The script changed after it was shown (now sha256:{actual}); review it again before approving."
    )]
    Changed { actual: String },
    #[error("{0}")]
    Store(ScriptDigestError),
}

pub(super) fn persist_project_digest(
    data_dir: &Path,
    project_root: &Path,
    key: String,
    digest: &str,
) -> Result<(), ShownApprovalError> {
    let mut approved =
        ApprovedScriptDigests::load_from_data_dir(data_dir).map_err(ShownApprovalError::Store)?;
    approved.approve_project_digest(project_root, key, digest.to_owned());
    approved.save_to_data_dir(data_dir).map_err(|err| {
        ShownApprovalError::Store(ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })
    })
}

pub(super) fn shown_digest(expected: &str) -> Result<String, ShownApprovalError> {
    let expected = expected.trim().to_ascii_lowercase();
    if is_valid_sha256_hex(&expected) {
        Ok(expected)
    } else {
        Err(ShownApprovalError::InvalidDigest)
    }
}

/// Records a person's approval of the setup script a refusal card showed (`expected_digest`).
///
/// The script `worktree` selects now is hashed again (command plus referenced local files) under
/// the repository-action policy lock; only when that digest still equals what the person saw is
/// it stored, so a script changed after the card was drawn is never approved by that click.
///
/// Must ONLY be called from the person-authenticated `approve_worktree_script` WS frame (never
/// from agent/bot MCP paths or a forwarded peer command).
pub fn approve_shown_setup_script(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
    expected_digest: &str,
) -> Result<String, ShownApprovalError> {
    let expected = shown_digest(expected_digest)?;
    let _policy = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let (script, _) = match select_project_setup(data_dir, project_root, worktree) {
        Ok(Some(selected)) => selected,
        Ok(None) => return Err(ShownApprovalError::NothingToApprove),
        Err(e) if repository_action_is_disabled(&e) => {
            return Err(ShownApprovalError::NothingToApprove);
        }
        Err(e) => {
            return Err(ShownApprovalError::Store(
                ScriptDigestError::StoreUnreadable {
                    detail: e.to_string(),
                },
            ));
        }
    };
    let actual =
        compute_script_sha256_in_worktree(&script, worktree).map_err(ShownApprovalError::Store)?;
    if actual != expected {
        return Err(ShownApprovalError::Changed { actual });
    }
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    persist_project_digest(data_dir, project_root, script.name.clone(), &actual)?;
    Ok(actual)
}

/// Records a person's approval of the repository hook a refusal card showed (`expected_digest`),
/// under the same key and project identity [`ApprovedScriptDigests::expected_project_hook_digest`]
/// reads (`hook:<name>` for `repo_root`). The hook file is hashed again first; a hook changed
/// after the card was drawn is not approved.
///
/// Must ONLY be called from the person-authenticated `approve_worktree_script` WS frame.
pub fn approve_shown_worktree_hook(
    data_dir: &Path,
    repo_root: &Path,
    hook_name: &str,
    hook_path: &Path,
    expected_digest: &str,
) -> Result<String, ShownApprovalError> {
    let expected = shown_digest(expected_digest)?;
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let actual = compute_file_sha256(hook_path).map_err(|err| {
        ShownApprovalError::Store(ScriptDigestError::StoreUnreadable {
            detail: format!("could not read hook {}: {err}", hook_path.display()),
        })
    })?;
    if actual != expected {
        return Err(ShownApprovalError::Changed { actual });
    }
    persist_project_digest(data_dir, repo_root, hook_approval_key(hook_name), &actual)?;
    Ok(actual)
}

pub(super) fn has_project_setup_script_approval_in_memory(
    approved: &ApprovedScriptDigests,
    project_root: &Path,
) -> bool {
    let key = project_root_key(project_root);
    approved
        .projects
        .get(&key)
        .is_some_and(|entries| entries.keys().any(|name| !is_hook_approval_key(name)))
}

pub(super) fn revoke_project_setup_scripts_in_memory(
    approved: &mut ApprovedScriptDigests,
    project_root: &Path,
) -> bool {
    let key = project_root_key(project_root);
    let Some(entries) = approved.projects.get_mut(&key) else {
        return false;
    };
    let before = entries.len();
    entries.retain(|name, _| is_hook_approval_key(name));
    let changed = entries.len() != before;
    if changed {
        approved.startup_seeded_empty = false;
    }
    if entries.is_empty() {
        approved.projects.remove(&key);
    }
    changed
}

/// Seeds a setup script approval for a newly created/opened project if no non-hook setup script
/// approval already exists for `project_root`.
///
/// Idempotent under retries/replays: once an approval exists for `project_root`, repeated calls
/// neither revoke it nor silently overwrite it with a tampered `goat.json`.
///
/// Must ONLY be called from person-authenticated UI paths (never from agent/bot MCP paths).
pub fn seed_project_setup_script_approval_if_unapproved(
    data_dir: &Path,
    project_root: &Path,
    scripts: &[goat2_contracts::ProjectScript],
) -> Result<Option<String>, ScriptDigestError> {
    let _policy = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let setup = if scripts.is_empty() {
        resolve_project_setup_with_source(data_dir, project_root, project_root)
            .map_err(|e| ScriptDigestError::StoreUnreadable {
                detail: e.to_string(),
            })?
            .and_then(|(script, file)| file.then_some(script))
    } else {
        project_scripts_setup_script(scripts)
    };
    let Some(setup) = setup else {
        return Ok(None);
    };
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    if has_project_setup_script_approval_in_memory(&approved, project_root) {
        return Ok(None);
    }
    let digest = approved.approve_project_script(project_root, project_root, &setup)?;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(Some(digest))
}

/// Replaces any existing non-hook setup script approvals for `project_root` with the SHA-256
/// digest of `script` (including any local relative script files in `worktree`) and persists it
/// to `<data_dir>/approved-setup-scripts.json`.
pub fn replace_project_setup_script_approval(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
    script: &ProjectScriptSpec,
) -> Result<String, ScriptDigestError> {
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    revoke_project_setup_scripts_in_memory(&mut approved, project_root);
    let digest = approved.approve_project_script(project_root, worktree, script)?;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(digest)
}

/// Synchronizes a person-configured project's setup script approval in
/// `<data_dir>/approved-setup-scripts.json` deterministically from `scripts` alone (never
/// flipping based on prior store state):
/// - When `scripts` is non-empty (stored scripts override `goat.json`, matching GOAT 1):
///   revokes stale non-hook setup script approvals for `project_root`, and approves the explicit
///   `runOnWorktreeCreate` script if present (or leaves revoked if none, since nothing will run).
/// - When `scripts` is empty (`scripts: []`): keeps an existing unchanged `goat.json` approval if
///   its current digest already matches `approved`; otherwise revokes stale setup script approvals
///   and leaves it unapproved (never silently approving an unapproved or agent-modified `goat.json`).
///
/// Must ONLY be called from person-authenticated UI paths (never from agent/bot MCP paths).
pub fn sync_project_setup_script_approval(
    data_dir: &Path,
    project_root: &Path,
    scripts: &[goat2_contracts::ProjectScript],
) -> Result<Option<String>, ScriptDigestError> {
    let _policy = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let file_setup = if scripts.is_empty() {
        resolve_project_setup_with_source(data_dir, project_root, project_root)
            .map_err(|e| ScriptDigestError::StoreUnreadable {
                detail: e.to_string(),
            })?
            .and_then(|(script, file)| file.then_some(script))
    } else {
        None
    };
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    if !scripts.is_empty() {
        let explicit_setup = project_scripts_setup_script(scripts);
        let revoked = revoke_project_setup_scripts_in_memory(&mut approved, project_root);
        let digest = match explicit_setup {
            Some(setup) => {
                Some(approved.approve_project_script(project_root, project_root, &setup)?)
            }
            None => None,
        };
        if revoked || digest.is_some() {
            approved.save_to_data_dir(data_dir).map_err(|err| {
                ScriptDigestError::StoreUnreadable {
                    detail: format!(
                        "could not persist {}: {err}",
                        data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
                    ),
                }
            })?;
        }
        return Ok(digest);
    }

    if let Some(goat_setup) = file_setup
        && let Ok(existing_digest) = verify_setup_script_digest_for_project(
            project_root,
            project_root,
            &goat_setup,
            &approved,
        )
    {
        let key = project_root_key(project_root);
        let mut trimmed = false;
        if let Some(entries) = approved.projects.get_mut(&key) {
            let before = entries.len();
            entries.retain(|name, _| is_hook_approval_key(name) || name == &goat_setup.name);
            trimmed = entries.len() != before;
        }
        if trimmed {
            approved.save_to_data_dir(data_dir).map_err(|err| {
                ScriptDigestError::StoreUnreadable {
                    detail: format!(
                        "could not persist {}: {err}",
                        data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
                    ),
                }
            })?;
        }
        return Ok(Some(existing_digest));
    }

    let revoked = revoke_project_setup_scripts_in_memory(&mut approved, project_root);
    if revoked {
        approved
            .save_to_data_dir(data_dir)
            .map_err(|err| ScriptDigestError::StoreUnreadable {
                detail: format!(
                    "could not persist {}: {err}",
                    data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
                ),
            })?;
    }
    Ok(None)
}

/// One-time startup migration:
/// - If `<data_dir>/approved-setup-scripts.json` does not exist yet, seeds approvals for all
///   already-persisted live projects in `projects.json` using the unified
///   [`resolve_setup_script`] resolution (`project.scripts` with `goat.json` fallback) and marks
///   `goat_json_seeded = true`.
/// - If `<data_dir>/approved-setup-scripts.json` already exists from a pre-hotfix build where
///   `goat_json_seeded` is `false`, performs a one-time backfill ONLY for live projects with empty
///   `project.scripts` and no existing setup-script approval (never overwriting an existing or
///   mismatched digest and never touching `project.scripts`), then marks `goat_json_seeded = true`.
/// - Once `goat_json_seeded` is `true`, returns `Ok(0)` immediately on every later restart so
///   Bot MCP callers can never get auto-approved across restarts.
pub fn seed_existing_project_approvals_once(
    data_dir: &Path,
    projects: &[goat2_contracts::Project],
) -> Result<usize, ScriptDigestError> {
    let _policy = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let (mut approved, upgrade_goat_json_only) =
        match ApprovedScriptDigests::load_from_data_dir_optional(data_dir)? {
            Some(existing) if existing.goat_json_seeded => return Ok(0),
            Some(existing) => (existing, true),
            None => (ApprovedScriptDigests::new(), false),
        };
    let mut seeded = 0usize;
    for project in projects {
        if project.deleted_at.is_some() || project.archived_at.is_some() {
            continue;
        }
        if project.scripts.is_empty() && project.repository_actions_enabled == Some(false) {
            continue;
        }
        let root = Path::new(project.workspace_root.as_str());
        if !root.is_dir() {
            continue;
        }
        if project.scripts.is_empty() {
            let current = resolve_project_setup_with_source(data_dir, root, root).map_err(|e| {
                ScriptDigestError::StoreUnreadable {
                    detail: e.to_string(),
                }
            })?;
            if !matches!(current, Some((_, true))) {
                continue;
            }
        }
        let setup = if upgrade_goat_json_only {
            if !project.scripts.is_empty()
                || has_project_setup_script_approval_in_memory(&approved, root)
            {
                continue;
            }
            goat_json_setup_script(root)
        } else {
            resolve_setup_script(&project.scripts, root)
        };
        let Some(setup) = setup else {
            continue;
        };
        if approved.approve_project_script(root, root, &setup).is_ok() {
            seeded += 1;
        }
    }
    // Always persist the store with `goat_json_seeded = true` (even when `seeded == 0`) so
    // neither the initial migration nor the one-time `goat.json` upgrade backfill can re-run on
    // later restarts or approve scripts written later by Bot MCP callers into `projects.json`.
    approved.goat_json_seeded = true;
    approved.startup_seeded_empty =
        !upgrade_goat_json_only && seeded == 0 && approved.entry_count() == 0;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(seeded)
}

/// Policy controlling where setup script SHA-256 approvals are loaded from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SetupScriptApproval {
    /// Load approvals from `<data_dir>/approved-setup-scripts.json`.
    ///
    /// A new worktree thread's preparation: enforces unless `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST` is
    /// `"0"` or `"false"` (its refusal card offers Approve & Run). When enforcing, missing
    /// approvals and corrupt or unreadable stores fail closed; when opted out, no digest check is
    /// performed, including for previously approved scripts.
    #[default]
    FromDataDir,
    /// Like [`Self::FromDataDir`] for a surface without the approval card (an agent's
    /// `worktree.handoff`): verifies only when `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST` is explicitly
    /// `"1"`/`"true"`, and gates the `post-checkout` hook only when that hook's variable is.
    FromDataDirOptIn,
    /// Load approvals from `<data_dir>/approved-setup-scripts.json` and always enforce
    /// fail-closed even when the approval file does not exist or the env var is disabled.
    StrictFromDataDir,
    /// Use an explicit in-memory approval set (always fail-closed for unapproved or modified scripts).
    Explicit(ApprovedScriptDigests),
}

/// Fail-closed SHA-256 verification of a project's worktree setup script (including referenced
/// local relative script files in `worktree`) against `approved`.
pub fn verify_setup_script_digest_for_project(
    project_root: &Path,
    worktree: &Path,
    script: &ProjectScriptSpec,
    approved: &ApprovedScriptDigests,
) -> Result<String, ScriptDigestError> {
    let actual = compute_script_sha256_in_worktree(script, worktree)?;
    let Some(expected) = approved.expected_project_digest(project_root, &script.name) else {
        return Err(ScriptDigestError::Unapproved {
            script_name: script.name.clone(),
            digest: actual,
        });
    };
    if !is_valid_sha256_hex(expected) {
        return Err(ScriptDigestError::StoreUnreadable {
            detail: format!("invalid approved digest for script \"{}\"", script.name),
        });
    }
    if expected.eq_ignore_ascii_case(&actual) {
        Ok(actual)
    } else {
        Err(ScriptDigestError::DigestMismatch {
            script_name: script.name.clone(),
            expected: expected.to_ascii_lowercase(),
            actual,
        })
    }
}

/// Fail-closed SHA-256 verification of a worktree setup script against `approved` (command-only).
pub fn verify_setup_script_digest(
    script: &ProjectScriptSpec,
    approved: &ApprovedScriptDigests,
) -> Result<String, ScriptDigestError> {
    let actual = compute_script_sha256(script);
    let Some(expected) = approved.expected_digest(&script.name) else {
        return Err(ScriptDigestError::Unapproved {
            script_name: script.name.clone(),
            digest: actual,
        });
    };
    if !is_valid_sha256_hex(expected) {
        return Err(ScriptDigestError::StoreUnreadable {
            detail: format!("invalid approved digest for script \"{}\"", script.name),
        });
    }
    if expected.eq_ignore_ascii_case(&actual) {
        Ok(actual)
    } else {
        Err(ScriptDigestError::DigestMismatch {
            script_name: script.name.clone(),
            expected: expected.to_ascii_lowercase(),
            actual,
        })
    }
}

/// Fail-closed SHA-256 verification of a hook or script file on disk against `expected_sha256`.
pub fn verify_hook_file_digest(
    hook_path: &Path,
    expected_sha256: &str,
) -> Result<String, ScriptDigestError> {
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&expected) {
        return Err(ScriptDigestError::StoreUnreadable {
            detail: format!(
                "expected SHA-256 digest for {} is malformed",
                hook_path.display()
            ),
        });
    }
    let actual =
        compute_file_sha256(hook_path).map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!("could not read hook {}: {err}", hook_path.display()),
        })?;
    if actual == expected {
        Ok(actual)
    } else {
        Err(ScriptDigestError::DigestMismatch {
            script_name: hook_path.display().to_string(),
            expected,
            actual,
        })
    }
}
