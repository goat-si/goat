//! Contract replay for [WireBackend] (tests only): a fixture's `rpc.params` carry the helper's
//! `credential` object; it becomes the admitted credential and the rest is the native RPC.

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

/// Run one fixture against `make(origin)`'s backend through [WireBackend::rpc].
pub(in super::super) async fn run_wire_fixture<P, F>(
    fixture: &ContractFixture,
    make: F,
) -> Result<(), String>
where
    P: WireProvider,
    F: FnOnce(&str) -> WireBackend<P>,
{
    let method = fixture.rpc.method.clone();
    run_contract(fixture, TOKEN, |target: ReplayTarget| async move {
        let backend = make(&target.origin);
        let credential = admitted_from(&target.params)?;
        let mut params = target.params.clone();
        if let Some(object) = params.as_object_mut() {
            object.remove("credential");
        }
        let mut answer = backend.rpc(&method, params, &credential).await?;
        normalize_synced_at(&mut answer);
        Ok(answer)
    })
    .await
    .map(|_| ())
}
