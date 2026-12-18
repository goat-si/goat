//! Genuine multi-process OS restart regression test under `default_cloud_auth_config()` (`M1-B`).

use crate::cloud_auth_ffi::tests::{MockDpopBridge, SENTINEL_ACCESS};
use crate::cloud_auth_ffi::{
    CloudAuthManagerHandle, FfiCloudAuthError, FfiCloudTokensInput, default_cloud_auth_config,
};
use crate::dpop_signer_ffi::DpopSignerBridge;
use crate::secret_store_ffi::{FfiSecretStoreError, SecretStoreBridge};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

struct FileBackedSecretBridge {
    path: PathBuf,
    locked: bool,
}

impl FileBackedSecretBridge {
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
        if self.locked {
            return Err(FfiSecretStoreError::Locked {
                reason: "locked".into(),
            });
        }
        Ok(self.read_map().get(&key).cloned())
    }

    fn set_secret(&self, key: String, value: String) -> Result<(), FfiSecretStoreError> {
        if self.locked {
            return Err(FfiSecretStoreError::Locked {
                reason: "locked".into(),
            });
        }
        let mut map = self.read_map();
        map.insert(key, value);
        self.write_map(&map)
    }

    fn delete_secret(&self, key: String) -> Result<(), FfiSecretStoreError> {
        if self.locked {
            return Err(FfiSecretStoreError::Locked {
                reason: "locked".into(),
            });
        }
        let mut map = self.read_map();
        map.remove(&key);
        self.write_map(&map)
    }
}

#[test]
fn genuine_process_restart_blocks_restore_under_default_cloud_auth_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state_dir = dir.path().join("state");
    let store_file = dir.path().join("store.json");
    let exe = std::env::current_exe().expect("current_exe");

    let run_phase = |phase: &str| {
        let out = std::process::Command::new(&exe)
            .args([
                "--exact",
                "cloud_auth_ffi::tests_restart::process_restart_child_probe",
                "--nocapture",
            ])
            .env("GOAT_CLOUD_AUTH_STATE_DIR", &state_dir)
            .env("GOAT_M1B_STORE_FILE", &store_file)
            .env("GOAT_M1B_PHASE", phase)
            .output()
            .expect("spawn child test process");
        assert!(
            out.status.success(),
            "phase {phase} failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_phase("sign_in_and_fail_revoke_locked");
    run_phase("cold_restart_restore_blocked");
    run_phase("cold_restart_retry_revoke_and_clear");
}

#[test]
fn process_restart_child_probe() {
    let Ok(phase) = std::env::var("GOAT_M1B_PHASE") else {
        return;
    };
    let store_path = PathBuf::from(std::env::var("GOAT_M1B_STORE_FILE").expect("store file env"));
    let signer: Arc<dyn DpopSignerBridge> = Arc::new(MockDpopBridge::default());

    match phase.as_str() {
        "sign_in_and_fail_revoke_locked" => {
            let unlocked: Arc<dyn SecretStoreBridge> = Arc::new(FileBackedSecretBridge {
                path: store_path.clone(),
                locked: false,
            });
            let mgr = CloudAuthManagerHandle::new(
                unlocked,
                Arc::clone(&signer),
                default_cloud_auth_config(),
            )
            .unwrap();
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

            let locked: Arc<dyn SecretStoreBridge> = Arc::new(FileBackedSecretBridge {
                path: store_path,
                locked: true,
            });
            let mgr_locked =
                CloudAuthManagerHandle::new(locked, signer, default_cloud_auth_config()).unwrap();
            assert!(matches!(
                mgr_locked.mark_revoked(),
                Err(FfiCloudAuthError::SecretStoreLocked { .. })
            ));
        }
        "cold_restart_restore_blocked" => {
            let unlocked: Arc<dyn SecretStoreBridge> = Arc::new(FileBackedSecretBridge {
                path: store_path,
                locked: false,
            });
            let mgr =
                CloudAuthManagerHandle::new(unlocked, signer, default_cloud_auth_config()).unwrap();
            assert!(matches!(
                mgr.restore_session(2_000),
                Err(FfiCloudAuthError::Conflict { .. })
            ));
        }
        "cold_restart_retry_revoke_and_clear" => {
            let unlocked: Arc<dyn SecretStoreBridge> = Arc::new(FileBackedSecretBridge {
                path: store_path,
                locked: false,
            });
            let mgr =
                CloudAuthManagerHandle::new(unlocked, signer, default_cloud_auth_config()).unwrap();
            mgr.mark_revoked().unwrap();
            assert!(mgr.restore_session(3_000).unwrap().is_none());
        }
        other => panic!("unexpected phase: {other}"),
    }
}
