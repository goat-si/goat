//! The gateway side of webhook routines (B-01, B-04): every routine write and the boot reconcile
//! register, hold or remove the routine's endpoint on the live [webhooks::WebhookIngressGateway],
//! and owner test and replay requests enter its durable outbox. The host installs it in
//! `goat2-host-core`'s `gateway::production`.

use std::sync::Arc;

use goat2_host_gateway::gateway::{share_links, store, webhooks};

use super::{ScheduledTaskService, TaskRecord, WebhookEndpointSync, WebhookPath};

/// Install the sync on `service` and rehydrate every routine (host boot, `gateway::production`).
pub fn install(
    service: &Arc<ScheduledTaskService>,
    webhooks: &Arc<webhooks::WebhookIngressGateway>,
    db: &Arc<store::GatewayStore>,
    clock: &share_links::ClockFn,
) {
    let sync = Arc::new(GatewayRoutineSync::new(
        webhooks.clone(),
        db.clone(),
        clock.clone(),
    ));
    service.install_webhook_sync(sync.clone());
    sync.reconcile(service);
}

pub struct GatewayRoutineSync {
    webhooks: Arc<webhooks::WebhookIngressGateway>,
    db: Arc<store::GatewayStore>,
    clock: share_links::ClockFn,
}

impl GatewayRoutineSync {
    pub fn new(
        webhooks: Arc<webhooks::WebhookIngressGateway>,
        db: Arc<store::GatewayStore>,
        clock: share_links::ClockFn,
    ) -> Self {
        Self {
            webhooks,
            db,
            clock,
        }
    }

    /// Boot rehydration (B-01): every webhook routine in the schedule database gets its
    /// endpoint (enabled: live, disabled: held), and routine endpoints whose task is gone are
    /// removed, so URLs answer right after a restart. A signed routine whose secret was never
    /// registered stays out until it is saved again with its secret (logged without any secret).
    pub fn reconcile(&self, service: &ScheduledTaskService) {
        let tasks = match service.list_tasks(None) {
            Ok(tasks) => tasks,
            Err(err) => {
                tracing::warn!(%err, "webhook routine reconcile: schedule list unreadable");
                return;
            }
        };
        let mut routine_ids = std::collections::HashSet::new();
        for view in tasks {
            let Ok(Some(task)) = service.get_task(&view.scheduled_task_id) else {
                continue;
            };
            if !task.schedule.is_webhook() {
                continue;
            }
            routine_ids.insert(task.id.clone());
            if let Err(reason) = self.sync(&task.id, Some(&task), None) {
                tracing::warn!(task_id = %task.id, %reason, "webhook routine endpoint not restored");
            }
        }
        for id in self.webhooks.endpoint_ids() {
            if id.starts_with(ROUTINE_ID_PREFIX)
                && !routine_ids.contains(&id)
                && let Err(err) = self.webhooks.remove_endpoint(&id)
            {
                tracing::warn!(webhook_id = %id, %err, "orphaned routine endpoint not removed");
            }
        }
    }
}

/// Prefix of scheduled task ids (`goat2_host_kit::util::new_id("sched")`): the endpoints boot
/// reconcile owns. Endpoints registered by hand through `/api/gateway/webhooks` under other ids
/// are left alone.
const ROUTINE_ID_PREFIX: &str = "sched_";

impl WebhookEndpointSync for GatewayRoutineSync {
    fn sync(
        &self,
        task_id: &str,
        task: Option<&TaskRecord>,
        new_secret: Option<&str>,
    ) -> Result<(), String> {
        // An Auto-Hub transfer importing this webhook owns its endpoint until it promotes (B-02): the inert
        // imported task must not get an endpoint from a routine write or the boot reconcile.
        if self
            .db
            .webhook_import_in_progress(task_id)
            .map_err(|e| e.kind().to_owned())?
        {
            return Ok(());
        }
        let Some(task) = task.filter(|t| t.schedule.is_webhook()) else {
            return self
                .webhooks
                .remove_endpoint(task_id)
                .map(drop)
                .map_err(|e| e.to_string());
        };
        let (spec, secret) = routine_endpoint(task, new_secret, (self.clock)())?;
        self.webhooks
            .sync_endpoint(spec, secret)
            .map_err(|e| e.to_string())
    }

    fn signing_secret(&self, task_id: &str) -> Option<webhooks::WebhookSecret> {
        self.webhooks.signing_secret(task_id)
    }

    fn public_address(&self, task: &TaskRecord) -> Option<WebhookPath> {
        let route = match self.db.public_route(&task.id) {
            Ok(route) => route?,
            Err(err) => {
                tracing::warn!(task_id = %task.id, %err, "the routine's public address is unreadable");
                return None;
            }
        };
        let address = route.address();
        Some(WebhookPath(match task.schedule.webhook_signature() {
            Some(_) => address,
            None => format!("{address}/{}", task.webhook_token.as_deref()?),
        }))
    }

    fn enqueue(&self, delivery: &store::PendingWebhook) -> Result<(), String> {
        let now = (self.clock)();
        match self.db.enqueue_webhook(delivery, &[], now, now) {
            Ok(true) => Ok(()),
            Ok(false) => Err("this request is already queued".to_owned()),
            Err(err) => Err(format!(
                "webhook intake refused the request ({})",
                err.kind()
            )),
        }
    }
}

/// The endpoint a routine needs: its URL token without a signature, else its signature scheme.
/// `new_secret` is the raw signing secret of this save; `None` keeps the registered one.
fn routine_endpoint(
    task: &TaskRecord,
    new_secret: Option<&str>,
    now_ms: u64,
) -> Result<
    (
        webhooks::WebhookEndpointSpec,
        Option<webhooks::WebhookSecret>,
    ),
    String,
> {
    use webhooks::{WebhookEndpoint, WebhookSecret};
    let id = task.id.clone();
    let (endpoint, secret) = match task.schedule.webhook_signature() {
        None => {
            let token = task
                .webhook_token
                .as_deref()
                .ok_or_else(|| "the routine has no URL token".to_owned())?;
            let secret =
                WebhookSecret::new(token.as_bytes().to_vec()).map_err(|e| e.to_string())?;
            (
                WebhookEndpoint::bearer_or_path_secret(id, secret.clone()),
                Some(secret),
            )
        }
        Some(sig) => {
            let scheme = sig.effective_scheme();
            let secret = match new_secret.filter(|raw| !raw.trim().is_empty()) {
                None => None,
                Some(raw) if scheme == "standard_webhooks" => Some(
                    webhooks::decode_standard_webhooks_secret(raw).map_err(|e| e.to_string())?,
                ),
                Some(raw) => {
                    Some(WebhookSecret::new(raw.as_bytes().to_vec()).map_err(|e| e.to_string())?)
                }
            };
            // The constructors need a secret; the spec below drops it and the gateway keeps the
            // registered one when this save carried none.
            let key = match &secret {
                Some(secret) => secret.clone(),
                None => WebhookSecret::new(vec![0]).map_err(|e| e.to_string())?,
            };
            let endpoint = match scheme {
                "github" => WebhookEndpoint::github(id, key),
                "slack" => WebhookEndpoint::slack(id, key),
                "standard_webhooks" => WebhookEndpoint::standard_webhooks(id, key),
                _ => WebhookEndpoint::body_hmac(
                    id,
                    key,
                    sig.header.trim().to_owned(),
                    sig.prefix.clone().filter(|p| !p.is_empty()),
                    if sig.encoding.as_deref() == Some("base64") {
                        goat2_contracts::WebhookSignatureEncoding::Base64
                    } else {
                        goat2_contracts::WebhookSignatureEncoding::Hex
                    },
                ),
            };
            (endpoint, secret)
        }
    };
    let mut config = endpoint.config;
    config.held = !task.live_at(i64::try_from(now_ms).unwrap_or(i64::MAX));
    Ok((
        webhooks::WebhookEndpointSpec {
            config,
            scheme: endpoint.scheme,
            timestamp_in_signed_payload: endpoint.timestamp_in_signed_payload,
        },
        secret,
    ))
}
