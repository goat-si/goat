//! Genuine multi-process OS restart regression tests for durable cloud auth markers (`M1-B`).
//!
//! All child test invocations scrub inherited host identity variables (`GOAT_CLOUD_AUTH_STATE_DIR`,
//! `XDG_STATE_HOME`, `HOME`, `LOCALAPPDATA`, `TMPDIR`) before applying test-only overrides and
//! assert an explicit phase completion receipt on stdout so `--exact` filters can never silently
//! execute zero tests.

use crate::cloud_auth_ffi::tests::{MockDpopBridge, SENTINEL_ACCESS};
use crate::cloud_auth_ffi::{
    CloudAuthManagerHandle, FfiCloudAuthError, FfiCloudSessionState, FfiCloudTokensInput,
    default_cloud_auth_config,
};
use crate::dpop_signer_ffi::DpopSignerBridge;
use crate::secret_store_ffi::{FfiSecretStoreError, SecretStoreBridge};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type HookFn = Box<dyn FnMut() + Send>;

struct FileBackedSecretBridge {
    path: PathBuf,
    locked: Arc<AtomicBool>,
    on_set_after_write: Mutex<Option<HookFn>>,
}

impl FileBackedSecretBridge {
    fn new(path: PathBuf, locked: Arc<AtomicBool>) -> Self {
        Self {
            path,
            locked,
            on_set_after_write: Mutex::new(None),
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
        if let Some(mut hook) = self.on_set_after_write.lock().unwrap().take() {
            hook();
        }
        Ok(())
    }

    fn delete_secret(&self, key: String) -> Result<(), FfiSecretStoreError> {
        if self.locked.load(Ordering::SeqCst) {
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
    .env_remove("GOAT_CLOUD_AUTH_STATE_DIR")
    .env_remove("XDG_STATE_HOME")
    .env_remove("HOME")
    .env_remove("LOCALAPPDATA")
    .env_remove("TMPDIR")
    .env("GOAT_M1B_PHASE", phase);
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

#[test]
fn genuine_process_restart_blocks_restore_under_default_cloud_auth_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state_dir = dir.path().join("state");
    let store_file = dir.path().join("store.json");
    let state_str = state_dir.to_str().unwrap();
    let store_str = store_file.to_str().unwrap();

    run_scrubbed_child(
        "sign_in_and_fail_revoke_locked",
        &[
            ("GOAT_CLOUD_AUTH_STATE_DIR", state_str),
            ("GOAT_M1B_STORE_FILE", store_str),
        ],
    );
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
fn default_config_fails_closed_without_stable_state_dir_instead_of_using_tmpdir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tmp_str = dir.path().to_str().unwrap();
    run_scrubbed_child("no_state_env_fails_closed", &[("TMPDIR", tmp_str)]);
}

#[cfg(unix)]
#[test]
fn sign_in_double_failure_retains_durable_marker_and_blocks_cold_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state_dir = dir.path().join("state");
    let store_file = dir.path().join("store.json");
    let state_str = state_dir.to_str().unwrap();
    let store_str = store_file.to_str().unwrap();

    run_scrubbed_child(
        "sign_in_double_failure_marker_and_locked_rollback",
        &[
            ("GOAT_CLOUD_AUTH_STATE_DIR", state_str),
            ("GOAT_M1B_STORE_FILE", store_str),
        ],
    );
    // Restore state_dir accessibility to simulate a fresh process after transient FS/store outage.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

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
            ));
            let err = CloudAuthManagerHandle::new(dummy, signer, default_cloud_auth_config())
                .err()
                .expect("must fail closed when no stable state dir env is configured");
            assert!(matches!(err, FfiCloudAuthError::InvalidInput { .. }));
        }
        "sign_in_and_fail_revoke_locked" => {
            let store_path = PathBuf::from(std::env::var("GOAT_M1B_STORE_FILE").unwrap());
            let locked = Arc::new(AtomicBool::new(false));
            let store = Arc::new(FileBackedSecretBridge::new(store_path, Arc::clone(&locked)));
            let mgr =
                CloudAuthManagerHandle::new(store, signer, default_cloud_auth_config()).unwrap();
            mgr.sign_in(
                FfiCloudTokensInput::new(
                    "acct-proc".into(),
                    SENTINEL_ACCESS.into(),
                    None,
                    300_000,
                    None,
                ),
                1_000,
            )
            .unwrap();
            locked.store(true, Ordering::SeqCst);
            assert!(matches!(
                mgr.mark_revoked(),
                Err(FfiCloudAuthError::SecretStoreLocked { .. })
            ));
        }
        "sign_in_double_failure_marker_and_locked_rollback" => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let store_path = PathBuf::from(std::env::var("GOAT_M1B_STORE_FILE").unwrap());
                let state_dir = PathBuf::from(std::env::var("GOAT_CLOUD_AUTH_STATE_DIR").unwrap());
                let locked = Arc::new(AtomicBool::new(false));
                let store = Arc::new(FileBackedSecretBridge::new(store_path, Arc::clone(&locked)));
                let mgr = CloudAuthManagerHandle::new(
                    Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
                    signer,
                    default_cloud_auth_config(),
                )
                .unwrap();
                mgr.sign_in(
                    FfiCloudTokensInput::new(
                        "acct-A".into(),
                        "goat_at_A".into(),
                        None,
                        200_000,
                        None,
                    ),
                    1_000,
                )
                .unwrap();

                // After set_secret(B) writes B, make state_dir inaccessible AND lock store so both
                // marker finalization AND rollback delete fail simultaneously!
                let dir_for_hook = state_dir.clone();
                let locked_for_hook = Arc::clone(&locked);
                *store.on_set_after_write.lock().unwrap() = Some(Box::new(move || {
                    std::fs::set_permissions(&dir_for_hook, std::fs::Permissions::from_mode(0o000))
                        .unwrap();
                    locked_for_hook.store(true, Ordering::SeqCst);
                }));
                let res = mgr.sign_in(
                    FfiCloudTokensInput::new(
                        "acct-B".into(),
                        "goat_at_B".into(),
                        None,
                        300_000,
                        None,
                    ),
                    2_000,
                );
                assert!(
                    matches!(res, Err(FfiCloudAuthError::SecretStoreLocked { .. })),
                    "rollback lock failure must be surfaced explicitly, got {res:?}"
                );
                assert_eq!(
                    mgr.session_state(2_001).unwrap(),
                    FfiCloudSessionState::SignedOut
                );
            }
        }
        "cold_restart_restore_blocked" => {
            let store_path = PathBuf::from(std::env::var("GOAT_M1B_STORE_FILE").unwrap());
            let store = Arc::new(FileBackedSecretBridge::new(
                store_path,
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
