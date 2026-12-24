//! Auto-Hub webhook transfer helpers on `gateway.sqlite` (Backlog B-02, Stage 1).
//!
//! The source Hub takes one consistent [`WebhookGatewaySnapshot`] of a webhook (endpoint config and secret, its
//! unexpired replay nonces including the 72h signature-only ones, its pending outbox rows). The target Hub writes
//! the transferred state into quarantine tables first ([`GatewayStore::stage_webhook_transfer`]): the endpoint
//! with its secret still sealed to this node's X25519 key, the nonces and the outbox rows. Nothing staged is
//! visible to ingress or to the runner's 1 s outbox consumer, which reads only `webhook_outbox`.
//!
//! Activation is two steps, each one SQLite transaction: [`GatewayStore::activate_staged_webhook`] writes the
//! endpoint row with its opened secret, its replay nonces and a target transfer fence together (so the endpoint is
//! never live without its replay history, and accepts nothing until promotion), and
//! [`GatewayStore::promote_webhook_outbox_staging`] moves the staged outbox rows into `webhook_outbox`, drops the
//! fence and clears the transfer's quarantine rows. Both are idempotent, so a journal replay after a crash can
//! repeat them. [`GatewayStore::discard_staged_webhook_transfer`] rolls back a quarantine and
//! [`GatewayStore::discard_activated_webhook_import`] an activation, the latter only under its own fence.
//!
//! The source side fences the webhook first ([`GatewayStore::fence_webhook_for_export`]): from then on enqueue
//! refuses (a retryable `503`) and the outbox consumer skips the webhook, so the exported rows cannot also be
//! dispatched on the source. [`GatewayStore::retire_exported_webhook`] (after the target activated) and
//! [`GatewayStore::release_webhook_export_fence`] (abort) end the fence.

use std::collections::BTreeMap;

use goat2_contracts::WebhookIngressConfig;
use goat2_contracts::public_webhook::SealedWebhookSecret;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::outbox::PendingWebhook;
use super::store::{
    GatewayStore, GatewayStoreError, PublicWebhookRoute, decode_signature_encoding, drop_route,
    encode_webhook_scheme, put_route, set_url_secret_ref, tighten_sqlite_files_best_effort,
    url_secret_ref, valid_route,
};
use super::webhooks::{WebhookAuthScheme, WebhookEndpoint, WebhookSecret, WebhookUrlSecret};
use crate::secrets::store::SecretStore;

/// One consistent copy of a webhook's gateway state, taken on the source Hub. Holds the plaintext secret in
/// memory only; the transfer seals it before anything leaves the machine.
#[derive(Debug, Clone)]
pub struct WebhookGatewaySnapshot {
    pub endpoint: WebhookEndpoint,
    /// Unexpired replay keys and their expiry (ms), oldest expiry first.
    pub replay_nonces: Vec<(String, u64)>,
    /// Pending outbox rows in arrival order.
    pub outbox: Vec<PendingWebhook>,
    /// The webhook's public address, when a relay serves one.
    pub public_route: Option<PublicWebhookRoute>,
}

/// A public address a target Hub takes over, its token still sealed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SealedPublicRoute {
    pub host: String,
    pub max_body_bytes: u32,
    pub forward_bearer: bool,
    pub sealed_token: SealedWebhookSecret,
}

/// What a target Hub stages for one webhook of a transfer. The secret stays sealed until activation.
#[derive(Debug, Clone)]
pub struct StagedWebhookImport {
    pub config: WebhookIngressConfig,
    pub scheme: WebhookAuthScheme,
    pub timestamp_in_signed_payload: bool,
    pub sealed_secret: SealedWebhookSecret,
    /// The declared URL secret, sealed like the signing secret. Present exactly when config says one is required.
    pub sealed_url_secret: Option<SealedWebhookSecret>,
    pub public_route: Option<SealedPublicRoute>,
    pub replay_nonces: Vec<(String, u64)>,
    pub outbox: Vec<PendingWebhook>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StagedEndpointRecord {
    config: WebhookIngressConfig,
    scheme: String,
    /// The newer schemes (body HMAC, Standard Webhooks, bearer or path secret) are `standard` plus this mode,
    /// as in `webhook_endpoints.auth_mode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auth_mode: Option<String>,
    timestamp_in_signed_payload: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sealed_url_secret: Option<SealedWebhookSecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_route: Option<SealedPublicRoute>,
}

fn ms_i64(ms: u64) -> Result<i64, GatewayStoreError> {
    i64::try_from(ms).map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))
}

fn ms_u64(ms: i64) -> Result<u64, GatewayStoreError> {
    u64::try_from(ms).map_err(|_| GatewayStoreError::CorruptData("invalid timestamp"))
}

fn sql<T>(r: Result<T, rusqlite::Error>) -> Result<T, GatewayStoreError> {
    r.map_err(|_| GatewayStoreError::Sqlite)
}

impl GatewayStore {
    /// Load one persisted webhook endpoint (with its secret), or `None`.
    pub fn load_webhook_endpoint(
        &self,
        webhook_id: &str,
    ) -> Result<Option<WebhookEndpoint>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let row = sql(conn
            .query_row(
                "SELECT scheme, signature_header, timestamp_header, signature_prefix, encoding, \
                 replay_window_secs, max_payload_bytes, rate_limit_per_minute, held, \
                 timestamp_in_signed_payload, secret_ref, auth_mode, \
                 (SELECT u.secret_ref FROM webhook_url_secrets u WHERE u.webhook_id = ?1) \
                 FROM webhook_endpoints WHERE webhook_id = ?1",
                params![webhook_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, i64>(7)?,
                        row.get::<_, i64>(8)?,
                        row.get::<_, i64>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, Option<String>>(11)?,
                        row.get::<_, Option<String>>(12)?,
                    ))
                },
            )
            .optional())?;
        drop(conn);
        let Some((
            scheme_raw,
            signature_header,
            timestamp_header,
            signature_prefix,
            encoding_raw,
            replay_window_raw,
            max_payload_raw,
            rate_limit_raw,
            held_raw,
            ts_signed_raw,
            secret_ref,
            auth_mode,
            url_secret,
        )) = row
        else {
            return Ok(None);
        };
        let secret_bytes = self
            .secrets
            .get(&secret_ref)
            .map_err(|_| GatewayStoreError::Io)?
            .ok_or(GatewayStoreError::CorruptData("missing webhook secret"))?;
        let secret = WebhookSecret::new(secret_bytes)
            .map_err(|_| GatewayStoreError::CorruptData("empty webhook secret"))?;
        let config = WebhookIngressConfig {
            webhook_id: webhook_id.to_owned(),
            signature_header,
            timestamp_header,
            signature_prefix,
            encoding: decode_signature_encoding(&encoding_raw)?,
            replay_window_secs: u32::try_from(replay_window_raw)
                .map_err(|_| GatewayStoreError::CorruptData("invalid replay_window_secs"))?,
            max_payload_bytes: u32::try_from(max_payload_raw)
                .map_err(|_| GatewayStoreError::CorruptData("invalid max_payload_bytes"))?,
            rate_limit_per_minute: u32::try_from(rate_limit_raw)
                .map_err(|_| GatewayStoreError::CorruptData("invalid rate_limit_per_minute"))?,
            held: held_raw != 0,
            url_secret_required: false,
        };
        let endpoint = WebhookEndpoint {
            config,
            secret,
            timestamp_in_signed_payload: ts_signed_raw != 0,
            scheme: super::store::decode_webhook_scheme_with_auth_mode(
                &scheme_raw,
                auth_mode.as_deref(),
            )?,
            url_secret: None,
        };
        Ok(Some(
            endpoint.with_url_secret(self.read_url_secret(url_secret)?),
        ))
    }

    /// Unexpired replay nonces of one webhook (read only; expired rows are left for the next prune).
    pub fn load_live_replay_nonces_for(
        &self,
        webhook_id: &str,
        now_ms: u64,
    ) -> Result<Vec<(String, u64)>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        read_nonces(&conn, webhook_id, ms_i64(now_ms)?)
    }

    /// One consistent snapshot of a webhook's gateway state (endpoint, unexpired nonces, pending outbox), read
    /// in a single transaction so no delivery committed between the reads is missed or doubled.
    pub fn snapshot_webhook(
        &self,
        webhook_id: &str,
        now_ms: u64,
    ) -> Result<Option<WebhookGatewaySnapshot>, GatewayStoreError> {
        let Some(endpoint) = self.load_webhook_endpoint(webhook_id)? else {
            return Ok(None);
        };
        let now = ms_i64(now_ms)?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Deferred))?;
        let replay_nonces = read_nonces(&tx, webhook_id, now)?;
        let outbox = {
            let mut stmt = sql(tx.prepare(
                "SELECT delivery_id, body, received_at_ms, headers_json, request_path, request_query \
                 FROM webhook_outbox WHERE webhook_id = ?1 ORDER BY received_at_ms, delivery_id",
            ))?;
            let rows = sql(stmt.query_map(params![webhook_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            }))?;
            let mut out = Vec::new();
            for row in rows {
                let (delivery_id, body, received, headers_json, path, query) = sql(row)?;
                out.push(PendingWebhook {
                    delivery_id,
                    webhook_id: webhook_id.to_owned(),
                    body,
                    headers: serde_json::from_str::<BTreeMap<String, String>>(&headers_json)
                        .map_err(|_| GatewayStoreError::CorruptData("invalid headers"))?,
                    path,
                    query,
                    received_at_ms: ms_u64(received)?,
                });
            }
            out
        };
        sql(tx.commit())?;
        drop(conn);
        Ok(Some(WebhookGatewaySnapshot {
            endpoint,
            replay_nonces,
            outbox,
            public_route: self.public_route(webhook_id)?,
        }))
    }

    /// Stage one webhook of a transfer into the quarantine tables (one transaction; repeating it with the same
    /// `transfer_id` replaces the staged copy). Refuses a webhook id that is already live on this node.
    pub fn stage_webhook_transfer(
        &self,
        transfer_id: &str,
        import: &StagedWebhookImport,
        now_ms: u64,
    ) -> Result<(), GatewayStoreError> {
        let webhook_id = import.config.webhook_id.as_str();
        // The same bounds a registration gets: an endpoint the gateway would refuse to load is never staged.
        const INVALID: GatewayStoreError =
            GatewayStoreError::CorruptData("invalid staged endpoint");
        let probe = WebhookEndpoint {
            config: import.config.clone(),
            secret: WebhookSecret::new(vec![1]).map_err(|_| INVALID)?,
            timestamp_in_signed_payload: import.timestamp_in_signed_payload,
            scheme: import.scheme,
            // Stands in for the sealed value: a declared secret without one, or the reverse, is refused here.
            url_secret: import
                .sealed_url_secret
                .as_ref()
                .map(|_| WebhookUrlSecret::new("staged-url-secret"))
                .transpose()
                .map_err(|_| INVALID)?,
        };
        super::webhooks::validate_endpoint(&probe).map_err(|_| INVALID)?;
        let endpoint_json = serde_json::to_string(&StagedEndpointRecord {
            config: import.config.clone(),
            scheme: encode_webhook_scheme(import.scheme).to_owned(),
            auth_mode: super::store::encode_webhook_auth_mode(import.scheme).map(str::to_owned),
            timestamp_in_signed_payload: import.timestamp_in_signed_payload,
            sealed_url_secret: import.sealed_url_secret.clone(),
            public_route: import.public_route.clone(),
        })
        .map_err(|_| INVALID)?;
        let sealed_json = serde_json::to_string(&import.sealed_secret)
            .map_err(|_| GatewayStoreError::CorruptData("invalid sealed secret"))?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let live: bool = sql(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM webhook_endpoints WHERE webhook_id = ?1)",
            params![webhook_id],
            |r| r.get(0),
        ))?;
        if live {
            return Err(GatewayStoreError::CorruptData(
                "webhook already live on this node",
            ));
        }
        match fence_of(&tx, webhook_id)? {
            // This transfer's own import fence (taken before the task import) is expected here.
            Some((t, role)) if t == transfer_id && role == "target" => {}
            Some(_) => return Err(GatewayStoreError::TransferFenced),
            None => {}
        }
        clear_staged(&tx, transfer_id, Some(webhook_id))?;
        sql(tx.execute(
            "INSERT INTO webhook_transfer_staging (transfer_id, webhook_id, endpoint_json, sealed_secret_json, staged_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![transfer_id, webhook_id, endpoint_json, sealed_json, ms_i64(now_ms)?],
        ))?;
        for (key, expires) in &import.replay_nonces {
            sql(tx.execute(
                "INSERT OR REPLACE INTO webhook_replay_nonces_staging (transfer_id, webhook_id, replay_key, expires_at_ms) VALUES (?1, ?2, ?3, ?4)",
                params![transfer_id, webhook_id, key, ms_i64(*expires)?],
            ))?;
        }
        for row in &import.outbox {
            if row.webhook_id != webhook_id {
                return Err(GatewayStoreError::CorruptData(
                    "staged outbox row of another webhook",
                ));
            }
            let headers_json = serde_json::to_string(&row.headers)
                .map_err(|_| GatewayStoreError::CorruptData("invalid headers"))?;
            sql(tx.execute(
                "INSERT OR REPLACE INTO webhook_outbox_staging (transfer_id, delivery_id, webhook_id, body, received_at_ms, headers_json, request_path, request_query) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![transfer_id, row.delivery_id, webhook_id, row.body, ms_i64(row.received_at_ms)?, headers_json, row.path, row.query],
            ))?;
        }
        sql(tx.commit())?;
        self.maybe_maintain_locked(&conn);
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Transfer ids that still have quarantined rows (boot recovery reconciles each against its journal).
    pub fn staged_webhook_transfer_ids(&self) -> Result<Vec<String>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = sql(conn.prepare(
            "SELECT transfer_id FROM webhook_transfer_staging \
             UNION SELECT transfer_id FROM webhook_outbox_staging \
             UNION SELECT transfer_id FROM webhook_replay_nonces_staging ORDER BY 1",
        ))?;
        let rows = sql(stmt.query_map([], |r| r.get::<_, String>(0)))?;
        rows.map(sql).collect()
    }

    /// The staged webhooks of one transfer (sealed secrets, nonces, outbox rows).
    pub fn staged_webhook_transfer(
        &self,
        transfer_id: &str,
    ) -> Result<Vec<StagedWebhookImport>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        let endpoints = {
            let mut stmt = sql(conn.prepare(
                "SELECT webhook_id, endpoint_json, sealed_secret_json FROM webhook_transfer_staging WHERE transfer_id = ?1 ORDER BY webhook_id",
            ))?;
            let rows = sql(stmt.query_map(params![transfer_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            }))?;
            rows.map(sql).collect::<Result<Vec<_>, _>>()?
        };
        for (webhook_id, endpoint_json, sealed_json) in endpoints {
            let record: StagedEndpointRecord = serde_json::from_str(&endpoint_json)
                .map_err(|_| GatewayStoreError::CorruptData("invalid staged endpoint"))?;
            let sealed_secret: SealedWebhookSecret = serde_json::from_str(&sealed_json)
                .map_err(|_| GatewayStoreError::CorruptData("invalid sealed secret"))?;
            let replay_nonces = {
                let mut stmt = sql(conn.prepare(
                    "SELECT replay_key, expires_at_ms FROM webhook_replay_nonces_staging WHERE transfer_id = ?1 AND webhook_id = ?2 ORDER BY expires_at_ms, replay_key",
                ))?;
                let rows = sql(stmt.query_map(params![transfer_id, webhook_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                }))?;
                let mut v = Vec::new();
                for row in rows {
                    let (k, e) = sql(row)?;
                    v.push((k, ms_u64(e)?));
                }
                v
            };
            let outbox = {
                let mut stmt = sql(conn.prepare(
                    "SELECT delivery_id, body, received_at_ms, headers_json, request_path, request_query FROM webhook_outbox_staging WHERE transfer_id = ?1 AND webhook_id = ?2 ORDER BY received_at_ms, delivery_id",
                ))?;
                let rows = sql(stmt.query_map(params![transfer_id, webhook_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                }))?;
                let mut v = Vec::new();
                for row in rows {
                    let (delivery_id, body, received, headers_json, path, query) = sql(row)?;
                    v.push(PendingWebhook {
                        delivery_id,
                        webhook_id: webhook_id.clone(),
                        body,
                        headers: serde_json::from_str(&headers_json)
                            .map_err(|_| GatewayStoreError::CorruptData("invalid headers"))?,
                        path,
                        query,
                        received_at_ms: ms_u64(received)?,
                    });
                }
                v
            };
            if record.config.webhook_id != webhook_id {
                return Err(GatewayStoreError::CorruptData(
                    "staged endpoint id mismatch",
                ));
            }
            out.push(StagedWebhookImport {
                config: record.config,
                scheme: super::store::decode_webhook_scheme_with_auth_mode(
                    &record.scheme,
                    record.auth_mode.as_deref(),
                )?,
                timestamp_in_signed_payload: record.timestamp_in_signed_payload,
                sealed_secret,
                sealed_url_secret: record.sealed_url_secret,
                public_route: record.public_route,
                replay_nonces,
                outbox,
            });
        }
        Ok(out)
    }

    /// Activation step 1 for one staged webhook: write the endpoint row with its opened `secret`, copy its staged
    /// replay nonces into `webhook_replay_nonces` and set the target fence, in one transaction. Idempotent. Until
    /// [`Self::promote_webhook_outbox_staging`] drops the fence, ingress answers a retryable `503` and the consumer
    /// skips the webhook. Refuses a webhook that is live here outside this transfer.
    pub fn activate_staged_webhook(
        &self,
        transfer_id: &str,
        webhook_id: &str,
        secret: &WebhookSecret,
        url_secret: Option<&WebhookUrlSecret>,
        public_route: Option<&PublicWebhookRoute>,
    ) -> Result<(), GatewayStoreError> {
        let staged = self
            .staged_webhook_transfer(transfer_id)?
            .into_iter()
            .find(|s| s.config.webhook_id == webhook_id)
            .ok_or(GatewayStoreError::CorruptData("no staged webhook"))?;
        let cfg = &staged.config;
        if cfg.url_secret_required != url_secret.is_some() {
            return Err(GatewayStoreError::CorruptData(
                "staged url secret not opened",
            ));
        }
        if staged.public_route.is_some() != public_route.is_some()
            || public_route.is_some_and(|r| r.webhook_id != webhook_id || !valid_route(r))
        {
            return Err(GatewayStoreError::CorruptData("staged route not opened"));
        }
        let secret_ref = format!("webhook-{}", uuid::Uuid::new_v4());
        self.secrets
            .create(&secret_ref, secret.as_bytes())
            .map_err(|_| GatewayStoreError::Io)?;
        let url_ref = match self.create_url_secret(url_secret) {
            Ok(url_ref) => url_ref,
            Err(err) => {
                self.remove_secret_refs([secret_ref]);
                return Err(err);
            }
        };
        let token_ref = match public_route.map(|r| self.create_route_token(&r.token)) {
            None => None,
            Some(Ok(token_ref)) => Some(token_ref),
            Some(Err(err)) => {
                self.remove_secret_refs([Some(secret_ref), url_ref].into_iter().flatten());
                return Err(err);
            }
        };
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let result = (|| {
            let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
            let old_ref: Option<String> = sql(tx
                .query_row(
                    "SELECT secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
                    params![webhook_id],
                    |row| row.get(0),
                )
                .optional())?;
            match fence_of(&tx, webhook_id)? {
                Some((fence_transfer, role))
                    if fence_transfer == transfer_id && role == "target" => {}
                Some(_) => return Err(GatewayStoreError::TransferFenced),
                None if old_ref.is_some() => {
                    return Err(GatewayStoreError::CorruptData(
                        "webhook live outside this transfer",
                    ));
                }
                None => {
                    sql(tx.execute(
                        "INSERT INTO webhook_transfer_fences (webhook_id, transfer_id, role, created_at_ms) VALUES (?1, ?2, 'target', ?3)",
                        params![webhook_id, transfer_id, ms_i64(wall_ms())?],
                    ))?;
                }
            }
            sql(tx.execute(
                "INSERT INTO webhook_endpoints ( \
                    webhook_id, scheme, signature_header, timestamp_header, signature_prefix, \
                    encoding, replay_window_secs, max_payload_bytes, rate_limit_per_minute, held, \
                    timestamp_in_signed_payload, secret, secret_ref, auth_mode \
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, X'', ?12, ?13) \
                 ON CONFLICT(webhook_id) DO UPDATE SET \
                    scheme = excluded.scheme, signature_header = excluded.signature_header, \
                    timestamp_header = excluded.timestamp_header, signature_prefix = excluded.signature_prefix, \
                    encoding = excluded.encoding, replay_window_secs = excluded.replay_window_secs, \
                    max_payload_bytes = excluded.max_payload_bytes, \
                    rate_limit_per_minute = excluded.rate_limit_per_minute, held = excluded.held, \
                    timestamp_in_signed_payload = excluded.timestamp_in_signed_payload, \
                    secret = excluded.secret, secret_ref = excluded.secret_ref, \
                    auth_mode = excluded.auth_mode",
                params![
                    webhook_id,
                    encode_webhook_scheme(staged.scheme),
                    cfg.signature_header,
                    cfg.timestamp_header,
                    cfg.signature_prefix,
                    super::store::encode_signature_encoding(cfg.encoding),
                    i64::from(cfg.replay_window_secs),
                    i64::from(cfg.max_payload_bytes),
                    i64::from(cfg.rate_limit_per_minute),
                    i64::from(cfg.held),
                    i64::from(staged.timestamp_in_signed_payload),
                    secret_ref,
                    super::store::encode_webhook_auth_mode(staged.scheme),
                ],
            ))?;
            sql(tx.execute(
                "INSERT OR REPLACE INTO webhook_replay_nonces (webhook_id, replay_key, expires_at_ms) \
                 SELECT webhook_id, replay_key, expires_at_ms FROM webhook_replay_nonces_staging \
                 WHERE transfer_id = ?1 AND webhook_id = ?2",
                params![transfer_id, webhook_id],
            ))?;
            let old_url_ref = set_url_secret_ref(&tx, webhook_id, url_ref.as_deref())?;
            // At the next epoch already: the relay sends nothing for it here before the bind update.
            let old_token_ref = match (public_route, &token_ref) {
                (Some(route), Some(token_ref)) => put_route(&tx, route, token_ref)?,
                _ => drop_route(&tx, webhook_id)?,
            };
            sql(tx.commit())?;
            Ok([old_ref, old_url_ref, old_token_ref])
        })();
        drop(conn);
        match result {
            Ok(replaced) => {
                self.remove_secret_refs(replaced.into_iter().flatten());
                tighten_sqlite_files_best_effort(&self.path);
                Ok(())
            }
            Err(err) => {
                self.remove_secret_refs(
                    [Some(secret_ref), url_ref, token_ref].into_iter().flatten(),
                );
                Err(err)
            }
        }
    }

    /// Activation step 3: move every staged outbox row of the transfer into `webhook_outbox`, drop the transfer's
    /// target fence and clear all its quarantine rows, in one transaction. The outbox caps do not refuse these
    /// rows: they were already accepted (`200`) on the old Hub, and dropping them would lose deliveries. The
    /// imported task must be enabled before this runs (the consumer finishes a delivery of a disabled task as
    /// failed). Returns the rows moved. Idempotent: a second call finds nothing staged and returns 0.
    pub fn promote_webhook_outbox_staging(
        &self,
        transfer_id: &str,
    ) -> Result<usize, GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let moved = sql(tx.execute(
            "INSERT OR IGNORE INTO webhook_outbox (delivery_id, webhook_id, body, received_at_ms, headers_json, request_path, request_query) \
             SELECT delivery_id, webhook_id, body, received_at_ms, headers_json, request_path, request_query \
             FROM webhook_outbox_staging WHERE transfer_id = ?1",
            params![transfer_id],
        ))?;
        clear_staged(&tx, transfer_id, None)?;
        sql(tx.execute(
            "DELETE FROM webhook_transfer_fences WHERE transfer_id = ?1 AND role = 'target'",
            params![transfer_id],
        ))?;
        sql(tx.commit())?;
        self.maybe_maintain_locked(&conn);
        drop(conn);
        self.relay_offers().notify();
        tighten_sqlite_files_best_effort(&self.path);
        Ok(moved)
    }

    /// Rollback: drop every quarantine row of the transfer (one transaction). Live tables are untouched.
    pub fn discard_staged_webhook_transfer(
        &self,
        transfer_id: &str,
    ) -> Result<(), GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        clear_staged(&tx, transfer_id, None)?;
        sql(tx.commit())?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Rollback of an activated (not yet promoted) import: under this transfer's own target fence, drop the
    /// endpoint, its nonces, the fence and the quarantine rows in one transaction. The fence guarantees nothing was
    /// accepted here, so nothing acknowledged is lost. A webhook live here outside this transfer is refused.
    pub fn discard_activated_webhook_import(
        &self,
        transfer_id: &str,
        webhook_id: &str,
    ) -> Result<(), GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let old_ref: Option<String> = sql(tx
            .query_row(
                "SELECT secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
                params![webhook_id],
                |row| row.get(0),
            )
            .optional())?;
        let old_url_ref = url_secret_ref(&tx, webhook_id)?;
        let ours = matches!(
            fence_of(&tx, webhook_id)?,
            Some((t, role)) if t == transfer_id && role == "target"
        );
        if !ours && old_ref.is_some() {
            return Err(GatewayStoreError::CorruptData(
                "webhook live outside this transfer",
            ));
        }
        if ours {
            for stmt in [
                "DELETE FROM webhook_replay_nonces WHERE webhook_id = ?1",
                "DELETE FROM webhook_endpoints WHERE webhook_id = ?1",
                "DELETE FROM webhook_transfer_fences WHERE webhook_id = ?1",
            ] {
                sql(tx.execute(stmt, params![webhook_id]))?;
            }
        }
        // The route still belongs to the source Hub, so nothing is revoked at the relay.
        let old_token_ref = if ours {
            drop_route(&tx, webhook_id)?
        } else {
            None
        };
        clear_staged(&tx, transfer_id, None)?;
        sql(tx.commit())?;
        drop(conn);
        if ours {
            self.remove_secret_refs([old_ref, old_url_ref, old_token_ref].into_iter().flatten());
        }
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Target side, first step of staging (before the task import): fence a webhook id that is not live here for
    /// import under `transfer_id` (idempotent for the same transfer). From then on the routine sync leaves it to
    /// the transfer, enqueue (owner tests and replays included) refuses with a retryable 503 and the consumer skips
    /// it, until promotion drops the fence or a rollback discards the import.
    pub fn fence_webhook_for_import(
        &self,
        webhook_id: &str,
        transfer_id: &str,
    ) -> Result<(), GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        match fence_of(&tx, webhook_id)? {
            Some((t, role)) if t == transfer_id && role == "target" => {}
            // A webhook retired here by an earlier transfer may come back: its tombstone (no endpoint, no rows)
            // becomes this transfer's import fence.
            Some((_, role)) if role == "retired" => {
                sql(tx.execute(
                    "UPDATE webhook_transfer_fences SET transfer_id = ?2, role = 'target', created_at_ms = ?3                      WHERE webhook_id = ?1",
                    params![webhook_id, transfer_id, ms_i64(wall_ms())?],
                ))?;
            }
            Some(_) => return Err(GatewayStoreError::TransferFenced),
            None => {
                let live: bool = sql(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM webhook_endpoints WHERE webhook_id = ?1)",
                    params![webhook_id],
                    |r| r.get(0),
                ))?;
                if live {
                    return Err(GatewayStoreError::CorruptData(
                        "webhook already live on this node",
                    ));
                }
                sql(tx.execute(
                    "INSERT INTO webhook_transfer_fences (webhook_id, transfer_id, role, created_at_ms) VALUES (?1, ?2, 'target', ?3)",
                    params![webhook_id, transfer_id, ms_i64(wall_ms())?],
                ))?;
            }
        }
        sql(tx.commit())?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Source side, step 1: fence a live webhook for export under `transfer_id` (idempotent for the same
    /// transfer). From now on enqueue refuses with a retryable `503` and the outbox consumer skips its rows.
    pub fn fence_webhook_for_export(
        &self,
        webhook_id: &str,
        transfer_id: &str,
    ) -> Result<(), GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let live: bool = sql(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM webhook_endpoints WHERE webhook_id = ?1)",
            params![webhook_id],
            |r| r.get(0),
        ))?;
        if !live {
            return Err(GatewayStoreError::CorruptData("no live webhook to export"));
        }
        match fence_of(&tx, webhook_id)? {
            Some((t, role)) if t == transfer_id && role == "source" => {}
            Some(_) => return Err(GatewayStoreError::TransferFenced),
            None => {
                sql(tx.execute(
                    "INSERT INTO webhook_transfer_fences (webhook_id, transfer_id, role, created_at_ms) VALUES (?1, ?2, 'source', ?3)",
                    params![webhook_id, transfer_id, ms_i64(wall_ms())?],
                ))?;
            }
        }
        sql(tx.commit())?;
        drop(conn);
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }

    /// Source side, abort: drop this transfer's export fence; the webhook's rows become visible to the consumer
    /// again. Returns whether a fence was dropped.
    pub fn release_webhook_export_fence(
        &self,
        webhook_id: &str,
        transfer_id: &str,
    ) -> Result<bool, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let n = sql(conn.execute(
            "DELETE FROM webhook_transfer_fences WHERE webhook_id = ?1 AND transfer_id = ?2 AND role = 'source'",
            params![webhook_id, transfer_id],
        ))?;
        drop(conn);
        self.relay_offers().notify();
        tighten_sqlite_files_best_effort(&self.path);
        Ok(n > 0)
    }

    /// Whether this node is importing `webhook_id` in an Auto-Hub transfer (staged rows, or activated under a
    /// target fence and not yet promoted). The routine sync leaves such a webhook to the transfer, so a boot
    /// reconcile never registers an endpoint for the inert imported task.
    pub fn webhook_import_in_progress(&self, webhook_id: &str) -> Result<bool, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        sql(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM webhook_transfer_staging WHERE webhook_id = ?1) \
             OR EXISTS(SELECT 1 FROM webhook_outbox_staging WHERE webhook_id = ?1) \
             OR EXISTS(SELECT 1 FROM webhook_transfer_fences WHERE webhook_id = ?1 AND role = 'target')",
            params![webhook_id],
            |r| r.get(0),
        ))
    }

    /// The transfer fence on a webhook, as `(transfer_id, role)` with role `source`, `target` or `retired` (the
    /// tombstone a retirement leaves, so nothing registers the webhook here again unless a later import takes it).
    pub fn webhook_transfer_fence(
        &self,
        webhook_id: &str,
    ) -> Result<Option<(String, String)>, GatewayStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        fence_of(&conn, webhook_id)
    }

    /// Source side, after the target activated: under this transfer's export fence, remove the webhook's
    /// endpoint, nonces, pending outbox rows (the target now owns them), its secret and the fence, in one
    /// transaction. Idempotent: with no fence and no endpoint left it was already retired. Refuses anything else
    /// (another transfer's fence, or an endpoint without this fence), so a later generation is never deleted.
    pub fn retire_exported_webhook(
        &self,
        webhook_id: &str,
        transfer_id: &str,
    ) -> Result<(), GatewayStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
        match fence_of(&tx, webhook_id)? {
            Some((t, role)) if t == transfer_id && role == "source" => {}
            // Already retired by this transfer.
            Some((t, role)) if t == transfer_id && role == "retired" => return Ok(()),
            None => {
                let live: bool = sql(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM webhook_endpoints WHERE webhook_id = ?1)",
                    params![webhook_id],
                    |r| r.get(0),
                ))?;
                if !live {
                    return Ok(());
                }
                return Err(GatewayStoreError::CorruptData("no matching export fence"));
            }
            _ => {
                return Err(GatewayStoreError::CorruptData("no matching export fence"));
            }
        }
        let old_ref: Option<String> = sql(tx
            .query_row(
                "SELECT secret_ref FROM webhook_endpoints WHERE webhook_id = ?1",
                params![webhook_id],
                |row| row.get(0),
            )
            .optional())?;
        let old_url_ref = url_secret_ref(&tx, webhook_id)?;
        sql(tx.execute(
            "DELETE FROM webhook_replay_nonces WHERE webhook_id = ?1",
            params![webhook_id],
        ))?;
        // The rows' signature proofs go with them (the target now owns the rows).
        sql(tx.execute(
            "DELETE FROM webhook_signature_proofs WHERE delivery_id IN              (SELECT delivery_id FROM webhook_outbox WHERE webhook_id = ?1)",
            params![webhook_id],
        ))?;
        sql(tx.execute(
            "DELETE FROM webhook_outbox WHERE webhook_id = ?1",
            params![webhook_id],
        ))?;
        sql(tx.execute(
            "DELETE FROM webhook_endpoints WHERE webhook_id = ?1",
            params![webhook_id],
        ))?;
        // The fence stays as a `retired` tombstone: a gateway that still caches the endpoint in memory (until the
        // next restart) gets a retryable 503 from every enqueue instead of storing a delivery nobody will run, and
        // the id is never registered here again.
        sql(tx.execute(
            "UPDATE webhook_transfer_fences SET role = 'retired' WHERE webhook_id = ?1",
            params![webhook_id],
        ))?;
        // The target answers for the public address now: forget it here without revoking it.
        let old_token_ref = drop_route(&tx, webhook_id)?;
        sql(tx.commit())?;
        drop(conn);
        self.remove_secret_refs([old_ref, old_url_ref, old_token_ref].into_iter().flatten());
        tighten_sqlite_files_best_effort(&self.path);
        Ok(())
    }
}

fn read_nonces(
    conn: &rusqlite::Connection,
    webhook_id: &str,
    now: i64,
) -> Result<Vec<(String, u64)>, GatewayStoreError> {
    let mut stmt = sql(conn.prepare(
        "SELECT replay_key, expires_at_ms FROM webhook_replay_nonces \
         WHERE webhook_id = ?1 AND expires_at_ms > ?2 ORDER BY expires_at_ms, replay_key",
    ))?;
    let rows = sql(stmt.query_map(params![webhook_id, now], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    }))?;
    let mut out = Vec::new();
    for row in rows {
        let (key, exp) = sql(row)?;
        out.push((key, ms_u64(exp)?));
    }
    Ok(out)
}

fn fence_of(
    conn: &rusqlite::Connection,
    webhook_id: &str,
) -> Result<Option<(String, String)>, GatewayStoreError> {
    sql(conn
        .query_row(
            "SELECT transfer_id, role FROM webhook_transfer_fences WHERE webhook_id = ?1",
            params![webhook_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional())
}

fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn clear_staged(
    tx: &rusqlite::Transaction<'_>,
    transfer_id: &str,
    webhook_id: Option<&str>,
) -> Result<(), GatewayStoreError> {
    for table in [
        "webhook_transfer_staging",
        "webhook_replay_nonces_staging",
        "webhook_outbox_staging",
    ] {
        match webhook_id {
            Some(id) => sql(tx.execute(
                &format!("DELETE FROM {table} WHERE transfer_id = ?1 AND webhook_id = ?2"),
                params![transfer_id, id],
            ))?,
            None => sql(tx.execute(
                &format!("DELETE FROM {table} WHERE transfer_id = ?1"),
                params![transfer_id],
            ))?,
        };
    }
    Ok(())
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
