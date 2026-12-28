//! Public relay routes of webhooks (#6402): which address a relay serves for a webhook, and at which hub epoch this Hub
//! answers for it. The token is a routing credential, so SQLite holds only a reference into the file secret store.
//!
//! Routes have a table of their own: a routine save rewrites the endpoint row and leaves the route alone. When the
//! endpoint is deleted its route stays, marked removed, until the relay confirmed that it dropped it.

use std::collections::BTreeMap;

use goat2_contracts::public_webhook::{is_valid_public_webhook_token, normalize_webhook_host};
use tokio::sync::watch;

use super::*;

/// One webhook's public address on a relay.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicWebhookRoute {
    pub webhook_id: String,
    pub token: String,
    /// The host senders use, as the relay named it.
    pub host: String,
    pub hub_epoch: u64,
    pub max_body_bytes: u32,
    /// Whether the webhook may move to another Hub.
    pub portable: bool,
    /// Whether the relay may see and forward an Authorization header.
    pub forward_bearer: bool,
}

impl fmt::Debug for PublicWebhookRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PublicWebhookRoute")
            .field("webhook_id", &self.webhook_id)
            .field("host", &self.host)
            .field("hub_epoch", &self.hub_epoch)
            .finish_non_exhaustive()
    }
}

impl PublicWebhookRoute {
    /// The address a sender posts to, without a URL secret.
    pub fn address(&self) -> String {
        format!("https://{}/v1/hooks/{}", self.host, self.token)
    }
}

/// What a relay should be told about a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublicRouteTask {
    Register(PublicWebhookRoute),
    Revoke(PublicWebhookRoute),
}

/// The relays that serve public webhooks for this Hub right now: their host and largest body.
#[derive(Debug)]
pub struct RelayOffers {
    hosts: Mutex<BTreeMap<String, u32>>,
    routes_changed: watch::Sender<u64>,
}

impl Default for RelayOffers {
    fn default() -> Self {
        RelayOffers {
            hosts: Mutex::default(),
            routes_changed: watch::channel(0).0,
        }
    }
}

impl RelayOffers {
    pub fn set(&self, hosts: BTreeMap<String, u32>) {
        *self.hosts.lock().unwrap_or_else(|p| p.into_inner()) = hosts;
    }

    /// The relay for a new address: the one of the last address when it is there.
    fn pick(&self, last: Option<&str>) -> Option<(String, u32)> {
        let hosts = self.hosts.lock().unwrap_or_else(|p| p.into_inner());
        let same = last.and_then(|last| hosts.get_key_value(last));
        let (host, max) = same.or_else(|| hosts.iter().next())?;
        Some((host.clone(), *max))
    }

    /// Whether a relay may still serve this host: it is connected, or nothing is and it may come back.
    fn may_serve(&self, host: &str) -> bool {
        let hosts = self.hosts.lock().unwrap_or_else(|p| p.into_inner());
        hosts.is_empty() || hosts.contains_key(host)
    }

    /// Changes whenever a relay has something to learn about this Hub's routes.
    pub fn routes_changed(&self) -> watch::Receiver<u64> {
        self.routes_changed.subscribe()
    }

    pub(in crate::gateway) fn notify(&self) {
        self.routes_changed.send_modify(|n| *n += 1);
    }
}

fn sql<T>(result: Result<T, rusqlite::Error>) -> Result<T, GatewayStoreError> {
    result.map_err(|_| GatewayStoreError::Sqlite)
}

struct Row {
    token_ref: String,
    route: PublicWebhookRoute,
    removed: bool,
}

fn rows(conn: &Connection, webhook_id: Option<&str>) -> Result<Vec<Row>, GatewayStoreError> {
    let mut stmt = sql(conn.prepare(
        "SELECT webhook_id, token_ref, host, hub_epoch, max_body_bytes, portable, forward_bearer, removed \
         FROM webhook_public_routes WHERE ?1 IS NULL OR webhook_id = ?1 ORDER BY webhook_id",
    ))?;
    let rows = sql(stmt.query_map(params![webhook_id], |r| {
        Ok(Row {
            token_ref: r.get(1)?,
            route: PublicWebhookRoute {
                webhook_id: r.get(0)?,
                token: String::new(),
                host: r.get(2)?,
                hub_epoch: r.get::<_, i64>(3)? as u64,
                max_body_bytes: r.get(4)?,
                portable: r.get(5)?,
                forward_bearer: r.get(6)?,
            },
            removed: r.get(7)?,
        })
    }))?;
    sql(rows.collect())
}

/// The secret-store reference of a webhook's route token, whether or not the route is removed.
fn route_token_ref(
    conn: &Connection,
    webhook_id: &str,
) -> Result<Option<String>, GatewayStoreError> {
    Ok(rows(conn, Some(webhook_id))?.pop().map(|row| row.token_ref))
}

/// Write or replace a webhook's route inside the caller's transaction. Returns the token reference it replaced.
pub(in crate::gateway) fn put_route(
    tx: &rusqlite::Transaction<'_>,
    route: &PublicWebhookRoute,
    token_ref: &str,
) -> Result<Option<String>, GatewayStoreError> {
    let old = route_token_ref(tx, &route.webhook_id)?;
    let epoch = i64::try_from(route.hub_epoch)
        .map_err(|_| GatewayStoreError::CorruptData("hub epoch overflow"))?;
    sql(tx.execute(
        "INSERT OR REPLACE INTO webhook_public_routes \
         (webhook_id, token_ref, host, hub_epoch, max_body_bytes, portable, forward_bearer, removed) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
        params![
            route.webhook_id,
            token_ref,
            route.host,
            epoch,
            route.max_body_bytes,
            route.portable,
            route.forward_bearer
        ],
    ))?;
    Ok(old)
}

/// Forget a webhook's route without telling the relay: another Hub answers for it, or nobody ever did.
pub(in crate::gateway) fn drop_route(
    tx: &rusqlite::Transaction<'_>,
    webhook_id: &str,
) -> Result<Option<String>, GatewayStoreError> {
    let old = route_token_ref(tx, webhook_id)?;
    sql(tx.execute(
        "DELETE FROM webhook_public_routes WHERE webhook_id = ?1",
        params![webhook_id],
    ))?;
    Ok(old)
}

impl GatewayStore {
    pub fn relay_offers(&self) -> &RelayOffers {
        &self.relay_offers
    }

    /// Write a route token to the file secret store and return its reference.
    pub(in crate::gateway) fn create_route_token(
        &self,
        token: &str,
    ) -> Result<String, GatewayStoreError> {
        let token_ref = format!("webhook-route-{}", uuid::Uuid::new_v4());
        self.secrets
            .create(&token_ref, token.as_bytes())
            .map_err(|_| GatewayStoreError::Io)?;
        Ok(token_ref)
    }

    fn with_token(&self, row: Row) -> Result<PublicWebhookRoute, GatewayStoreError> {
        const MISSING: GatewayStoreError = GatewayStoreError::CorruptData("missing route token");
        let bytes = self
            .secrets
            .get(&row.token_ref)
            .map_err(|_| GatewayStoreError::Io)?
            .ok_or(MISSING)?;
        let token = String::from_utf8(bytes).map_err(|_| MISSING)?;
        if !is_valid_public_webhook_token(&token) {
            return Err(MISSING);
        }
        Ok(PublicWebhookRoute { token, ..row.route })
    }

    /// Give a live endpoint a public address on a connected relay, or return the one it has with these options.
    pub fn open_public_route(
        &self,
        webhook_id: &str,
        portable: bool,
        forward_bearer: bool,
    ) -> Result<PublicWebhookRoute, GatewayStoreError> {
        const NO_RELAY: GatewayStoreError =
            GatewayStoreError::CorruptData("no connected relay offers public webhooks");
        let token = crate::gateway::edge::generate_public_webhook_token();
        let token_ref = self.create_route_token(&token)?;
        let result = (|| {
            let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
            if fenced(&tx, webhook_id)? {
                return Err(GatewayStoreError::TransferFenced);
            }
            let max_payload: Option<u32> = sql(tx
                .query_row(
                    "SELECT max_payload_bytes FROM webhook_endpoints WHERE webhook_id = ?1",
                    params![webhook_id],
                    |r| r.get(0),
                )
                .optional())?;
            let max_payload =
                max_payload.ok_or(GatewayStoreError::CorruptData("no such webhook"))?;
            let held = rows(&tx, Some(webhook_id))?.pop();
            let last = held
                .as_ref()
                .map(|row| (row.route.host.clone(), row.route.hub_epoch));
            let hub_epoch = match held {
                Some(row)
                    if !row.removed
                        && self.relay_offers.may_serve(&row.route.host)
                        && row.route.portable == portable
                        && row.route.forward_bearer == forward_bearer =>
                {
                    drop(tx);
                    return Ok((self.with_token(row)?, Some(token_ref.clone())));
                }
                // Changed options are a new record for the relay, which takes one only at a higher epoch.
                Some(row) => row.route.hub_epoch + 1,
                None => 1,
            };
            let picked = self
                .relay_offers
                .pick(last.as_ref().map(|(host, _)| &host[..]));
            let (host, relay_max) = picked.ok_or(NO_RELAY)?;
            let route = PublicWebhookRoute {
                webhook_id: webhook_id.to_owned(),
                token,
                host,
                hub_epoch,
                max_body_bytes: max_payload.min(relay_max),
                portable,
                forward_bearer,
            };
            if let Some((host, epoch)) = last {
                sql(tx.execute(
                    "INSERT OR REPLACE INTO webhook_public_routes_left (webhook_id, host, hub_epoch) VALUES (?1, ?2, ?3)",
                    params![webhook_id, host, epoch as i64],
                ))?;
            }
            // On the same relay the new record replaces the old one.
            sql(tx.execute(
                "DELETE FROM webhook_public_routes_left WHERE webhook_id = ?1 AND host = ?2",
                params![webhook_id, route.host],
            ))?;
            let old = put_route(&tx, &route, &token_ref)?;
            sql(tx.commit())?;
            Ok((route, old))
        })();
        match result {
            Ok((route, unused)) => {
                self.remove_secret_refs(unused);
                self.relay_offers.notify();
                Ok(route)
            }
            Err(err) => {
                self.remove_secret_refs([token_ref]);
                Err(err)
            }
        }
    }

    /// Stop answering a webhook's public address. The relay is told as soon as it is reachable.
    pub fn close_public_route(&self, webhook_id: &str) -> Result<bool, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        if fenced(&conn, webhook_id)? {
            return Err(GatewayStoreError::TransferFenced);
        }
        let closed = sql(conn.execute(
            "UPDATE webhook_public_routes SET removed = 1 WHERE webhook_id = ?1 AND removed = 0",
            params![webhook_id],
        ))? > 0;
        drop(conn);
        self.relay_offers.notify();
        Ok(closed)
    }

    /// The live route of a webhook.
    pub fn public_route(
        &self,
        webhook_id: &str,
    ) -> Result<Option<PublicWebhookRoute>, GatewayStoreError> {
        let row = {
            let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            rows(&conn, Some(webhook_id))?.pop()
        };
        row.filter(|row| !row.removed)
            .map(|row| self.with_token(row))
            .transpose()
    }

    /// Whether a relay still has to be told that a webhook's address stopped.
    pub fn public_route_removal_pending(
        &self,
        webhook_id: &str,
    ) -> Result<bool, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        if rows(&conn, Some(webhook_id))?.iter().any(|row| row.removed) {
            return Ok(true);
        }
        sql(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM webhook_public_routes_left WHERE webhook_id = ?1)",
            params![webhook_id],
            |r| r.get(0),
        ))
    }

    /// What the relay behind host should be told. A webhook with any transfer fence (moving, importing or retired
    /// here) is left out, so an old Hub never claims a route that has moved on.
    pub fn public_route_tasks(
        &self,
        host: &str,
    ) -> Result<Vec<PublicRouteTask>, GatewayStoreError> {
        let (rows, left) = {
            let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            let mut open = Vec::new();
            for row in rows(&conn, None)? {
                if row.route.host == host && !fenced(&conn, &row.route.webhook_id)? {
                    open.push(row);
                }
            }
            (open, left_at(&conn, host)?)
        };
        let left = left.into_iter().map(|r| Ok(PublicRouteTask::Revoke(r)));
        rows.into_iter()
            .map(|row| {
                let removed = row.removed;
                let route = self.with_token(row)?;
                Ok(if removed {
                    PublicRouteTask::Revoke(route)
                } else {
                    PublicRouteTask::Register(route)
                })
            })
            .chain(left)
            .collect()
    }

    /// The relay dropped a removed route: forget it, unless it was opened again meanwhile.
    pub fn forget_removed_route(
        &self,
        route: &PublicWebhookRoute,
    ) -> Result<(), GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        sql(tx.execute(
            "DELETE FROM webhook_public_routes_left WHERE webhook_id = ?1 AND host = ?2 AND hub_epoch = ?3",
            params![route.webhook_id, route.host, route.hub_epoch as i64],
        ))?;
        let same = rows(&tx, Some(&route.webhook_id))?
            .pop()
            .is_some_and(|row| row.removed && row.route.hub_epoch == route.hub_epoch);
        let old = if same {
            drop_route(&tx, &route.webhook_id)?
        } else {
            None
        };
        sql(tx.commit())?;
        drop(conn);
        self.remove_secret_refs(old);
        Ok(())
    }
}

/// Addresses this relay served before their webhook got one on another relay. Their tokens are gone, and a revocation does
/// not name them. No transfer matters here: this Hub alone was bound to them.
fn left_at(conn: &Connection, host: &str) -> Result<Vec<PublicWebhookRoute>, GatewayStoreError> {
    let mut stmt = sql(conn.prepare(
        "SELECT webhook_id, hub_epoch FROM webhook_public_routes_left WHERE host = ?1 ORDER BY webhook_id",
    ))?;
    let rows = sql(stmt.query_map(params![host], |r| {
        Ok(PublicWebhookRoute {
            webhook_id: r.get(0)?,
            token: String::new(),
            host: host.to_owned(),
            hub_epoch: r.get::<_, i64>(1)? as u64,
            max_body_bytes: 0,
            portable: false,
            forward_bearer: false,
        })
    }))?;
    sql(rows.collect())
}

/// Whether a route another Hub handed over is one this Hub can serve.
pub(in crate::gateway) fn valid_route(route: &PublicWebhookRoute) -> bool {
    is_valid_public_webhook_token(&route.token)
        && normalize_webhook_host(&route.host).as_deref() == Some(route.host.as_str())
        && route.hub_epoch > 0
        && route.max_body_bytes > 0
}

#[cfg(test)]
#[path = "public_routes_tests.rs"]
mod tests;
