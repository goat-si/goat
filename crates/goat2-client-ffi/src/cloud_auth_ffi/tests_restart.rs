//! Genuine multi-process OS restart regression tests for positive-commit WAL records (`M1-B`).
//!
//! All child processes run with `env_clear()` plus minimal platform loader variables (`PATH`,
//! `LD_LIBRARY_PATH`, `DYLD_LIBRARY_PATH`, `SYSTEMROOT`) and explicit test-only overrides, and
//! assert a phase-specific `M1B_PHASE_DONE:{phase}` completion receipt on stdout.

use crate::cloud_auth_ffi::marker::{FAIL_NEXT_DIR_SYNC, FAIL_RECORD_WRITES};
use crate::cloud_auth_ffi::tests::{MockDpopBridge, SENTINEL_ACCESS};
use crate::cloud_auth_ffi::{
    CloudAuthManagerHandle, FfiCloudAuthError, FfiCloudSessionState, FfiCloudTokensInput,
    FfiRefreshStartOutcome, FfiRefreshTicket, default_cloud_auth_config,
};
use crate::dpop_signer_ffi::DpopSignerBridge;
use crate::secret_store_ffi::{FfiSecretStoreError, SecretStoreBridge};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type HookFn = Box<dyn FnMut() -> Result<(), FfiSecretStoreError> + Send>;

struct FileBackedSecretBridge {
    path: PathBuf,
    locked: Arc<AtomicBool>,
    lock_delete_only: Arc<AtomicBool>,
    after_set_hook: Mutex<Option<HookFn>>,
}

impl FileBackedSecretBridge {
    fn new(path: PathBuf, locked: Arc<AtomicBool>, lock_delete_only: Arc<AtomicBool>) -> Self {
        Self {
            path,
            locked,
            lock_delete_only,
            after_set_hook: Mutex::new(None),
        }
    }

    fn read_map(&self) -> BTreeMap<String, String> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn write_map(&self, map: &BTreeMap<String, String>) -> Result<(), FfiSecretStoreError> {
        let json = serde_json::to_string(map).map_err(|_| FfiSecretStoreError::Storage {
            reason: "encode failed".into(),
        })?;
        std::fs::write(&self.path, json).map_err(|_| FfiSecretStoreError::Storage {
            reason: "write failed".into(),
        })
    }
}

impl SecretStoreBridge for FileBackedSecretBridge {
    fn get_secret(&self, key: String) -> Result<Option<String>, FfiSecretStoreError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(FfiSecretStoreError::Locked {
                reason: "locked".into(),
            });
        }
        Ok(self.read_map().get(&key).cloned())
    }

    fn set_secret(&self, key: String, value: String) -> Result<(), FfiSecretStoreError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(FfiSecretStoreError::Locked {
                reason: "locked".into(),
            });
        }
        let mut map = self.read_map();
        map.insert(key, value);
        self.write_map(&map)?;
        if let Some(mut hook) = self.after_set_hook.lock().unwrap().take() {
            hook()?;
        }
        Ok(())
    }

    fn delete_secret(&self, key: String) -> Result<(), FfiSecretStoreError> {
        if self.locked.load(Ordering::SeqCst) || self.lock_delete_only.load(Ordering::SeqCst) {
            return Err(FfiSecretStoreError::Locked {
                reason: "locked".into(),
            });
        }
        let mut map = self.read_map();
        map.remove(&key);
        self.write_map(&map)
    }
}

fn run_scrubbed_child(phase: &str, extra_envs: &[(&str, &str)]) {
    let exe = std::env::current_exe().expect("current_exe");
    let mut cmd = std::process::Command::new(&exe);
    cmd.args([
        "--exact",
        "cloud_auth_ffi::tests_restart::process_restart_child_probe",
        "--nocapture",
    ])
    .env_clear();
    for key in ["PATH", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH", "SYSTEMROOT"] {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("GOAT_M1B_PHASE", phase);
    for (k, v) in extra_envs {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn child test process");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "phase {phase} failed: stdout={stdout} stderr={stderr}"
    );
    let receipt = format!("M1B_PHASE_DONE:{phase}");
    assert!(
        stdout.contains(&receipt),
        "phase {phase} missing completion receipt `{receipt}`: stdout={stdout}"
    );
}

fn run_restart_blocked_then_clear(state_str: &str, store_str: &str) {
    run_scrubbed_child(
        "cold_restart_restore_blocked",
        &[
            ("GOAT_CLOUD_AUTH_STATE_DIR", state_str),
            ("GOAT_M1B_STORE_FILE", store_str),
        ],
    );
    run_scrubbed_child(
        "cold_restart_retry_revoke_and_clear",
        &[
            ("GOAT_CLOUD_AUTH_STATE_DIR", state_str),
            ("GOAT_M1B_STORE_FILE", store_str),
        ],
    );
}

#[test]
fn genuine_process_restart_blocks_restore_under_default_cloud_auth_config() {
    for phase in [
        "sign_in_and_fail_revoke_locked",
        "revoke_write_blocked_and_locked_still_revokes_commit",
        "revoke_write_blocked_sync_fail_and_locked_surfaces_durability_error",
        "legacy_untagged_bundle_migrates_before_activate_and_blocks_restart_after_failed_revoke",
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let state_dir = dir.path().join("state");
        let store_file = dir.path().join("store.json");
        let state_str = state_dir.to_str().unwrap();
        let store_str = store_file.to_str().unwrap();

        run_scrubbed_child(
            phase,
            &[
                ("GOAT_CLOUD_AUTH_STATE_DIR", state_str),
                ("GOAT_M1B_STORE_FILE", store_str),
            ],
        );
        run_restart_blocked_then_clear(state_str, store_str);
    }
}

#[test]
fn default_config_fails_closed_without_stable_state_dir_instead_of_using_tmpdir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tmp_str = dir.path().to_str().unwrap();
    run_scrubbed_child("no_state_env_fails_closed", &[("TMPDIR", tmp_str)]);
}

#[test]
fn indeterminate_write_error_panic_and_prior_wipe_all_block_cold_restart() {
    for phase in [
        "sign_in_error_after_write",
        "sign_in_panic_after_write",
        "sign_in_after_prior_wipe_error_after_write",
        "refresh_error_after_write",
        "refresh_panic_after_write",
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let state_dir = dir.path().join("state");
        let store_file = dir.path().join("store.json");
        let state_str = state_dir.to_str().unwrap();
        let store_str = store_file.to_str().unwrap();

        run_scrubbed_child(
            phase,
            &[
                ("GOAT_CLOUD_AUTH_STATE_DIR", state_str),
                ("GOAT_M1B_STORE_FILE", store_str),
            ],
        );
        run_restart_blocked_then_clear(state_str, store_str);
    }
}

#[cfg(unix)]
#[test]
fn sign_in_and_refresh_commit_failures_with_write_block_sync_fail_and_locked_rollback_block_restart()
 {
    use std::os::unix::fs::PermissionsExt;
    for phase in [
        "sign_in_dir_0000_and_locked_rollback",
        "sign_in_dir_0300_and_locked_rollback",
        "sign_in_commit_write_blocked_and_locked_rollback",
        "sign_in_commit_sync_fail_and_locked_rollback",
        "refresh_commit_write_blocked_and_locked_rollback",
        "refresh_commit_sync_fail_and_locked_rollback",
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let state_dir = dir.path().join("state");
        let store_file = dir.path().join("store.json");
        let state_str = state_dir.to_str().unwrap();
        let store_str = store_file.to_str().unwrap();

        run_scrubbed_child(
            phase,
            &[
                ("GOAT_CLOUD_AUTH_STATE_DIR", state_str),
                ("GOAT_M1B_STORE_FILE", store_str),
            ],
        );
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        run_restart_blocked_then_clear(state_str, store_str);
    }
}

#[test]
fn process_restart_child_probe() {
    let Ok(phase) = std::env::var("GOAT_M1B_PHASE") else {
        return;
    };
    let signer: Arc<dyn DpopSignerBridge> = Arc::new(MockDpopBridge::default());

    match phase.as_str() {
        "no_state_env_fails_closed" => {
            let dummy = Arc::new(FileBackedSecretBridge::new(
                PathBuf::from("/nonexistent"),
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            ));
            let err = CloudAuthManagerHandle::new(dummy, signer, default_cloud_auth_config())
                .err()
                .expect("must fail closed when no stable state dir env is configured");
            assert!(matches!(err, FfiCloudAuthError::InvalidInput { .. }));
        }
        "sign_in_and_fail_revoke_locked" => {
            let (mgr, _store, locked, _lock_del) = setup_signed_in_child("acct-proc", signer);
            locked.store(true, Ordering::SeqCst);
            assert!(matches!(
                mgr.mark_revoked(),
                Err(FfiCloudAuthError::SecretStoreLocked { .. })
            ));
        }
        "revoke_write_blocked_and_locked_still_revokes_commit" => {
            let (mgr, _store, locked, _lock_del) = setup_signed_in_child("acct-proc", signer);
            FAIL_RECORD_WRITES.store(true, Ordering::SeqCst);
            locked.store(true, Ordering::SeqCst);
            assert!(matches!(
                mgr.mark_revoked(),
                Err(FfiCloudAuthError::SecretStoreLocked { .. })
            ));
            FAIL_RECORD_WRITES.store(false, Ordering::SeqCst);
        }
        "revoke_write_blocked_sync_fail_and_locked_surfaces_durability_error" => {
            let (mgr, _store, locked, _lock_del) = setup_signed_in_child("acct-proc", signer);
            FAIL_RECORD_WRITES.store(true, Ordering::SeqCst);
            FAIL_NEXT_DIR_SYNC.store(true, Ordering::SeqCst);
            locked.store(true, Ordering::SeqCst);
            let res = mgr.mark_revoked();
            FAIL_RECORD_WRITES.store(false, Ordering::SeqCst);
            assert!(
                matches!(
                    res,
                    Err(FfiCloudAuthError::SecretStoreFailed { ref reason })
                        if reason.contains("durably revoke")
                ),
                "must surface durable revocation failure instead of masking behind Locked, got {res:?}"
            );
            assert_eq!(
                mgr.session_state(2_000).unwrap(),
                FfiCloudSessionState::Revoked
            );
        }
        "legacy_untagged_bundle_migrates_before_activate_and_blocks_restart_after_failed_revoke" => {
            let store_path = PathBuf::from(std::env::var("GOAT_M1B_STORE_FILE").unwrap());
            let locked = Arc::new(AtomicBool::new(false));
            let lock_del = Arc::new(AtomicBool::new(false));
            let store = Arc::new(FileBackedSecretBridge::new(
                store_path,
                Arc::clone(&locked),
                Arc::clone(&lock_del),
            ));
            // Seed a legacy untagged bundle via core TokenVault::save_session with no state record.
            let adapter = crate::secret_store_ffi::SecretStoreBridgeAdapter::new(
                Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
            );
            goat2_client_core::cloud_auth::TokenVault::save_session(
                &adapter,
                &goat2_client_core::cloud_auth::StoredCloudTokens {
                    account_id: "acct-legacy".into(),
                    access_token: zeroize::Zeroizing::new(SENTINEL_ACCESS.into()),
                    refresh_token: None,
                    expires_at_ms: 300_000,
                    dpop_thumbprint: None,
                },
            )
            .unwrap();

            let mgr = CloudAuthManagerHandle::new(
                Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
                signer,
                default_cloud_auth_config(),
            )
            .unwrap();
            let restored = mgr
                .restore_session(1_000)
                .unwrap()
                .expect("eligible legacy bundle migrates and activates");
            assert_eq!(restored.account_id, "acct-legacy");

            // Now simulate RLIMIT_FSIZE=0 + locked delete_secret on mark_revoked:
            // because restore migrated the legacy bundle to a tagged commit, zero-alloc unlink
            // destroys positive commit evidence and cold restart MUST fail closed with Conflict!
            FAIL_RECORD_WRITES.store(true, Ordering::SeqCst);
            locked.store(true, Ordering::SeqCst);
            let res = mgr.mark_revoked();
            FAIL_RECORD_WRITES.store(false, Ordering::SeqCst);
            assert!(matches!(
                res,
                Err(FfiCloudAuthError::SecretStoreLocked { .. })
            ));
            assert_eq!(
                mgr.session_state(2_000).unwrap(),
                FfiCloudSessionState::Revoked
            );
        }
        "sign_in_error_after_write"
        | "sign_in_panic_after_write"
        | "sign_in_after_prior_wipe_error_after_write" => {
            let (mgr, store, locked, lock_del) = setup_signed_in_child("acct-A", signer);
            let with_prior_wipe = phase == "sign_in_after_prior_wipe_error_after_write";
            if with_prior_wipe {
                locked.store(true, Ordering::SeqCst);
                assert!(mgr.mark_revoked().is_err());
                locked.store(false, Ordering::SeqCst);
            }
            let should_panic = phase == "sign_in_panic_after_write";
            let lock_del_hook = Arc::clone(&lock_del);
            *store.after_set_hook.lock().unwrap() = Some(Box::new(move || {
                lock_del_hook.store(true, Ordering::SeqCst);
                if should_panic {
                    panic!("foreign panic after persisting B");
                }
                Err(FfiSecretStoreError::Storage {
                    reason: "error after persisting B".into(),
                })
            }));
            let res = mgr.sign_in(
                FfiCloudTokensInput::new("acct-B".into(), "goat_at_B".into(), None, 300_000, None),
                2_000,
            );
            assert!(res.is_err());
            let expected = if with_prior_wipe {
                FfiCloudSessionState::Revoked
            } else {
                FfiCloudSessionState::SignedOut
            };
            assert_eq!(mgr.session_state(2_001).unwrap(), expected);
        }
        "refresh_error_after_write" | "refresh_panic_after_write" => {
            let (mgr, store, _locked, lock_del) = setup_signed_in_child("acct-A", signer);
            let ticket = start_refresh(&mgr);
            let should_panic = phase == "refresh_panic_after_write";
            let lock_del_hook = Arc::clone(&lock_del);
            *store.after_set_hook.lock().unwrap() = Some(Box::new(move || {
                lock_del_hook.store(true, Ordering::SeqCst);
                if should_panic {
                    panic!("foreign panic after persisting refresh v2");
                }
                Err(FfiSecretStoreError::Storage {
                    reason: "error after persisting refresh v2".into(),
                })
            }));
            let res = mgr.commit_refresh(
                ticket,
                FfiCloudTokensInput::new("acct-A".into(), "goat_at_v2".into(), None, 500_000, None),
                180_001,
            );
            assert!(res.is_err());
            assert_eq!(
                mgr.session_state(180_002).unwrap(),
                FfiCloudSessionState::SignedOut
            );
        }
        #[cfg(unix)]
        "sign_in_dir_0000_and_locked_rollback"
        | "sign_in_dir_0300_and_locked_rollback"
        | "sign_in_commit_write_blocked_and_locked_rollback"
        | "sign_in_commit_sync_fail_and_locked_rollback"
        | "refresh_commit_write_blocked_and_locked_rollback"
        | "refresh_commit_sync_fail_and_locked_rollback" => {
            use std::os::unix::fs::PermissionsExt;

            let (mgr, store, locked, _lock_del) = setup_signed_in_child("acct-A", signer);
            let is_refresh = phase.starts_with("refresh_");
            let ticket = is_refresh.then(|| start_refresh(&mgr));
            let state_dir = PathBuf::from(std::env::var("GOAT_CLOUD_AUTH_STATE_DIR").unwrap());
            let locked_hook = Arc::clone(&locked);
            let mode_phase = phase.clone();
            *store.after_set_hook.lock().unwrap() = Some(Box::new(move || {
                match mode_phase.as_str() {
                    "sign_in_dir_0000_and_locked_rollback" => {
                        std::fs::set_permissions(
                            &state_dir,
                            std::fs::Permissions::from_mode(0o000),
                        )
                        .unwrap();
                    }
                    "sign_in_dir_0300_and_locked_rollback" => {
                        std::fs::set_permissions(
                            &state_dir,
                            std::fs::Permissions::from_mode(0o300),
                        )
                        .unwrap();
                    }
                    "sign_in_commit_write_blocked_and_locked_rollback"
                    | "refresh_commit_write_blocked_and_locked_rollback" => {
                        FAIL_RECORD_WRITES.store(true, Ordering::SeqCst);
                    }
                    "sign_in_commit_sync_fail_and_locked_rollback"
                    | "refresh_commit_sync_fail_and_locked_rollback" => {
                        FAIL_NEXT_DIR_SYNC.store(true, Ordering::SeqCst);
                    }
                    _ => unreachable!(),
                }
                locked_hook.store(true, Ordering::SeqCst);
                Ok(())
            }));
            let res = if let Some(t) = ticket {
                mgr.commit_refresh(
                    t,
                    FfiCloudTokensInput::new(
                        "acct-A".into(),
                        "goat_at_v2".into(),
                        None,
                        500_000,
                        None,
                    ),
                    180_001,
                )
            } else {
                mgr.sign_in(
                    FfiCloudTokensInput::new(
                        "acct-B".into(),
                        "goat_at_B".into(),
                        None,
                        300_000,
                        None,
                    ),
                    2_000,
                )
            };
            FAIL_RECORD_WRITES.store(false, Ordering::SeqCst);
            assert!(
                matches!(res, Err(FfiCloudAuthError::SecretStoreLocked { .. })),
                "rollback lock failure must be surfaced explicitly, got {res:?}"
            );
            assert_eq!(
                mgr.session_state(180_002).unwrap(),
                FfiCloudSessionState::SignedOut
            );
        }
        "cold_restart_restore_blocked" => {
            let store_path = PathBuf::from(std::env::var("GOAT_M1B_STORE_FILE").unwrap());
            let store = Arc::new(FileBackedSecretBridge::new(
                store_path,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            ));
            let mgr =
                CloudAuthManagerHandle::new(store, signer, default_cloud_auth_config()).unwrap();
            assert!(matches!(
                mgr.restore_session(2_000),
                Err(FfiCloudAuthError::Conflict { .. })
            ));
        }
        "cold_restart_retry_revoke_and_clear" => {
            let store_path = PathBuf::from(std::env::var("GOAT_M1B_STORE_FILE").unwrap());
            let store = Arc::new(FileBackedSecretBridge::new(
                store_path,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            ));
            let mgr =
                CloudAuthManagerHandle::new(store, signer, default_cloud_auth_config()).unwrap();
            mgr.mark_revoked().unwrap();
            assert!(mgr.restore_session(3_000).unwrap().is_none());
        }
        other => panic!("unexpected phase: {other}"),
    }
    println!("M1B_PHASE_DONE:{phase}");
}

fn start_refresh(mgr: &CloudAuthManagerHandle) -> FfiRefreshTicket {
    match mgr.begin_refresh(180_000, true).unwrap() {
        FfiRefreshStartOutcome::Proceed {
            session_generation,
            refresh_epoch,
        } => FfiRefreshTicket {
            session_generation,
            refresh_epoch,
        },
        other => panic!("expected Proceed, got {other:?}"),
    }
}

fn setup_signed_in_child(
    account: &str,
    signer: Arc<dyn DpopSignerBridge>,
) -> (
    Arc<CloudAuthManagerHandle>,
    Arc<FileBackedSecretBridge>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
) {
    let store_path = PathBuf::from(std::env::var("GOAT_M1B_STORE_FILE").unwrap());
    let locked = Arc::new(AtomicBool::new(false));
    let lock_delete_only = Arc::new(AtomicBool::new(false));
    let store = Arc::new(FileBackedSecretBridge::new(
        store_path,
        Arc::clone(&locked),
        Arc::clone(&lock_delete_only),
    ));
    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        signer,
        default_cloud_auth_config(),
    )
    .unwrap();
    mgr.sign_in(
        FfiCloudTokensInput::new(account.into(), SENTINEL_ACCESS.into(), None, 200_000, None),
        1_000,
    )
    .unwrap();
    (mgr, store, locked, lock_delete_only)
}
