//! Contract replay for [WireBackend] (tests only): a fixture's `rpc.params` carry the helper's
//! `credential` object; it becomes the admitted credential and the rest is the native RPC.
//!
//! Besides `{{token}}` and `{{origin}}` (filled by `native/replay.rs`), these fixtures may write
//! `{{host}}` for the loopback server's authority (`127.0.0.1:<port>`, the PR key's `host`): it is
//! filled into the params here, and an answer string equal to that authority is compared as
//! `{{host}}`. Wall-clock `syncedAt` stamps are compared as `{{syncedAt}}`.

use std::sync::Arc;

use serde_json::Value;

use super::super::super::replay::{ContractFixture, ReplayTarget, run_contract};
use super::{Admitted, WireBackend, WireProvider};
use crate::forge::{
    ForgeError,
    credentials::{CredentialMetadata, CredentialSnapshot, SecretKind},
};

/// The test token every Azure DevOps and Bitbucket fixture uses for `{{token}}`.
pub(in super::super) const TOKEN: &str = "replay-wire-token-CANARY";

/// A placeholder for the wall-clock `syncedAt` stamps the helper writes; fixtures store it.
pub(in super::super) const SYNCED_AT: &str = "{{syncedAt}}";
/// The loopback server's `host:port`.
pub(in super::super) const HOST: &str = "{{host}}";

/// `http://127.0.0.1:<port>` → `127.0.0.1:<port>`.
pub(in super::super) fn authority_of(origin: &str) -> String {
    origin
        .split_once("://")
        .map_or(origin, |(_, rest)| rest)
        .trim_end_matches('/')
        .to_owned()
}

/// Fill `{{host}}` inside every string of `value`.
pub(in super::super) fn fill_host(value: &mut Value, authority: &str) {
    match value {
        Value::String(text) if text.contains(HOST) => *text = text.replace(HOST, authority),
        Value::Array(items) => items.iter_mut().for_each(|item| fill_host(item, authority)),
        Value::Object(map) => map.values_mut().for_each(|item| fill_host(item, authority)),
        _ => {}
    }
}

/// Write every answer string that is exactly `authority` back as `{{host}}`.
pub(in super::super) fn unfill_host(value: &mut Value, authority: &str) {
    match value {
        Value::String(text) if text == authority => *text = HOST.to_owned(),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| unfill_host(item, authority)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| unfill_host(item, authority)),
        _ => {}
    }
}

/// The admitted credential a fixture's params describe.
pub(in super::super) fn admitted_from(params: &Value) -> Result<Admitted, ForgeError> {
    let credential = params.get("credential").ok_or(ForgeError::BadRequest)?;
    let text = |key: &str| {
        credential
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let secret_kind = match credential.get("secretKind").and_then(Value::as_str) {
        None => None,
        Some("accessToken") => Some(SecretKind::AccessToken),
        Some("apiToken") => Some(SecretKind::ApiToken),
        Some(_) => return Err(ForgeError::BadRequest),
    };
    let snapshot = CredentialSnapshot::external(
        CredentialMetadata {
            provider: text("provider").ok_or(ForgeError::BadRequest)?,
            origin: text("origin").ok_or(ForgeError::BadRequest)?,
            account: text("account"),
            secret_kind,
        },
        crate::secrets::SecretValue::new(text("value").ok_or(ForgeError::BadRequest)?),
    )
    .map_err(|_| ForgeError::BadRequest)?;
    let value = crate::secrets::SecretValue::new(text("value").unwrap_or_default());
    Ok(Admitted::new(snapshot.identity().clone(), value))
}

/// Replace every recent RFC 3339 `syncedAt` with [SYNCED_AT].
pub(in super::super) fn normalize_synced_at(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if key == "syncedAt"
                    && item
                        .as_str()
                        .is_some_and(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).is_ok())
                {
                    *item = Value::String(SYNCED_AT.to_owned());
                } else {
                    normalize_synced_at(item);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(normalize_synced_at),
        _ => {}
    }
}

/// A backend for replays: other providers' CLIs absent, as when the fixtures were recorded.
pub(in super::super) fn replay_backend<P: WireProvider>(provider: P) -> Arc<WireBackend<P>> {
    Arc::new(WireBackend::with_prober(
        Arc::new(provider),
        Arc::new(super::statuses::NoCli),
    ))
}

/// Run one fixture against `make(origin)`'s backend through [WireBackend::rpc].
pub(in super::super) async fn run_wire_fixture<P, F>(
    fixture: &ContractFixture,
    make: F,
) -> Result<(), String>
where
    P: WireProvider,
    F: FnOnce(&str) -> Arc<WireBackend<P>>,
{
    let method = fixture.rpc.method.clone();
    run_contract(fixture, TOKEN, |target: ReplayTarget| async move {
        let backend = make(&target.origin);
        let authority = authority_of(&target.origin);
        let mut params = target.params.clone();
        fill_host(&mut params, &authority);
        let credential = admitted_from(&params)?;
        if let Some(object) = params.as_object_mut() {
            object.remove("credential");
        }
        let mut answer = backend.rpc(&method, params, &credential).await?;
        normalize_synced_at(&mut answer);
        unfill_host(&mut answer, &authority);
        Ok(answer)
    })
    .await
    .map(|_| ())
}
