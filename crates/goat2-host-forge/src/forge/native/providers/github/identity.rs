//! The admitted credential's GitHub account (v1 `captureVerifiedCredential`): `GET /user`, or the
//! GraphQL viewer when REST answers 403, cached for ten minutes per credential scope.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::transport::{Ctx, GhError, Graphql, Rest, fixed_failure};
use crate::forge::ForgeError;

const CACHE_MS: u64 = 10 * 60_000;
const MAX_ENTRIES: usize = 128;
const ROUTING_IDENTITY_VIEWER: &str =
    "query RoutingIdentityViewer{goatRateLimit:rateLimit{cost} viewer{databaseId login}}";

/// The account behind a credential: GitHub's numeric user id and login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RoutingIdentity {
    pub account_id: String,
    pub viewer: String,
    pub scopes: Option<String>,
}

#[derive(Default)]
pub(crate) struct IdentityCache {
    entries: std::sync::Mutex<HashMap<String, (u64, RoutingIdentity)>>,
    order: std::sync::Mutex<Vec<String>>,
    locks: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

fn identity_from(id: Option<&Value>, login: Option<&Value>) -> Result<RoutingIdentity, GhError> {
    let id = id
        .and_then(Value::as_u64)
        .filter(|id| *id > 0 && *id <= 9_007_199_254_740_991)
        .ok_or(GhError::Invalid)?;
    let login = login
        .and_then(Value::as_str)
        .filter(|login| !login.is_empty() && login.trim() == *login)
        .ok_or(GhError::Invalid)?;
    Ok(RoutingIdentity {
        account_id: id.to_string(),
        viewer: login.to_owned(),
        scopes: None,
    })
}

/// The routing identity; `fresh` skips the cache (a status probe checks the credential now).
pub(crate) async fn routing_identity(cx: &Ctx, fresh: bool) -> Result<RoutingIdentity, GhError> {
    routing_identity_interposed(cx, fresh, || async {}).await
}

pub(crate) async fn routing_identity_interposed<F, Fut>(
    cx: &Ctx,
    fresh: bool,
    before_fallback: F,
) -> Result<RoutingIdentity, GhError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let cache = cx.shared.extension::<IdentityCache>();
    let key = cx.scope().to_owned();
    let lock = {
        let mut locks = cache
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.entry(key.clone()).or_default().clone()
    };
    let _held = lock.lock().await;
    let now = cx.now();
    if !fresh
        && let Some((at, value)) = cache
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
        && now.saturating_sub(*at) < CACHE_MS
    {
        return Ok(value.clone());
    }
    let mut rest = Rest::get("getRoutingIdentity", "user");
    rest.allow_reserve = true;
    let identity = match cx.rest(rest).await {
        Ok(reply) => {
            let body = reply.json().ok_or(GhError::Invalid)?;
            let mut identity = identity_from(body.get("id"), body.get("login"))?;
            identity.scopes = reply
                .headers
                .get("x-oauth-scopes")
                .and_then(|s| s.to_str().ok())
                .map(str::to_owned);
            identity
        }
        Err(GhError::Failed { status: 403, .. }) => {
            before_fallback().await;
            let mut query = Graphql::new(
                "getRoutingIdentity",
                ROUTING_IDENTITY_VIEWER,
                "RoutingIdentityViewer",
                json!({}),
            );
            query.allow_reserve = true;
            let data = cx.graphql(query).await.map_err(|error| match error {
                GhError::Failed { .. } | GhError::NotFound { .. } => GhError::Invalid,
                other => other,
            })?;
            let viewer = data.get("viewer").ok_or(GhError::Invalid)?;
            identity_from(viewer.get("databaseId"), viewer.get("login"))?
        }
        Err(error) => return Err(error),
    };
    {
        let mut entries = cache
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut order = cache
            .order
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !entries.contains_key(&key) {
            if entries.len() >= MAX_ENTRIES && !order.is_empty() {
                let oldest = order.remove(0);
                entries.remove(&oldest);
            }
            order.push(key.clone());
        }
        entries.insert(key.clone(), (now, identity.clone()));
    }
    cache
        .locks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|_, lock| Arc::strong_count(lock) > 1);
    Ok(identity)
}

/// `pr.routing_identity`: `{accountId, viewer}` (helper: `read(pr.getRoutingIdentity(key))`).
pub(crate) async fn rpc_routing_identity(cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    let identity = routing_identity(cx, false)
        .await
        .map_err(|error| fixed_failure(&error))?;
    Ok(json!({"accountId": identity.account_id, "viewer": identity.viewer}))
}
