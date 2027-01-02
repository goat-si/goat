//! Moved to goat2-host-secrets (PART_HOT Wave 1a); `crate::secrets::...` and
//! `goat2_host::secrets::...` keep resolving. The test that opens a whole `Host` stays here.

pub use goat2_host_secrets::*;

#[cfg(all(test, unix))]
mod passkey_host_tests {
    use std::sync::Arc;

    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::{
        PasskeyAssertionRequest, PasskeyError, PasskeyPlatform, UserVerificationRequirement,
    };

    fn sample_challenge() -> String {
        URL_SAFE_NO_PAD.encode([0x42u8; 32])
    }

    #[tokio::test]
    async fn host_open_wires_default_passkey_backend_for_production_reachability() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (lane_store, _) = crate::store::LaneAStore::open(dir.path()).expect("store");
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
        let engine: Arc<dyn goat2_engine_api::EngineFactory> = Arc::new(
            crate::engine::fake::FakeEngine::new(crate::engine::fake::FakeScript::default()),
        );
        let stall = crate::stall::StallRecorder::open(dir.path()).expect("stall recorder");
        let opts = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "test-ui-token".to_owned(),
            dir.path().to_string_lossy().into_owned(),
        );
        let host = crate::core::Host::open(opts, store, engine, stall).expect("open host");
        let status = host.passkey_backend().status();
        assert_eq!(status.platform, PasskeyPlatform::current());
        assert!(status.requires_user_presence);
        let blocked_err = host
            .passkey_backend()
            .assert(PasskeyAssertionRequest {
                rp_id: "accounts.google.com".to_owned(),
                origin: "https://accounts.google.com".to_owned(),
                challenge_b64url: sample_challenge(),
                allow_credential_ids_b64url: Vec::new(),
                user_verification: UserVerificationRequirement::Preferred,
                timeout_ms: 15_000,
            })
            .await
            .expect_err("blocked IdP origin must fail closed through Host::passkey_backend()");
        #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
        assert!(matches!(blocked_err, PasskeyError::BlockedOrigin { .. }));
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        assert!(matches!(
            blocked_err,
            PasskeyError::UnsupportedPlatform { .. }
        ));
    }
}
