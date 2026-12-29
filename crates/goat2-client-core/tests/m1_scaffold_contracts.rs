use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use goat2_client_core::activity::{DEFAULT_STREAM_COALESCE_MS, OFFSCREEN_BACKPRESSURE_MS};
use goat2_client_core::cloud_auth::{CloudSessionMeta, CloudSessionState};
use goat2_client_core::composer::{ComposerDraft, ComposerDraftKey};
use goat2_client_core::contracts::{
    ClientSurface, DEFAULT_DRAIN_BATCH_BYTES, DpopPublicKeyJwk, ES256_COMPACT_SIGNATURE_LEN,
    RpcErrorPayload, RpcRequestSpec, RpcResponseEnvelope, SecretStore, SecretStoreError,
};
use goat2_client_core::domains::DomainKind;
use goat2_client_core::rpc::{DEFAULT_RPC_TIMEOUT_MS, WS_CLOSE_REVOKED};
use goat2_client_core::supervisor::{
    CatalogMachineSummary, MAX_ACTIVE_MOBILE_SOCKETS, MachineConnectionKind,
};
use zeroize::Zeroizing;

#[derive(Default)]
struct InMemorySecretStore {
    entries: Mutex<HashMap<String, String>>,
}

impl SecretStore for InMemorySecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, SecretStoreError> {
        let guard = self.entries.lock().map_err(|_| SecretStoreError::Storage {
            reason: "lock poisoned".into(),
        })?;
        Ok(guard.get(key).cloned().map(Zeroizing::new))
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), SecretStoreError> {
        let mut guard = self.entries.lock().map_err(|_| SecretStoreError::Storage {
            reason: "lock poisoned".into(),
        })?;
        guard.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), SecretStoreError> {
        let mut guard = self.entries.lock().map_err(|_| SecretStoreError::Storage {
            reason: "lock poisoned".into(),
        })?;
        guard.remove(key);
        Ok(())
    }
}

#[test]
fn m1_shared_constants_match_rfc_contracts() {
    assert_eq!(DEFAULT_DRAIN_BATCH_BYTES, 64 * 1024);
    assert_eq!(ES256_COMPACT_SIGNATURE_LEN, 64);
    assert_eq!(MAX_ACTIVE_MOBILE_SOCKETS, 2);
    assert_eq!(DEFAULT_RPC_TIMEOUT_MS, 30_000);
    assert_eq!(WS_CLOSE_REVOKED, 4401);
    assert_eq!(DEFAULT_STREAM_COALESCE_MS, 48);
    assert_eq!(OFFSCREEN_BACKPRESSURE_MS, 250);

    let jwk = DpopPublicKeyJwk {
        kty: "EC".into(),
        crv: "P-256".into(),
        x: "x".into(),
        y: "y".into(),
    };
    assert_eq!(
        serde_json::from_str::<DpopPublicKeyJwk>(&serde_json::to_string(&jwk).unwrap()).unwrap(),
        jwk
    );
}

#[test]
fn m1_secret_store_trait_is_object_safe_and_round_trips() {
    let store: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::default());
    assert_eq!(store.get_secret("goat.pen.machines").unwrap(), None);
    store
        .set_secret("goat.pen.machines", "[\"node-1\"]")
        .unwrap();
    let read = store.get_secret("goat.pen.machines").unwrap().unwrap();
    assert_eq!(read.as_str(), "[\"node-1\"]");
    store.delete_secret("goat.pen.machines").unwrap();
    assert_eq!(store.get_secret("goat.pen.machines").unwrap(), None);
}

#[test]
fn m1_core_contracts_serialize_deterministically() {
    let surface = ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-1".into(),
    };
    let surface_json = serde_json::to_string(&surface).unwrap();
    let decoded_surface: ClientSurface = serde_json::from_str(&surface_json).unwrap();
    assert_eq!(decoded_surface, surface);

    let req = RpcRequestSpec {
        environment_id: "env-1".into(),
        method: "threads.list".into(),
        params_json: "{}".into(),
        timeout_ms: Some(DEFAULT_RPC_TIMEOUT_MS),
    };
    let req_json = serde_json::to_string(&req).unwrap();
    assert_eq!(
        serde_json::from_str::<RpcRequestSpec>(&req_json).unwrap(),
        req
    );

    let resp = RpcResponseEnvelope {
        request_id: "req-1".into(),
        result_json: None,
        error: Some(RpcErrorPayload {
            code: -32000,
            message: "denied".into(),
            data_json: None,
        }),
    };
    let resp_json = serde_json::to_string(&resp).unwrap();
    assert_eq!(
        serde_json::from_str::<RpcResponseEnvelope>(&resp_json).unwrap(),
        resp
    );

    let summary = CatalogMachineSummary {
        environment_id: "env-1".into(),
        display_name: "mac-studio".into(),
        connection_kind: MachineConnectionKind::Pen,
        is_hub: true,
        last_seen_ms: Some(1_700_000_000_000),
    };
    let summary_json = serde_json::to_string(&summary).unwrap();
    assert_eq!(
        serde_json::from_str::<CatalogMachineSummary>(&summary_json).unwrap(),
        summary
    );

    let meta = CloudSessionMeta {
        account_id: "acct-1".into(),
        state: CloudSessionState::Authenticated,
        expires_at_ms: Some(1_700_000_100_000),
    };
    assert_eq!(
        serde_json::from_str::<CloudSessionMeta>(&serde_json::to_string(&meta).unwrap()).unwrap(),
        meta
    );

    let draft_key = ComposerDraftKey {
        environment_id: "env-1".into(),
        scope_id: "thr-1".into(),
    };
    let draft = ComposerDraft {
        text: "hello".into(),
        attachment_paths: vec!["t3-composer-attachments/a.png".into()],
        updated_at_ms: 42,
    };
    assert_eq!(
        serde_json::from_str::<ComposerDraftKey>(&serde_json::to_string(&draft_key).unwrap())
            .unwrap(),
        draft_key
    );
    assert_eq!(
        serde_json::from_str::<ComposerDraft>(&serde_json::to_string(&draft).unwrap()).unwrap(),
        draft
    );
}

#[test]
fn domain_kinds_serialize_to_distinct_values() {
    let unique: BTreeSet<String> = DomainKind::ALL
        .iter()
        .map(|kind| serde_json::to_string(kind).unwrap())
        .collect();
    assert_eq!(unique.len(), 9);
}
