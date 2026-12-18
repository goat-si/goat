//! Positive-commit two-phase WAL persistence and teardown helpers for [`CloudAuthManagerHandle`] (`M1-B`).
//!
//! Crash-safety invariant:
//! - Every bundle persisted by `sign_in` or `commit_refresh` carries a unique CSPRNG `commit_id`.
//! - Restoration requires matching positive commit evidence (`StateRecord::Committed { commit_id }`).
//! - Therefore rollback safety NEVER relies on allocating or writing a new file after an I/O fault:
//!   - Failed/panicking `set_secret` calls ALWAYS run readback (even when a prior record exists)
//!     and invalidate live credentials unless storage is proven byte-for-byte unchanged.
//!   - Failed commit publication either fails pre-rename (old record does not match `commit_id`)
//!     or destroys the un-synced commit file via zero-allocation `unlink`.
//!   - Failed teardown `PendingWipe` publication revokes any prior `Committed` record via
//!     zero-allocation `unlink` before attempting `SecretStore` wipe.

use crate::cloud_auth_ffi::marker::{
    StateRecord, clear_state_record, generate_commit_id, preflight_trusted_state_dir,
    publish_state_record, read_state_record, revoke_commit_record_without_alloc,
};
use crate::cloud_auth_ffi::{CloudAuthManagerHandle, FfiCloudAuthError};
use goat2_client_core::cloud_auth::{StoredCloudTokens, TokenVault, VaultOpLease};

impl CloudAuthManagerHandle {
    /// Persist `core_tokens` tagged with a fresh CSPRNG `commit_id`, then publish positive commit
    /// evidence (`StateRecord::Committed { commit_id }`) as the single unambiguous commit point.
    ///
    /// On any failure this method releases `lease` before returning `Err`. On `Ok(())`, `lease`
    /// remains held for the caller's in-memory commit step.
    pub(super) fn persist_tokens_with_commit(
        &self,
        lease: VaultOpLease,
        allow_prior_wipe: bool,
        core_tokens: &StoredCloudTokens,
    ) -> Result<(), FfiCloudAuthError> {
        let prior_record = match read_state_record(&self.marker_path, &self.vault_namespace) {
            Ok(prior) => prior,
            Err(err) => {
                self.cancel_lease_best_effort(lease);
                return Err(err);
            }
        };
        if !allow_prior_wipe && matches!(prior_record, Some(StateRecord::PendingWipe { .. })) {
            self.cancel_lease_best_effort(lease);
            return Err(FfiCloudAuthError::Conflict {
                reason: "pending credential operation must complete before refresh commit".into(),
            });
        }

        if let Err(err) = preflight_trusted_state_dir(&self.marker_path) {
            self.cancel_lease_best_effort(lease);
            return Err(err);
        }

        let commit_id = match generate_commit_id() {
            Ok(id) => id,
            Err(err) => {
                self.cancel_lease_best_effort(lease);
                return Err(err);
            }
        };

        if let Err(save_err) = Self::catch_io(|| {
            TokenVault::save_session_with_commit(
                self.secret_store.as_ref(),
                &self.vault_namespace,
                core_tokens,
                Some(&commit_id),
            )
            .map_err(FfiCloudAuthError::from)
        }) {
            return Err(self.handle_indeterminate_write_error(lease, prior_record, save_err));
        }

        // Single unambiguous commit point: publish matching positive commit evidence.
        if let Err(commit_err) = publish_state_record(
            &self.marker_path,
            &self.vault_namespace,
            &StateRecord::Committed { commit_id },
        ) {
            let rollback_res = Self::catch_io(|| {
                TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                    .map_err(FfiCloudAuthError::from)
            });
            let prior_revoked = matches!(
                prior_record,
                Some(StateRecord::PendingWipe { revoked: true })
            );
            self.latch_recovery_best_effort(lease, prior_revoked);
            return Err(match rollback_res {
                Ok(()) => commit_err,
                Err(FfiCloudAuthError::SecretStoreLocked { .. }) => {
                    FfiCloudAuthError::SecretStoreLocked {
                        reason:
                            "credential commit publication and secret store rollback blocked while locked"
                                .into(),
                    }
                }
                Err(_) => FfiCloudAuthError::SecretStoreFailed {
                    reason:
                        "credential commit publication failed and secret store rollback failed"
                            .into(),
                },
            });
        }

        Ok(())
    }

    /// Always verify storage via readback on a failed `set_secret` (even if a prior record existed).
    /// Preserves live state ONLY when no `PendingWipe` was active and storage is proven strictly
    /// identical to both live tokens and prior positive commit evidence.
    fn handle_indeterminate_write_error(
        &self,
        lease: VaultOpLease,
        prior_record: Option<StateRecord>,
        save_err: FfiCloudAuthError,
    ) -> FfiCloudAuthError {
        let prior_wipe_revoked = match &prior_record {
            Some(StateRecord::PendingWipe { revoked }) => Some(*revoked),
            _ => None,
        };

        let readback = Self::catch_io(|| {
            TokenVault::load_session_with_commit(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
        });
        let unchanged = if prior_wipe_revoked.is_some() {
            false
        } else {
            match readback {
                Ok(observed) => {
                    let (observed_tokens, observed_tx) = match observed {
                        Some((tokens, tx)) => (Some(tokens), tx),
                        None => (None, None),
                    };
                    let tokens_match = self
                        .with_session(|s| Ok(s.matches_live_tokens(&observed_tokens)))
                        .unwrap_or(false);
                    let tx_matches = match (&observed_tokens, &observed_tx, &prior_record) {
                        (None, None, _) => true,
                        (
                            Some(_),
                            Some(obs_id),
                            Some(StateRecord::Committed { commit_id: prev_id }),
                        ) => obs_id == prev_id,
                        (Some(_), None, None) => true,
                        _ => false,
                    };
                    tokens_match && tx_matches
                }
                Err(_) => false,
            }
        };

        if unchanged {
            self.cancel_lease_best_effort(lease);
            return save_err;
        }

        // Indeterminate or mutated storage: positive commit evidence for the new bundle was NEVER
        // published (and any stricter PendingWipe remains intact). Attempt rollback wipe, drop live
        // credentials & tickets, and latch recovery.
        let rollback_res = Self::catch_io(|| {
            TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
        });
        self.latch_recovery_best_effort(lease, prior_wipe_revoked.unwrap_or(false));
        match rollback_res {
            Ok(()) => save_err,
            Err(FfiCloudAuthError::SecretStoreLocked { .. }) => {
                FfiCloudAuthError::SecretStoreLocked {
                    reason:
                        "credential write failed and secret store rollback blocked while locked"
                            .into(),
                }
            }
            Err(_) => FfiCloudAuthError::SecretStoreFailed {
                reason: "credential write failed and secret store rollback failed".into(),
            },
        }
    }

    /// Migrate an eligible legacy untagged bundle into the verified positive-commit format BEFORE
    /// activating it in memory, so no persistent untagged session can ever be activated without a
    /// durable zero-allocation revocation path.
    pub(super) fn migrate_legacy_bundle_before_activate(
        &self,
        lease: VaultOpLease,
        tokens: &StoredCloudTokens,
    ) -> Result<(), FfiCloudAuthError> {
        if let Err(err) = preflight_trusted_state_dir(&self.marker_path) {
            self.cancel_lease_best_effort(lease);
            return Err(err);
        }
        let commit_id = match generate_commit_id() {
            Ok(id) => id,
            Err(err) => {
                self.cancel_lease_best_effort(lease);
                return Err(err);
            }
        };
        if let Err(save_err) = Self::catch_io(|| {
            TokenVault::save_session_with_commit(
                self.secret_store.as_ref(),
                &self.vault_namespace,
                tokens,
                Some(&commit_id),
            )
            .map_err(FfiCloudAuthError::from)
        }) {
            let readback = Self::catch_io(|| {
                TokenVault::load_session_with_commit(
                    self.secret_store.as_ref(),
                    &self.vault_namespace,
                )
                .map_err(FfiCloudAuthError::from)
            });
            if matches!(readback, Ok(Some((ref obs, None))) if obs == tokens) {
                self.cancel_lease_best_effort(lease);
                return Err(save_err);
            }
            return Err(self.rollback_and_latch(lease, false, save_err, "credential write"));
        }
        if let Err(commit_err) = publish_state_record(
            &self.marker_path,
            &self.vault_namespace,
            &StateRecord::Committed { commit_id },
        ) {
            return Err(self.rollback_and_latch(
                lease,
                false,
                commit_err,
                "credential commit publication",
            ));
        }
        Ok(())
    }

    fn rollback_and_latch(
        &self,
        lease: VaultOpLease,
        preserve_revoked: bool,
        primary_err: FfiCloudAuthError,
        stage: &str,
    ) -> FfiCloudAuthError {
        let rollback_res = Self::catch_io(|| {
            TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
        });
        self.latch_recovery_best_effort(lease, preserve_revoked);
        match rollback_res {
            Ok(()) => primary_err,
            Err(FfiCloudAuthError::SecretStoreLocked { .. }) => {
                FfiCloudAuthError::SecretStoreLocked {
                    reason: format!("{stage} and secret store rollback blocked while locked"),
                }
            }
            Err(_) => FfiCloudAuthError::SecretStoreFailed {
                reason: format!("{stage} failed and secret store rollback failed"),
            },
        }
    }

    pub(super) fn run_teardown(&self, revoked: bool) -> Result<(), FfiCloudAuthError> {
        let lease = self.with_session(|s| {
            s.begin_teardown_op(revoked)
                .map_err(FfiCloudAuthError::from)
        })?;

        let marker_write_res = publish_state_record(
            &self.marker_path,
            &self.vault_namespace,
            &StateRecord::PendingWipe { revoked },
        );
        // Zero-allocation fallback (e.g. RLIMIT_FSIZE=0/ENOSPC): destroy positive commit
        // evidence and verify durable sync before relying on wipe outcome.
        let revoke_fallback_res = if marker_write_res.is_err() {
            revoke_commit_record_without_alloc(&self.marker_path, &self.vault_namespace)
        } else {
            Ok(())
        };

        let wipe_res = Self::catch_io(|| {
            TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
        });

        let final_res = match (marker_write_res, revoke_fallback_res, wipe_res) {
            (Ok(()), _, Ok(())) => clear_state_record(&self.marker_path, &self.vault_namespace),
            (Err(marker_err), Ok(()), Ok(())) => Err(marker_err),
            (Err(_), Err(_), Ok(())) => Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to persist wipe marker and durably revoke commit record".into(),
            }),
            (Err(_), Err(_), Err(_)) => Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to durably revoke commit record while secret store wipe failed"
                    .into(),
            }),
            (_, _, Err(wipe_err)) => Err(wipe_err),
        };

        let _ = self.with_session(|s| {
            s.finish_teardown_op(lease, final_res.is_ok());
            Ok(())
        });
        final_res
    }

    fn cancel_lease_best_effort(&self, lease: VaultOpLease) {
        let _ = self.with_session(|s| {
            s.cancel_vault_op(lease);
            Ok(())
        });
    }

    fn latch_recovery_best_effort(&self, lease: VaultOpLease, preserve_revoked: bool) {
        let _ = self.with_session(|s| {
            s.fail_sign_in_and_latch_recovery(lease);
            if preserve_revoked {
                let _ = s.latch_pending_wipe(true);
            }
            Ok(())
        });
    }
}
