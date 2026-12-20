use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use goat2_client_core::{
    DpopSigner, DpopSignerError, ES256_COMPACT_SIGNATURE_LEN, SecretStore, SecretStoreError,
};
use goat2_client_ffi::{
    DpopSignerBridge, DpopSignerBridgeAdapter, FfiDpopPublicJwk, FfiDpopSignerError,
    FfiSecretStoreError, SecretStoreBridge, SecretStoreBridgeAdapter, cache_shell_ffi,
    cloud_auth_ffi, composer_outbox_ffi, core_platform_ffi, domains_mvp_ffi, domains_parity_ffi,
    markdown_ffi, native_client_ffi, notifications_ffi, rpc_ffi, supervisor_ffi,
    thread_session_ffi, workspace_ffi,
};

const SENTINEL_SECRET: &str = "SENTINEL_TOP_SECRET_VALUE_99123";

#[derive(Default)]
struct MemoryBridge {
    values: Mutex<HashMap<String, String>>,
    fail_with: Mutex<Option<FfiSecretStoreError>>,
    should_panic: Mutex<bool>,
}

impl SecretStoreBridge for MemoryBridge {
    fn get_secret(&self, key: String) -> Result<Option<String>, FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("panic leaked {SENTINEL_SECRET}");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.values.lock().unwrap().get(&key).cloned())
    }

    fn set_secret(&self, key: String, value: String) -> Result<(), FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("panic leaked {SENTINEL_SECRET}");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        self.values.lock().unwrap().insert(key, value);
        Ok(())
    }

    fn delete_secret(&self, key: String) -> Result<(), FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("panic leaked {SENTINEL_SECRET}");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        self.values.lock().unwrap().remove(&key);
        Ok(())
    }
}

struct FakeDpopSigner {
    jwk: Mutex<FfiDpopPublicJwk>,
    signature: Mutex<Vec<u8>>,
    fail_with: Mutex<Option<FfiDpopSignerError>>,
    should_panic: Mutex<bool>,
}

impl Default for FakeDpopSigner {
    fn default() -> Self {
        Self {
            jwk: Mutex::new(FfiDpopPublicJwk {
                kty: "EC".into(),
                crv: "P-256".into(),
                x: "f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU".into(),
                y: "x_FEzRu9m36HLN_tue659LNpXW6pCyStikYjKIWI5a0".into(),
            }),
            signature: Mutex::new(vec![0xAB; ES256_COMPACT_SIGNATURE_LEN]),
            fail_with: Mutex::new(None),
            should_panic: Mutex::new(false),
        }
    }
}

impl DpopSignerBridge for FakeDpopSigner {
    fn public_key_jwk(&self) -> Result<FfiDpopPublicJwk, FfiDpopSignerError> {
        if *self.should_panic.lock().unwrap() {
            panic!("panic leaked {SENTINEL_SECRET}");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.jwk.lock().unwrap().clone())
    }

    fn sign_es256(&self, _signing_input: Vec<u8>) -> Result<Vec<u8>, FfiDpopSignerError> {
        if *self.should_panic.lock().unwrap() {
            panic!("panic leaked {SENTINEL_SECRET}");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.signature.lock().unwrap().clone())
    }
}

#[test]
fn secret_store_bridge_adapter_round_trips_and_validates_keys() {
    let bridge = Arc::new(MemoryBridge::default());
    let adapter = SecretStoreBridgeAdapter::new(bridge);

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
fn secret_store_errors_and_panics_never_expose_foreign_exception_text() {
    let unexpected = FfiSecretStoreError::from(uniffi::UnexpectedUniFFICallbackError::new(
        format!("NSException containing {SENTINEL_SECRET}"),
    ));
    assert!(!unexpected.to_string().contains(SENTINEL_SECRET));

    let bridge = Arc::new(MemoryBridge::default());
    let adapter = SecretStoreBridgeAdapter::new(Arc::clone(&bridge) as Arc<dyn SecretStoreBridge>);

    for (ffi_err, check_variant) in [
        (
            FfiSecretStoreError::Locked {
                reason: format!("locked with {SENTINEL_SECRET}"),
            },
            (|e: &SecretStoreError| matches!(e, SecretStoreError::Locked { .. }))
                as fn(&SecretStoreError) -> bool,
        ),
        (
            FfiSecretStoreError::Unavailable {
                reason: format!("unavailable with {SENTINEL_SECRET}"),
            },
            |e: &SecretStoreError| matches!(e, SecretStoreError::Unavailable { .. }),
        ),
        (
            FfiSecretStoreError::InvalidKey {
                reason: format!("bad key {SENTINEL_SECRET}"),
            },
            |e: &SecretStoreError| matches!(e, SecretStoreError::InvalidKey { .. }),
        ),
        (
            FfiSecretStoreError::Storage {
                reason: format!("storage {SENTINEL_SECRET}"),
            },
            |e: &SecretStoreError| matches!(e, SecretStoreError::Storage { .. }),
        ),
        (
            FfiSecretStoreError::Unexpected {
                reason: format!("unexpected {SENTINEL_SECRET}"),
            },
            |e: &SecretStoreError| matches!(e, SecretStoreError::Bridge { .. }),
        ),
    ] {
        *bridge.fail_with.lock().unwrap() = Some(ffi_err);
        let err = adapter
            .get_secret("goat.cloud.dpop-proof-key")
            .expect_err("expected error");
        assert!(check_variant(&err), "unexpected error variant: {err:?}");
        assert!(
            !err.to_string().contains(SENTINEL_SECRET),
            "SecretStoreError leaked foreign text: {err}"
        );
    }

    *bridge.fail_with.lock().unwrap() = None;
    *bridge.should_panic.lock().unwrap() = true;
    for err in [
        adapter.get_secret("k").unwrap_err(),
        adapter.set_secret("k", "v").unwrap_err(),
        adapter.delete_secret("k").unwrap_err(),
    ] {
        assert!(matches!(err, SecretStoreError::Bridge { .. }));
        assert!(!err.to_string().contains(SENTINEL_SECRET));
    }
}

#[test]
fn dpop_signer_bridge_validates_jwk_signature_len_and_redacts_foreign_errors() {
    let unexpected = FfiDpopSignerError::from(uniffi::UnexpectedUniFFICallbackError::new(format!(
        "CryptoKit error containing {SENTINEL_SECRET}"
    )));
    assert!(!unexpected.to_string().contains(SENTINEL_SECRET));

    let bridge = Arc::new(FakeDpopSigner::default());
    let adapter = DpopSignerBridgeAdapter::new(Arc::clone(&bridge) as Arc<dyn DpopSignerBridge>);

    let jwk = adapter.public_key_jwk().expect("valid JWK");
    assert_eq!(jwk.kty, "EC");
    assert_eq!(jwk.crv, "P-256");

    let sig = adapter.sign_es256(b"hdr.payload").expect("valid signature");
    assert_eq!(sig.len(), ES256_COMPACT_SIGNATURE_LEN);

    // Reject empty signing input.
    assert!(matches!(
        adapter.sign_es256(b""),
        Err(DpopSignerError::SigningFailed { .. })
    ));

    // Reject non-64-byte signature (e.g. unnormalized ASN.1 DER or truncated bytes).
    *bridge.signature.lock().unwrap() = vec![0x30; 70];
    assert!(matches!(
        adapter.sign_es256(b"hdr.payload"),
        Err(DpopSignerError::SigningFailed { .. })
    ));
    *bridge.signature.lock().unwrap() = vec![0xAB; ES256_COMPACT_SIGNATURE_LEN];

    // Reject non-P-256 JWK and malformed or wrong-length coordinates.
    bridge.jwk.lock().unwrap().crv = "Ed25519".into();
    assert!(matches!(
        adapter.public_key_jwk(),
        Err(DpopSignerError::InvalidPublicKey { .. })
    ));
    bridge.jwk.lock().unwrap().crv = "P-256".into();

    let saved_x = bridge.jwk.lock().unwrap().x.clone();
    for bad_x in [
        "",
        "not*base64url",
        "AAAA",
        "f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU=",
    ] {
        bridge.jwk.lock().unwrap().x = bad_x.into();
        assert!(
            matches!(
                adapter.public_key_jwk(),
                Err(DpopSignerError::InvalidPublicKey { .. })
            ),
            "expected invalid coordinate rejection for {bad_x:?}"
        );
    }
    bridge.jwk.lock().unwrap().x = saved_x;

    // Redact arbitrary foreign error text and panics.
    *bridge.fail_with.lock().unwrap() = Some(FfiDpopSignerError::SigningFailed {
        reason: format!("private key {SENTINEL_SECRET}"),
    });
    let err = adapter.sign_es256(b"hdr.payload").unwrap_err();
    assert!(!err.to_string().contains(SENTINEL_SECRET));

    *bridge.fail_with.lock().unwrap() = None;
    *bridge.should_panic.lock().unwrap() = true;
    let panic_err = adapter.sign_es256(b"hdr.payload").unwrap_err();
    assert!(matches!(panic_err, DpopSignerError::Bridge { .. }));
    assert!(!panic_err.to_string().contains(SENTINEL_SECRET));
}

#[test]
fn markdown_ffi_seam_enforces_blocked_link_schemes() {
    const {
        assert!(markdown_ffi::MARKDOWN_MAX_NESTING > 0);
    }
    assert!(matches!(
        markdown_ffi::classify_markdown_link("javascript:alert(1)"),
        markdown_ffi::MarkdownLinkTarget::Blocked {
            reason: markdown_ffi::MarkdownLinkBlockedReason::DangerousScheme,
            ..
        }
    ));
    assert!(matches!(
        markdown_ffi::classify_markdown_link("data:text/html,<script>alert(1)</script>"),
        markdown_ffi::MarkdownLinkTarget::Blocked {
            reason: markdown_ffi::MarkdownLinkBlockedReason::DangerousScheme,
            ..
        }
    ));
    assert!(matches!(
        markdown_ffi::classify_markdown_link("vbscript:msgbox(1)"),
        markdown_ffi::MarkdownLinkTarget::Blocked {
            reason: markdown_ffi::MarkdownLinkBlockedReason::DangerousScheme,
            ..
        }
    ));
    assert!(matches!(
        markdown_ffi::classify_markdown_link("https://goat.si/docs"),
        markdown_ffi::MarkdownLinkTarget::Web { .. }
    ));
}

#[test]
fn m1_shared_foreign_traits_export_synchronously_to_swift_and_kotlin() {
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
        "public protocol DpopSignerBridge: AnyObject, Sendable",
        "func publicKeyJwk() throws  -> FfiDpopPublicJwk",
        "func signEs256(signingInput: Data) throws  -> Data",
        "public struct FfiDpopPublicJwk",
        "FfiConverterTypeFfiDpopSignerError_lift",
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
        "public interface DpopSignerBridge",
        "data class FfiDpopPublicJwk",
        "sealed class FfiDpopSignerException",
        "@Throws(FfiDpopSignerException::class)override fun `publicKeyJwk`(): FfiDpopPublicJwk",
        "@Throws(FfiDpopSignerException::class)override fun `signEs256`(`signingInput`: kotlin.ByteArray): kotlin.ByteArray",
    ] {
        assert!(kotlin.contains(symbol), "Kotlin bindings lack {symbol:?}");
    }
    assert!(!kotlin.contains("suspend fun"));
}

#[test]
fn megazord_pub_modules_register_all_twelve_m1_lanes_without_glob_collisions() {
    assert_eq!(supervisor_ffi::MAX_ACTIVE_MOBILE_SOCKETS, 2);
    assert_eq!(rpc_ffi::DEFAULT_RPC_TIMEOUT_MS, 30_000);
    assert_eq!(rpc_ffi::WS_CLOSE_REVOKED, 4401);
    assert_eq!(thread_session_ffi::DEFAULT_STREAM_COALESCE_MS, 48);
    assert_eq!(thread_session_ffi::OFFSCREEN_BACKPRESSURE_MS, 250);
    assert_eq!(cache_shell_ffi::CONVERSATION_SCHEMA_VERSION, 3);
    assert_eq!(cache_shell_ffi::SHELL_STORE_FILENAME, "shell-store.sqlite");

    // Touch all remaining lane modules by type name to guarantee every module stays wired.
    let _ = (
        std::any::type_name::<cloud_auth_ffi::CloudAuthError>(),
        std::any::type_name::<workspace_ffi::WorkspaceError>(),
        std::any::type_name::<composer_outbox_ffi::ComposerError>(),
        std::any::type_name::<composer_outbox_ffi::OutboxDeliveryError>(),
        std::any::type_name::<domains_mvp_ffi::DiffReadError>(),
        std::any::type_name::<domains_mvp_ffi::TerminalDomainError>(),
        std::any::type_name::<domains_parity_ffi::PullRequestDomainError>(),
        std::any::type_name::<core_platform_ffi::DeepLinkError>(),
        std::any::type_name::<notifications_ffi::NotificationError>(),
        std::any::type_name::<native_client_ffi::NativeClientHandle>(),
        std::any::type_name::<native_client_ffi::FfiBoundaryMetrics>(),
    );
}
