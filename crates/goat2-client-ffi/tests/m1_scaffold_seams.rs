use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use goat2_client_core::{SecretStore, SecretStoreError};
use goat2_client_ffi::{
    CONVERSATION_SCHEMA_VERSION, DEFAULT_RPC_TIMEOUT_MS, DEFAULT_STREAM_COALESCE_MS,
    FfiSecretStoreError, MARKDOWN_MAX_NESTING, MAX_ACTIVE_MOBILE_SOCKETS,
    MarkdownLinkBlockedReason, MarkdownLinkTarget, OFFSCREEN_BACKPRESSURE_MS, SHELL_STORE_FILENAME,
    SecretStoreBridge, SecretStoreBridgeAdapter, WS_CLOSE_REVOKED, classify_markdown_link,
};

#[derive(Default)]
struct MemoryBridge {
    values: Mutex<HashMap<String, String>>,
    fail_with: Mutex<Option<FfiSecretStoreError>>,
    should_panic: Mutex<bool>,
}

impl SecretStoreBridge for MemoryBridge {
    fn get_secret(&self, key: String) -> Result<Option<String>, FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("simulated foreign callback panic");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.values.lock().unwrap().get(&key).cloned())
    }

    fn set_secret(&self, key: String, value: String) -> Result<(), FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("simulated foreign callback panic");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        self.values.lock().unwrap().insert(key, value);
        Ok(())
    }

    fn delete_secret(&self, key: String) -> Result<(), FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("simulated foreign callback panic");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        self.values.lock().unwrap().remove(&key);
        Ok(())
    }
}

#[test]
fn secret_store_bridge_adapter_round_trips_and_validates_keys() {
    let bridge = Arc::new(MemoryBridge::default());
    let adapter = SecretStoreBridgeAdapter::new(bridge);

    // Empty key fails before crossing FFI.
    assert!(matches!(
        adapter.get_secret(""),
        Err(SecretStoreError::InvalidKey { .. })
    ));
    assert!(matches!(
        adapter.set_secret("", "v"),
        Err(SecretStoreError::InvalidKey { .. })
    ));
    assert!(matches!(
        adapter.delete_secret(""),
        Err(SecretStoreError::InvalidKey { .. })
    ));

    assert_eq!(adapter.get_secret("goat.pen.machines").unwrap(), None);
    adapter
        .set_secret("goat.pen.machines", "[\"n1\"]")
        .expect("set_secret");
    let got = adapter
        .get_secret("goat.pen.machines")
        .expect("get_secret")
        .expect("some");
    assert_eq!(got.as_str(), "[\"n1\"]");
    adapter
        .delete_secret("goat.pen.machines")
        .expect("delete_secret");
    assert_eq!(adapter.get_secret("goat.pen.machines").unwrap(), None);
}

#[test]
fn secret_store_bridge_adapter_maps_errors_and_contains_panics() {
    let bridge = Arc::new(MemoryBridge::default());
    let adapter = SecretStoreBridgeAdapter::new(Arc::clone(&bridge) as Arc<dyn SecretStoreBridge>);

    *bridge.fail_with.lock().unwrap() = Some(FfiSecretStoreError::Locked {
        reason: "protected data unavailable".into(),
    });
    assert!(matches!(
        adapter.get_secret("goat.cloud.dpop-proof-key"),
        Err(SecretStoreError::Locked { .. })
    ));

    *bridge.fail_with.lock().unwrap() = Some(FfiSecretStoreError::Unavailable {
        reason: "keystore unavailable".into(),
    });
    assert!(matches!(
        adapter.set_secret("k", "v"),
        Err(SecretStoreError::Unavailable { .. })
    ));

    *bridge.fail_with.lock().unwrap() = None;
    *bridge.should_panic.lock().unwrap() = true;
    assert!(matches!(
        adapter.get_secret("k"),
        Err(SecretStoreError::Bridge { .. })
    ));
    assert!(matches!(
        adapter.set_secret("k", "v"),
        Err(SecretStoreError::Bridge { .. })
    ));
    assert!(matches!(
        adapter.delete_secret("k"),
        Err(SecretStoreError::Bridge { .. })
    ));
}

#[test]
fn markdown_ffi_seam_enforces_blocked_link_schemes() {
    const {
        assert!(MARKDOWN_MAX_NESTING > 0);
    }
    assert!(matches!(
        classify_markdown_link("javascript:alert(1)"),
        MarkdownLinkTarget::Blocked {
            reason: MarkdownLinkBlockedReason::DangerousScheme,
            ..
        }
    ));
    assert!(matches!(
        classify_markdown_link("data:text/html,<script>alert(1)</script>"),
        MarkdownLinkTarget::Blocked {
            reason: MarkdownLinkBlockedReason::DangerousScheme,
            ..
        }
    ));
    assert!(matches!(
        classify_markdown_link("vbscript:msgbox(1)"),
        MarkdownLinkTarget::Blocked {
            reason: MarkdownLinkBlockedReason::DangerousScheme,
            ..
        }
    ));
    assert!(matches!(
        classify_markdown_link("https://goat.si/docs"),
        MarkdownLinkTarget::Web { .. }
    ));
}

#[test]
fn secret_store_bridge_exports_synchronously_to_swift_and_kotlin() {
    let exe = std::env::current_exe().expect("test executable path");
    let deps = exe.parent().expect("deps folder");
    let lib_name = if cfg!(target_os = "macos") {
        "libgoat2_client_ffi.dylib"
    } else if cfg!(windows) {
        "goat2_client_ffi.dll"
    } else {
        "libgoat2_client_ffi.so"
    };
    let source = camino::Utf8PathBuf::from_path_buf(deps.join(lib_name)).expect("UTF-8 cdylib");
    let dir = tempfile::tempdir().expect("tempdir");
    let out = camino::Utf8PathBuf::from_path_buf(dir.path().to_owned()).expect("UTF-8 out");

    uniffi::generate(uniffi::GenerateOptions {
        languages: vec![
            uniffi::TargetLanguage::Swift,
            uniffi::TargetLanguage::Kotlin,
        ],
        source,
        out_dir: out.clone(),
        format: false,
        crate_filter: Some("goat2_client_ffi".to_owned()),
        metadata_no_deps: true,
        features: Vec::new(),
        all_features: false,
        no_default_features: false,
        target: None,
        config_override: None,
    })
    .expect("generate bindings");

    let swift = std::fs::read_to_string(out.join("GoatClientCore.swift")).expect("swift");
    for symbol in [
        "public protocol SecretStoreBridge: AnyObject, Sendable",
        "func getSecret(key: String) throws  -> String?",
        "func setSecret(key: String, value: String) throws",
        "func deleteSecret(key: String) throws",
        "FfiConverterTypeFfiSecretStoreError_lift",
        "FfiConverterTypeFfiSecretStoreError_lower",
    ] {
        assert!(swift.contains(symbol), "Swift bindings lack {symbol:?}");
    }
    assert!(!swift.contains(" async "));

    let kotlin =
        std::fs::read_to_string(out.join("expo/modules/goatpenrs/core/goat_client_core.kt"))
            .expect("kotlin");
    for symbol in [
        "public interface SecretStoreBridge",
        "sealed class FfiSecretStoreException",
        "@Throws(FfiSecretStoreException::class)override fun `getSecret`(`key`: kotlin.String): kotlin.String?",
        "@Throws(FfiSecretStoreException::class)override fun `setSecret`(`key`: kotlin.String, `value`: kotlin.String)",
        "@Throws(FfiSecretStoreException::class)override fun `deleteSecret`(`key`: kotlin.String)",
    ] {
        assert!(kotlin.contains(symbol), "Kotlin bindings lack {symbol:?}");
    }
    assert!(!kotlin.contains("suspend fun"));
}

#[test]
fn megazord_root_exposes_all_m1_seam_constants() {
    assert_eq!(MAX_ACTIVE_MOBILE_SOCKETS, 2);
    assert_eq!(DEFAULT_RPC_TIMEOUT_MS, 30_000);
    assert_eq!(WS_CLOSE_REVOKED, 4401);
    assert_eq!(DEFAULT_STREAM_COALESCE_MS, 48);
    assert_eq!(OFFSCREEN_BACKPRESSURE_MS, 250);
    assert_eq!(CONVERSATION_SCHEMA_VERSION, 1);
    assert_eq!(SHELL_STORE_FILENAME, "shell-store.sqlite");
}
