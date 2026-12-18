//! Two-phase durable WAL persistence and teardown helpers for [`CloudAuthManagerHandle`] (`M1-B`).
//!
//! Ensures every `sign_in` and `commit_refresh` write is staged behind a durable per-namespace
//! marker, treats `SecretStore::set_secret` errors/panics as indeterminate unless readback proves
//! storage strictly unchanged, and guarantees durable recovery evidence remains on disk if
//! finalization or rollback fails.

use crate::cloud_auth_ffi::marker::{
    StateMarkerKind, clear_state_marker, read_state_marker, write_state_marker,
};
use crate::cloud_auth_ffi::{CloudAuthManagerHandle, FfiCloudAuthError};
use goat2_client_core::cloud_auth::{StoredCloudTokens, TokenVault, VaultOpLease};

impl CloudAuthManagerHandle {
    /// Persist `core_tokens` behind a durable WAL marker (`PendingSignIn` or `PendingRefresh`).
    ///
    /// On any failure this method releases `lease` (cancelling when storage is proven unchanged, or
    /// invalidating live credentials + tickets and latching recovery otherwise) before returning
    /// `Err`. On `Ok(())`, `lease` remains held for the caller's in-memory commit step.
    pub(super) fn persist_tokens_with_wal(
        &self,
        lease: VaultOpLease,
        marker_kind: StateMarkerKind,
        allow_prior_marker: bool,
        core_tokens: &StoredCloudTokens,
    ) -> Result<(), FfiCloudAuthError> {
        let prior_marker = match read_state_marker(&self.marker_path, &self.vault_namespace) {
            Ok(prior) => prior,
            Err(err) => {
                self.cancel_lease_best_effort(lease);
                return Err(err);
            }
        };
        if !allow_prior_marker && prior_marker.is_some() {
            self.cancel_lease_best_effort(lease);
            return Err(FfiCloudAuthError::Conflict {
                reason: "pending credential operation must complete before refresh commit".into(),
            });
        }

        if let Err(err) = write_state_marker(&self.marker_path, &self.vault_namespace, marker_kind)
        {
            self.cancel_lease_best_effort(lease);
            return Err(err);
        }

        if let Err(save_err) = Self::catch_io(|| {
            TokenVault::save_session_for(
                self.secret_store.as_ref(),
                &self.vault_namespace,
                core_tokens,
            )
            .map_err(FfiCloudAuthError::from)
        }) {
            return Err(self.handle_indeterminate_write_error(lease, prior_marker, save_err));
        }

        if let Err(clear_err) = clear_state_marker(&self.marker_path, &self.vault_namespace) {
            let rollback_res = Self::catch_io(|| {
                TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                    .map_err(FfiCloudAuthError::from)
            });
            self.latch_recovery_best_effort(lease);
            return Err(match rollback_res {
                Ok(()) => clear_err,
                Err(FfiCloudAuthError::SecretStoreLocked { .. }) => {
                    FfiCloudAuthError::SecretStoreLocked {
                        reason:
                            "credential finalization and secret store rollback blocked while locked"
                                .into(),
                    }
                }
                Err(_) => FfiCloudAuthError::SecretStoreFailed {
                    reason: "credential finalization failed and secret store rollback failed"
                        .into(),
                },
            });
        }

        Ok(())
    }

    /// Handle a failed `set_secret` (reported error or contained panic) as indeterminate until
    /// readback confirms storage is strictly identical to live in-memory tokens.
    fn handle_indeterminate_write_error(
        &self,
        lease: VaultOpLease,
        prior_marker: Option<StateMarkerKind>,
        save_err: FfiCloudAuthError,
    ) -> FfiCloudAuthError {
        if let Some(prior) = prior_marker {
            let _ = write_state_marker(&self.marker_path, &self.vault_namespace, prior);
            self.cancel_lease_best_effort(lease);
            return save_err;
        }

        let readback = Self::catch_io(|| {
            TokenVault::load_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
        });
        let unchanged = match readback {
            Ok(observed) => self
                .with_session(|s| Ok(s.matches_live_tokens(&observed)))
                .unwrap_or(false),
            Err(_) => false,
        };

        if unchanged {
            if clear_state_marker(&self.marker_path, &self.vault_namespace).is_err() {
                self.latch_recovery_best_effort(lease);
                return FfiCloudAuthError::SecretStoreFailed {
                    reason: "credential write failed and transaction marker cleanup failed".into(),
                };
            }
            self.cancel_lease_best_effort(lease);
            return save_err;
        }

        // Indeterminate or mutated storage: retain durable WAL marker on disk, attempt rollback
        // wipe, invalidate live credentials & tickets, and latch recovery fail-closed.
        let rollback_res = Self::catch_io(|| {
            TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
        });
        self.latch_recovery_best_effort(lease);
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

    pub(super) fn run_teardown(&self, revoked: bool) -> Result<(), FfiCloudAuthError> {
        let lease = self.with_session(|s| {
            s.begin_teardown_op(revoked)
                .map_err(FfiCloudAuthError::from)
        })?;

        // Always attempt credential deletion even if marker creation fails, while surfacing any
        // error and retaining the failure latch so credentials never remain restorable.
        let marker_write_res = write_state_marker(
            &self.marker_path,
            &self.vault_namespace,
            StateMarkerKind::Wipe { revoked },
        );
        let wipe_res = Self::catch_io(|| {
            TokenVault::wipe_session_for(self.secret_store.as_ref(), &self.vault_namespace)
                .map_err(FfiCloudAuthError::from)
        });

        let final_res = match (marker_write_res, wipe_res) {
            (Ok(()), Ok(())) => clear_state_marker(&self.marker_path, &self.vault_namespace),
            (Err(marker_err), Ok(())) => Err(marker_err),
            (_, Err(wipe_err)) => Err(wipe_err),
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

    fn latch_recovery_best_effort(&self, lease: VaultOpLease) {
        let _ = self.with_session(|s| {
            s.fail_sign_in_and_latch_recovery(lease);
            Ok(())
        });
    }
}
