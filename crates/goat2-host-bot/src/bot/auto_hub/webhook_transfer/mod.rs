//! Opt-in portable public-webhook transfer between an old Hub and a new Hub.
//!
//! The default remains machine-local. A transfer needs explicit `portable_webhooks` consent and a webhook task
//! without a gate script. The signing secret exists in plaintext only in the source gateway snapshot and in the
//! target's short-lived activation value. Bundles carry it and the routine's URL token sealed (the task part never
//! carries the token), and journals carry no bundle, secret or token at all.
//!
//! While a transfer runs it owns the webhook on both sides, in both databases: a transfer lock in
//! `scheduled-tasks.sqlite` refuses owner writes (update, token rotation, delete, enable) before they commit, and a
//! transfer fence in `gateway.sqlite` refuses new deliveries (owner tests and replays included) and keeps the routine
//! sync away. The target takes both before its task import, and a retirement leaves a fence tombstone, so the boot
//! routine sync (which runs before transfer recovery) never registers an endpoint in either crash window.

mod bundle;
mod crypto;
mod export_journal;
mod journal;
mod live;
mod recovery;

use std::path::Path;
use std::sync::{Arc, Mutex};

use goat2_contracts::public_webhook::{
    OldHubWebhookLeaseRevoked, PublicWebhookBindingState, WebhookBindUpdate,
};
use goat2_host_core::gateway::store::{GatewayStore, PublicWebhookRoute};
use goat2_host_core::gateway::transfer::{SealedPublicRoute, StagedWebhookImport};
use goat2_host_core::gateway::webhooks::WebhookSecret;
use goat2_host_ports::scheduled_tasks::webhook_transfer::{
    activate_imported_webhook_task, import_webhook_task, lock_webhook_task_for_export,
    owner_webhook_writes, release_webhook_task_lock, retire_transferred_webhook_task,
    snapshot_webhook_task, webhook_task_transfer_lock,
};
use goat2_pen_proto::identity;

pub use bundle::{
    ActivationProof, MAX_PORTABLE_WEBHOOK_BUNDLE_BYTES, PortableWebhookBundle,
    WebhookSchemeTransfer,
};
pub use export_journal::{ExportJournal, ExportJournalState};
pub use journal::{TransferJournal, TransferJournalState, validate_transfer_id};
pub use live::LivePenWebhookRelayControl;
pub use recovery::{RecoveryIssue, RecoveryReport};

/// One relay binding as observed by the Hub. `expired` is the relay's expired-epoch fence for a departed old Hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayBinding {
    pub hub_epoch: u64,
    pub active_hub_node_id: Option<String>,
    pub state: PublicWebhookBindingState,
    pub expired: bool,
}

/// Relay operations of a transfer. Every one is RelayUnavailable while no relay answers, or none knows the webhook,
/// which proves nothing about a move.
pub trait WebhookRelayControl {
    /// Stop delivering to this Hub, with its own signed proof. Only target_node_id may bind the webhook next.
    fn hold(
        &self,
        webhook_id: &str,
        target_node_id: &str,
        proof: &OldHubWebhookLeaseRevoked,
    ) -> Result<(), TransferError>;
    /// End this Hub's own hold at the same epoch. Once it succeeds, a late bind update of the target is refused; once
    /// the target has bound, it fails.
    fn release(&self, webhook_id: &str, hub_epoch: u64) -> Result<(), TransferError>;
    fn binding(&self, webhook_id: &str) -> Result<RelayBinding, TransferError>;
    fn publish_bind_update(&self, update: &WebhookBindUpdate) -> Result<(), TransferError>;
}

/// This node's Ed25519 identity.
pub trait NodeSigner {
    fn node_id(&self) -> Result<String, TransferError>;
    /// Base64url without padding.
    fn sign(&self, message: &[u8]) -> Result<String, TransferError>;
}

/// Peer public keys and this node's X25519 private key, supplied by the authenticated mesh in production.
pub trait PeerKeys {
    fn x25519_public(&self, node_id: &str) -> Result<[u8; 32], TransferError>;
    fn ed25519_public(&self, node_id: &str) -> Result<[u8; 32], TransferError>;
    fn own_x25519_secret(&self) -> Result<[u8; 32], TransferError>;
}

/// Value-free transfer failures. Secrets, ciphertext and bundle contents are never included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferError {
    PortableWebhooksDisabled,
    GateScriptLocalOnly,
    /// A disabled task is not exported: activation enables the imported copy.
    TaskDisabled,
    /// The source still has a delivery in flight for this webhook; the fence stays and the export is retried.
    Draining,
    /// Another transfer holds this webhook's fence.
    Fenced,
    RelayUnavailable,
    RelayState,
    InvalidProof,
    InvalidBundle,
    InvalidTransferId,
    TaskAlreadyExists,
    TaskNotFound,
    Gateway,
    ScheduledTasks,
    IdentityUnavailable,
    PeerKeyUnavailable,
    Crypto,
    Io,
    Journal,
    InvalidState,
    /// The gateway endpoint is not the one the routine's last save asked for (a save whose gateway sync failed):
    /// the wrong kind for the routine, or a URL-token endpoint without the current token. Exporting would make the
    /// old credential live on the target. Saving the routine again fixes it.
    EndpointOutOfSync,
}

impl std::fmt::Display for TransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::PortableWebhooksDisabled => "portable_webhooks is disabled",
            Self::GateScriptLocalOnly => "gate-script tasks are machine-local",
            Self::TaskDisabled => "disabled webhook tasks are not exported",
            Self::Draining => "a webhook delivery is still in flight on the source",
            Self::Fenced => "another transfer holds this webhook",
            Self::RelayUnavailable => "relay_unavailable",
            Self::RelayState => "relay binding does not permit this transfer",
            Self::InvalidProof => "invalid old-Hub lease proof",
            Self::InvalidBundle => "invalid portable webhook bundle",
            Self::InvalidTransferId => "invalid webhook transfer id",
            Self::TaskAlreadyExists => "webhook task already exists on the target",
            Self::TaskNotFound => "webhook task not found",
            Self::Gateway => "webhook gateway store failed",
            Self::ScheduledTasks => "scheduled task store failed",
            Self::IdentityUnavailable => "local node identity unavailable",
            Self::PeerKeyUnavailable => "peer key unavailable",
            Self::Crypto => "webhook secret sealing failed",
            Self::Io => "webhook transfer I/O failed",
            Self::Journal => "webhook transfer journal failed",
            Self::InvalidState => "invalid webhook transfer state",
            Self::EndpointOutOfSync => {
                "the routine's webhook endpoint does not match its last save; save the routine again"
            }
        };
        f.write_str(text)
    }
}

impl std::error::Error for TransferError {}

/// Source-side request. `portable_webhooks` must be explicitly true for every call.
#[derive(Debug, Clone)]
pub struct PortableTransferRequest {
    pub transfer_id: String,
    pub task_id: String,
    pub target_hub_node_id: String,
    pub old_hub_epoch: u64,
    pub now_ms: u64,
    pub portable_webhooks: bool,
}

/// One transfer operation at a time per data dir: export, import, activation, abort, retirement and recovery. Without
/// it, a recovery pass after a relay reconnect could roll back a move that is under way.
fn transfer_operations(data_dir: &Path) -> Arc<Mutex<()>> {
    use std::collections::HashMap;
    static LOCKS: std::sync::OnceLock<Mutex<HashMap<std::path::PathBuf, Arc<Mutex<()>>>>> =
        std::sync::OnceLock::new();
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    Arc::clone(locks.entry(key).or_default())
}

/// Hold ingress, snapshot both WAL databases and seal the six-part bundle to the target peer.
pub fn export_portable_webhook(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    request: &PortableTransferRequest,
    relay: &dyn WebhookRelayControl,
    signer: &dyn NodeSigner,
    keys: &dyn PeerKeys,
) -> Result<PortableWebhookBundle, TransferError> {
    let operations = transfer_operations(source_data_dir);
    let _one_at_a_time = operations.lock().unwrap_or_else(|p| p.into_inner());
    validate_transfer_id(&request.transfer_id)?;
    if !request.portable_webhooks {
        return Err(TransferError::PortableWebhooksDisabled);
    }
    if request.old_hub_epoch == 0 {
        return Err(TransferError::InvalidBundle);
    }
    let task = snapshot_webhook_task(source_data_dir, &request.task_id)
        .map_err(|_| TransferError::ScheduledTasks)?
        .ok_or(TransferError::TaskNotFound)?;
    if task.task.gate_script.is_some() {
        return Err(TransferError::GateScriptLocalOnly);
    }
    if !task.task.enabled {
        return Err(TransferError::TaskDisabled);
    }
    let source_node_id = signer.node_id()?;
    let initial_gateway = gateway
        .snapshot_webhook(&request.task_id, request.now_ms)
        .map_err(|_| TransferError::Gateway)?
        .ok_or(TransferError::TaskNotFound)?;
    if initial_gateway.endpoint.config.webhook_id != task.task.id {
        return Err(TransferError::InvalidBundle);
    }
    let target_public = keys.x25519_public(&request.target_hub_node_id)?;
    let binding = relay.binding(&request.task_id)?;
    if binding.hub_epoch != request.old_hub_epoch
        || binding.active_hub_node_id.as_deref() != Some(source_node_id.as_str())
        || binding.expired
    {
        return Err(TransferError::RelayState);
    }
    // Another transfer's fence refuses before any journal is written for this one.
    if let Some((holder, _)) = gateway
        .webhook_transfer_fence(&request.task_id)
        .map_err(|_| TransferError::Gateway)?
        && holder != request.transfer_id
    {
        return Err(TransferError::Fenced);
    }
    // The source journal comes first, so a crash anywhere after it is reconciled at boot (recovery.rs).
    let mut journal = match ExportJournal::find(source_data_dir, &request.transfer_id)? {
        Some(existing) => {
            if existing.webhook_id != request.task_id
                || existing.target_hub_node_id != request.target_hub_node_id
                || existing.old_hub_epoch != request.old_hub_epoch
                || !matches!(
                    existing.state,
                    ExportJournalState::Fenced | ExportJournalState::Exported
                )
            {
                return Err(TransferError::InvalidState);
            }
            existing
        }
        None => {
            let journal = ExportJournal {
                version: 1,
                transfer_id: request.transfer_id.clone(),
                webhook_id: request.task_id.clone(),
                source_hub_node_id: source_node_id.clone(),
                target_hub_node_id: request.target_hub_node_id.clone(),
                old_hub_epoch: request.old_hub_epoch,
                task_created_at_ms: task.task.created_at_ms,
                state: ExportJournalState::Fenced,
                hold_requested: false,
            };
            journal.save(source_data_dir)?;
            journal
        }
    };
    // Serialized with owner routine writes: one already committed finishes its gateway sync before the lock and
    // fence are taken (the bundle never pairs a new URL token with an old gateway credential), and one after them
    // is refused at commit.
    let owner_writes = owner_webhook_writes(source_data_dir);
    let owner_writes_guard = owner_writes.lock().unwrap_or_else(|p| p.into_inner());
    // The task first (idempotent for this transfer): owner writes are refused from here, so the snapshot below is
    // the routine's final state on the source.
    if let Err(error) =
        lock_webhook_task_for_export(source_data_dir, &request.task_id, &request.transfer_id)
    {
        let error = match error {
            goat2_host_ports::scheduled_tasks::ScheduleError::Conflict(_) => TransferError::Fenced,
            goat2_host_ports::scheduled_tasks::ScheduleError::NotFound(_) => {
                TransferError::TaskNotFound
            }
            _ => TransferError::ScheduledTasks,
        };
        return Err(give_up(
            source_data_dir,
            gateway,
            relay,
            &mut journal,
            error,
        ));
    }
    // Fence (idempotent for this transfer): from here the source stores nothing new for the webhook (a retryable
    // 503) and its consumer can not start an unstarted row (`claim_webhook`), so an exported row never runs here.
    if let Err(error) = gateway.fence_webhook_for_export(&request.task_id, &request.transfer_id) {
        let error = match error {
            goat2_host_core::gateway::store::GatewayStoreError::TransferFenced => {
                TransferError::Fenced
            }
            _ => TransferError::Gateway,
        };
        return Err(give_up(
            source_data_dir,
            gateway,
            relay,
            &mut journal,
            error,
        ));
    }
    drop(owner_writes_guard);
    let proof = OldHubWebhookLeaseRevoked {
        hub_epoch: request.old_hub_epoch,
        node_id: source_node_id.clone(),
        revoked_at_ms: request.now_ms,
        sig: signer.sign(&OldHubWebhookLeaseRevoked::signing_bytes(
            request.old_hub_epoch,
            &source_node_id,
            request.now_ms,
        ))?,
    };
    // Journaled first: a hold whose answer is lost must still be released when this export is given up.
    if !journal.hold_requested {
        journal.hold_requested = true;
        journal.save(source_data_dir)?;
    }
    if let Err(error) = relay.hold(&request.task_id, &request.target_hub_node_id, &proof) {
        // Once a bundle has left (Exported) the fence is never released locally: only the relay can prove the
        // target never activated (recovery or an abort with relay proof).
        return Err(give_up(
            source_data_dir,
            gateway,
            relay,
            &mut journal,
            error,
        ));
    }
    // Deliveries the consumer started before the fence keep retrying here; export only once none is left, so
    // every exported row is one the source never started.
    if gateway
        .claimed_webhook_rows(&request.task_id)
        .map_err(|_| TransferError::Gateway)?
        > 0
    {
        return Err(TransferError::Draining);
    }

    // The lock, the fence and the drain precede these final reads, so neither an owner write, ingress nor the
    // consumer races the export.
    let mut task = snapshot_webhook_task(source_data_dir, &request.task_id)
        .map_err(|_| TransferError::ScheduledTasks)?
        .ok_or(TransferError::TaskNotFound)?;
    // Re-check the final copy: a task disabled or gated meanwhile is not exported.
    if task.task.gate_script.is_some() || !task.task.enabled {
        let error = if task.task.enabled {
            TransferError::GateScriptLocalOnly
        } else {
            TransferError::TaskDisabled
        };
        return Err(give_up(
            source_data_dir,
            gateway,
            relay,
            &mut journal,
            error,
        ));
    }
    let gateway_snapshot = gateway
        .snapshot_webhook(&request.task_id, request.now_ms)
        .map_err(|_| TransferError::Gateway)?
        .ok_or(TransferError::TaskNotFound)?;
    // A row with a source admission was started here (including rows from before the claim column existed):
    // it finishes on the source and is never exported.
    if gateway_snapshot.outbox.iter().any(|row| {
        task.admissions
            .iter()
            .any(|admission| admission.delivery_id == row.delivery_id)
    }) {
        return Err(TransferError::Draining);
    }
    // The endpoint must be the kind the routine sync registers for this routine, and a URL-token routine's
    // credential its token (`gateway_sync::routine_endpoint`). A save whose gateway sync failed leaves the previous
    // kind or token: refuse that pair and hand the routine back to its owner.
    if !endpoint_matches_routine(&task.task, &gateway_snapshot.endpoint) {
        let error = TransferError::EndpointOutOfSync;
        return Err(give_up(
            source_data_dir,
            gateway,
            relay,
            &mut journal,
            error,
        ));
    }
    // The public address moves with the webhook, and the epochs of the relay and of this Hub's record must agree.
    let public_route = gateway_snapshot
        .public_route
        .as_ref()
        .map(|route| {
            if route.hub_epoch != request.old_hub_epoch {
                return Err(TransferError::RelayState);
            }
            Ok(SealedPublicRoute {
                host: route.host.clone(),
                max_body_bytes: route.max_body_bytes,
                forward_bearer: route.forward_bearer,
                sealed_token: crypto::seal_route_token(
                    &route.token,
                    &request.transfer_id,
                    &request.target_hub_node_id,
                    &target_public,
                )?,
            })
        })
        .transpose()?;
    let sealed_secret = crypto::seal_webhook_secret(
        &gateway_snapshot.endpoint.secret,
        &request.transfer_id,
        &request.target_hub_node_id,
        &target_public,
    )?;
    // The URL token is a credential of its own: it leaves the task part and travels sealed.
    let sealed_url_token = task
        .task
        .webhook_token
        .take()
        .map(|token| {
            crypto::seal_url_token(
                &token,
                &request.transfer_id,
                &request.target_hub_node_id,
                &target_public,
            )
        })
        .transpose()?;
    let sealed_url_secret = gateway_snapshot
        .endpoint
        .url_secret
        .as_ref()
        .map(|secret| {
            crypto::seal_url_secret(
                secret,
                &request.transfer_id,
                &request.target_hub_node_id,
                &target_public,
            )
        })
        .transpose()?;
    let bundle = PortableWebhookBundle {
        version: 1,
        transfer_id: request.transfer_id.clone(),
        old_hub_node_id: source_node_id,
        target_hub_node_id: request.target_hub_node_id.clone(),
        old_hub_epoch: request.old_hub_epoch,
        task,
        config: gateway_snapshot.endpoint.config.clone(),
        scheme: gateway_snapshot.endpoint.scheme.into(),
        timestamp_in_signed_payload: gateway_snapshot.endpoint.timestamp_in_signed_payload,
        sealed_secret,
        sealed_url_token,
        sealed_url_secret,
        public_route,
        replay_nonces: gateway_snapshot.replay_nonces,
        outbox: gateway_snapshot.outbox,
        proof: ActivationProof::LeaseRevoked(proof),
    };
    bundle.validate()?;
    journal.state = ExportJournalState::Exported;
    journal.save(source_data_dir)?;
    Ok(bundle)
}

/// Whether the gateway endpoint is the kind the routine sync registers for this routine, in both directions (a
/// save whose gateway sync failed leaves the previous kind): a URL-token routine has a URL-token endpoint whose
/// credential is exactly its token, and a signed routine has the HMAC endpoint of its own scheme (`hmac` also
/// accepts the older `standard` kind). A signed routine's secret is its own and is not compared with the token.
fn endpoint_matches_routine(
    task: &goat2_host_ports::scheduled_tasks::TaskRecord,
    endpoint: &goat2_host_core::gateway::webhooks::WebhookEndpoint,
) -> bool {
    use goat2_host_core::gateway::webhooks::WebhookAuthScheme as Scheme;
    match task.schedule.webhook_signature() {
        None => {
            endpoint.scheme == Scheme::BearerOrPathSecret
                && task
                    .webhook_token
                    .as_deref()
                    .is_some_and(|token| token.as_bytes() == endpoint.secret.as_bytes())
        }
        Some(signature) => match signature.effective_scheme() {
            "github" => endpoint.scheme == Scheme::GitHub,
            "slack" => endpoint.scheme == Scheme::Slack,
            "standard_webhooks" => endpoint.scheme == Scheme::StandardWebhooks,
            _ => matches!(endpoint.scheme, Scheme::BodyHmac | Scheme::Standard),
        },
    }
}

/// Give an export up after error. While the relay can not confirm the release of its hold, the journal stays open with
/// its fence, and recovery tries again.
fn give_up(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    journal: &mut ExportJournal,
    error: TransferError,
) -> TransferError {
    match abort_export(source_data_dir, gateway, relay, journal) {
        Ok(()) | Err(TransferError::RelayUnavailable) => error,
        Err(other) => other,
    }
}

/// Release the relay's hold, the fence and the task lock of an export whose bundle never left this machine (journal
/// `Fenced`). An `Exported` journal keeps all three: the caller gets its error and they stay until relay-proven
/// recovery or abort.
fn abort_export(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    journal: &mut ExportJournal,
) -> Result<(), TransferError> {
    if journal.state != ExportJournalState::Fenced {
        return Ok(());
    }
    if journal.hold_requested {
        relay.release(&journal.webhook_id, journal.old_hub_epoch)?;
    }
    release_export(source_data_dir, gateway, journal)
}

/// Hand the webhook back to the source owner: the gateway fence first (deliveries flow again), then the task lock,
/// then the journal. Each step is idempotent, so a crash in between is finished by the next abort or recovery.
fn release_export(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    journal: &mut ExportJournal,
) -> Result<(), TransferError> {
    gateway
        .release_webhook_export_fence(&journal.webhook_id, &journal.transfer_id)
        .map_err(|_| TransferError::Gateway)?;
    release_webhook_task_lock(source_data_dir, &journal.webhook_id, &journal.transfer_id)
        .map_err(|_| TransferError::ScheduledTasks)?;
    journal.state = ExportJournalState::Aborted;
    journal.save(source_data_dir)
}

/// Release the fence of an `Exported` journal only on relay proof that the target never activated: the binding is
/// back at the old epoch, on this source node, out of the hold. Anything else keeps the fence.
fn abort_exported_with_proof(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    journal: &mut ExportJournal,
) -> Result<(), TransferError> {
    let binding = relay.binding(&journal.webhook_id)?;
    let back_on_source = binding.hub_epoch == journal.old_hub_epoch
        && binding.active_hub_node_id.as_deref() == Some(journal.source_hub_node_id.as_str())
        && binding.state == PublicWebhookBindingState::Active
        && !binding.expired;
    if !back_on_source {
        return Err(TransferError::RelayState);
    }
    release_export(source_data_dir, gateway, journal)
}

/// Validate and quarantine a target import. Task storage commits first, gateway staging second, with a journal
/// transition after each. Refusals before `Staged` write no journal and stage no rows.
pub fn stage_portable_webhook(
    target_data_dir: &Path,
    gateway: &GatewayStore,
    bundle: &PortableWebhookBundle,
    portable_webhooks: bool,
    relay: &dyn WebhookRelayControl,
    signer: &dyn NodeSigner,
    keys: &dyn PeerKeys,
) -> Result<TransferJournal, TransferError> {
    let operations = transfer_operations(target_data_dir);
    let _one_at_a_time = operations.lock().unwrap_or_else(|p| p.into_inner());
    if !portable_webhooks {
        return Err(TransferError::PortableWebhooksDisabled);
    }
    bundle.validate()?;
    if bundle.task.task.gate_script.is_some() {
        return Err(TransferError::GateScriptLocalOnly);
    }
    if !bundle.task.task.enabled {
        return Err(TransferError::TaskDisabled);
    }
    if signer.node_id()? != bundle.target_hub_node_id
        || bundle.sealed_secret.recipient_node_id != bundle.target_hub_node_id
    {
        return Err(TransferError::InvalidBundle);
    }
    let journal_path = TransferJournal::path(target_data_dir, &bundle.transfer_id)?;
    let existing_journal = if journal_path.exists() {
        Some(TransferJournal::load(target_data_dir, &bundle.transfer_id)?)
    } else {
        None
    };
    if let Some(existing) = &existing_journal {
        if existing.webhook_id != bundle.task.task.id
            || existing.old_hub_node_id != bundle.old_hub_node_id
            || existing.target_hub_node_id != bundle.target_hub_node_id
            || existing.old_hub_epoch != bundle.old_hub_epoch
            || existing.task_created_at_ms != bundle.task.task.created_at_ms
        {
            return Err(TransferError::InvalidState);
        }
        match existing.state {
            TransferJournalState::Activated
            | TransferJournalState::GatewayQuarantined
            | TransferJournalState::Activating => return Ok(existing.clone()),
            TransferJournalState::RolledBack => return Err(TransferError::InvalidState),
            TransferJournalState::Staged | TransferJournalState::TasksImported => {}
        }
    } else {
        if snapshot_webhook_task(target_data_dir, &bundle.task.task.id)
            .map_err(|_| TransferError::ScheduledTasks)?
            .is_some()
        {
            return Err(TransferError::TaskAlreadyExists);
        }
        if gateway
            .load_webhook_endpoint(&bundle.config.webhook_id)
            .map_err(|_| TransferError::Gateway)?
            .is_some()
        {
            return Err(TransferError::TaskAlreadyExists);
        }
    }
    verify_activation_proof(bundle, relay, keys)?;
    // Open the URL token before anything is written: a bundle this node can not open stages nothing.
    let mut task = bundle.task.clone();
    task.task.webhook_token = bundle
        .sealed_url_token
        .as_ref()
        .map(|sealed| {
            crypto::open_url_token(
                sealed,
                &bundle.transfer_id,
                &bundle.target_hub_node_id,
                &keys.own_x25519_secret()?,
            )
        })
        .transpose()?;
    let mut journal = TransferJournal::new(bundle);
    journal.save(target_data_dir)?;
    // The gateway fence before the task import: from the moment the inert task exists, the routine sync (the boot
    // reconcile included) leaves it to this transfer and every enqueue (owner tests and replays included) refuses.
    // A crash from here on is rolled back by recovery, which drops the fence.
    if let Err(error) =
        gateway.fence_webhook_for_import(&bundle.config.webhook_id, &bundle.transfer_id)
    {
        let mapped = match error {
            goat2_host_core::gateway::store::GatewayStoreError::TransferFenced => {
                TransferError::Fenced
            }
            goat2_host_core::gateway::store::GatewayStoreError::CorruptData(_) => {
                TransferError::TaskAlreadyExists
            }
            _ => TransferError::Gateway,
        };
        if mapped != TransferError::Gateway {
            // Nothing of this transfer was written: close the journal.
            journal.state = TransferJournalState::RolledBack;
            journal.save(target_data_dir)?;
        }
        return Err(mapped);
    }
    if let Err(error) = import_webhook_task(target_data_dir, &task, &bundle.transfer_id) {
        let mapped = match error {
            goat2_host_ports::scheduled_tasks::ScheduleError::Conflict(_) => {
                TransferError::TaskAlreadyExists
            }
            _ => TransferError::ScheduledTasks,
        };
        if mapped == TransferError::TaskAlreadyExists {
            // The import transaction wrote nothing. A task this transfer holds is its own earlier attempt (a retry
            // with another snapshot): roll it back like recovery does. Any other task is left as it is.
            let own_import = webhook_task_transfer_lock(target_data_dir, &bundle.task.task.id)
                .map_err(|_| TransferError::ScheduledTasks)?
                .is_some_and(|(holder, _)| holder == bundle.transfer_id);
            if own_import {
                recovery::rollback(target_data_dir, gateway, journal)?;
                return Err(TransferError::InvalidState);
            }
            gateway
                .discard_activated_webhook_import(&bundle.transfer_id, &bundle.config.webhook_id)
                .map_err(|_| TransferError::Gateway)?;
            journal.state = TransferJournalState::RolledBack;
            journal.save(target_data_dir)?;
        }
        return Err(mapped);
    }
    journal.state = TransferJournalState::TasksImported;
    journal.save(target_data_dir)?;
    let staged = StagedWebhookImport {
        config: bundle.config.clone(),
        scheme: bundle.scheme.into(),
        timestamp_in_signed_payload: bundle.timestamp_in_signed_payload,
        sealed_secret: bundle.sealed_secret.clone(),
        sealed_url_secret: bundle.sealed_url_secret.clone(),
        public_route: bundle.public_route.clone(),
        replay_nonces: bundle.replay_nonces.clone(),
        outbox: bundle.outbox.clone(),
    };
    gateway
        .stage_webhook_transfer(
            &bundle.transfer_id,
            &staged,
            bundle.task.task.updated_at_ms.max(0) as u64,
        )
        .map_err(|_| TransferError::Gateway)?;
    journal.state = TransferJournalState::GatewayQuarantined;
    journal.save(target_data_dir)?;
    Ok(journal)
}

/// Activate a quarantined transfer. Every store operation and journal transition is safe to replay.
pub fn activate_portable_webhook(
    target_data_dir: &Path,
    gateway: &GatewayStore,
    transfer_id: &str,
    relay: &dyn WebhookRelayControl,
    signer: &dyn NodeSigner,
    keys: &dyn PeerKeys,
    now_ms: u64,
) -> Result<TransferJournal, TransferError> {
    let operations = transfer_operations(target_data_dir);
    let _one_at_a_time = operations.lock().unwrap_or_else(|p| p.into_inner());
    let mut journal = TransferJournal::load(target_data_dir, transfer_id)?;
    if journal.state == TransferJournalState::Activated {
        return Ok(journal);
    }
    if !matches!(
        journal.state,
        TransferJournalState::GatewayQuarantined | TransferJournalState::Activating
    ) {
        return Err(TransferError::InvalidState);
    }
    // Query first: an already published remote epoch is never rolled back or published again.
    let binding = relay.binding(&journal.webhook_id)?;
    let remote_active_here = binding.hub_epoch == journal.old_hub_epoch + 1
        && binding.active_hub_node_id.as_deref() == Some(journal.target_hub_node_id.as_str());
    if !remote_active_here {
        let old_source_held = binding.hub_epoch == journal.old_hub_epoch
            && binding.active_hub_node_id.as_deref() == Some(journal.old_hub_node_id.as_str())
            && binding.state == PublicWebhookBindingState::Migrating;
        let expired_fence = journal.expired_epoch_fence
            && binding.hub_epoch == journal.old_hub_epoch
            && binding.active_hub_node_id.is_none()
            && binding.expired;
        if !old_source_held && !expired_fence {
            return Err(TransferError::RelayState);
        }
        journal.state = TransferJournalState::Activating;
        journal.save(target_data_dir)?;
    }
    finish_activation(
        target_data_dir,
        gateway,
        journal,
        relay,
        signer,
        keys,
        now_ms,
        !remote_active_here,
    )
}

#[allow(clippy::too_many_arguments)] // -- injected Stage 1 ports, no shared owner struct yet
fn finish_activation(
    target_data_dir: &Path,
    gateway: &GatewayStore,
    mut journal: TransferJournal,
    relay: &dyn WebhookRelayControl,
    signer: &dyn NodeSigner,
    keys: &dyn PeerKeys,
    now_ms: u64,
    publish: bool,
) -> Result<TransferJournal, TransferError> {
    // Order matters for delivery safety: the endpoint goes live fenced (ingress answers a retryable 503, the
    // consumer skips it), the relay re-binds, the task is enabled, and only then does one gateway transaction make
    // the staged rows visible and drop the fence. A consumer pass can never meet a promoted row of a disabled task.
    // The transfer keeps the task (owner writes refused) until promotion has finished, and hands it over last.
    let staged = gateway
        .staged_webhook_transfer(&journal.transfer_id)
        .map_err(|_| TransferError::Gateway)?;
    if !staged.is_empty() {
        if staged.len() != 1 || staged[0].config.webhook_id != journal.webhook_id {
            return Err(TransferError::InvalidState);
        }
        let secret = open_staged_secret(&staged[0].sealed_secret, &journal, keys)?;
        let url_secret = staged[0]
            .sealed_url_secret
            .as_ref()
            .map(|sealed| {
                crypto::open_url_secret(
                    sealed,
                    &journal.transfer_id,
                    &journal.target_hub_node_id,
                    &keys.own_x25519_secret()?,
                )
            })
            .transpose()?;
        let public_route = staged[0]
            .public_route
            .as_ref()
            .map(|route| {
                Ok(PublicWebhookRoute {
                    webhook_id: journal.webhook_id.clone(),
                    token: crypto::open_route_token(
                        &route.sealed_token,
                        &journal.transfer_id,
                        &journal.target_hub_node_id,
                        &keys.own_x25519_secret()?,
                    )?,
                    host: route.host.clone(),
                    hub_epoch: journal.old_hub_epoch + 1,
                    max_body_bytes: route.max_body_bytes,
                    portable: true,
                    forward_bearer: route.forward_bearer,
                })
            })
            .transpose()?;
        gateway
            .activate_staged_webhook(
                &journal.transfer_id,
                &journal.webhook_id,
                &secret,
                url_secret.as_ref(),
                public_route.as_ref(),
            )
            .map_err(|_| TransferError::Gateway)?;
    } else if gateway
        .load_webhook_endpoint(&journal.webhook_id)
        .map_err(|_| TransferError::Gateway)?
        .is_none()
    {
        return Err(TransferError::InvalidState);
    }
    if publish {
        let new_epoch = journal.old_hub_epoch + 1;
        let sig = signer.sign(&WebhookBindUpdate::signing_bytes(
            &journal.webhook_id,
            new_epoch,
            &journal.target_hub_node_id,
            now_ms,
        ))?;
        relay.publish_bind_update(&WebhookBindUpdate {
            webhook_id: journal.webhook_id.clone(),
            hub_epoch: new_epoch,
            hub_node_id: journal.target_hub_node_id.clone(),
            issued_at_ms: now_ms,
            sig,
        })?;
    }
    activate_imported_webhook_task(target_data_dir, &journal.webhook_id, &journal.transfer_id)
        .map_err(|_| TransferError::ScheduledTasks)?;
    gateway
        .promote_webhook_outbox_staging(&journal.transfer_id)
        .map_err(|_| TransferError::Gateway)?;
    release_webhook_task_lock(target_data_dir, &journal.webhook_id, &journal.transfer_id)
        .map_err(|_| TransferError::ScheduledTasks)?;
    journal.state = TransferJournalState::Activated;
    journal.save(target_data_dir)?;
    Ok(journal)
}

fn open_staged_secret(
    sealed: &goat2_contracts::public_webhook::SealedWebhookSecret,
    journal: &TransferJournal,
    keys: &dyn PeerKeys,
) -> Result<WebhookSecret, TransferError> {
    crypto::open_webhook_secret(
        sealed,
        &journal.transfer_id,
        &journal.target_hub_node_id,
        &keys.own_x25519_secret()?,
    )
}

/// Delete the source's gateway and scheduled-task copies only after the target journal is `Activated`, and only
/// under this transfer's own export fence (a later generation of the webhook is never deleted).
pub fn retire_source_after_activation(
    source_data_dir: &Path,
    source_gateway: &GatewayStore,
    target_journal: &TransferJournal,
) -> Result<(), TransferError> {
    let operations = transfer_operations(source_data_dir);
    let _one_at_a_time = operations.lock().unwrap_or_else(|p| p.into_inner());
    if target_journal.state != TransferJournalState::Activated {
        return Err(TransferError::InvalidState);
    }
    let mut journal = ExportJournal::load(source_data_dir, &target_journal.transfer_id)?;
    if journal.webhook_id != target_journal.webhook_id
        || journal.target_hub_node_id != target_journal.target_hub_node_id
        || journal.old_hub_epoch != target_journal.old_hub_epoch
    {
        return Err(TransferError::InvalidState);
    }
    retire_export(source_data_dir, source_gateway, &mut journal)
}

/// Idempotent retirement across both databases, journaled as `Retiring` first so a crash between the gateway
/// and the task store is finished at boot.
pub(super) fn retire_export(
    source_data_dir: &Path,
    source_gateway: &GatewayStore,
    journal: &mut ExportJournal,
) -> Result<(), TransferError> {
    match journal.state {
        ExportJournalState::Retired => return Ok(()),
        ExportJournalState::Exported | ExportJournalState::Retiring => {}
        ExportJournalState::Fenced | ExportJournalState::Aborted => {
            return Err(TransferError::InvalidState);
        }
    }
    if journal.state != ExportJournalState::Retiring {
        journal.state = ExportJournalState::Retiring;
        journal.save(source_data_dir)?;
    }
    source_gateway
        .retire_exported_webhook(&journal.webhook_id, &journal.transfer_id)
        .map_err(|_| TransferError::Gateway)?;
    retire_transferred_webhook_task(
        source_data_dir,
        &journal.webhook_id,
        journal.task_created_at_ms,
        &journal.transfer_id,
    )
    .map_err(|_| TransferError::ScheduledTasks)?;
    journal.state = ExportJournalState::Retired;
    journal.save(source_data_dir)
}

/// Source side abort: drop this transfer's export fence so the webhook's rows are the source consumer's again, and
/// journal `Aborted`. The relay's hold is released first. For an `Exported` transfer that release decides the race with
/// the target: either it wins and the target can no longer bind, or the target has bound and the abort is refused with
/// the fence in place. Retiring/retired exports and unknown transfers are refused.
pub fn abort_portable_export(
    source_data_dir: &Path,
    source_gateway: &GatewayStore,
    webhook_id: &str,
    transfer_id: &str,
    relay: &dyn WebhookRelayControl,
) -> Result<bool, TransferError> {
    let operations = transfer_operations(source_data_dir);
    let _one_at_a_time = operations.lock().unwrap_or_else(|p| p.into_inner());
    validate_transfer_id(transfer_id)?;
    let mut journal =
        ExportJournal::find(source_data_dir, transfer_id)?.ok_or(TransferError::InvalidState)?;
    if journal.webhook_id != webhook_id {
        return Err(TransferError::InvalidState);
    }
    match journal.state {
        ExportJournalState::Aborted => Ok(false),
        ExportJournalState::Fenced => {
            abort_export(source_data_dir, source_gateway, relay, &mut journal)?;
            Ok(true)
        }
        ExportJournalState::Exported => {
            relay.release(&journal.webhook_id, journal.old_hub_epoch)?;
            abort_exported_with_proof(source_data_dir, source_gateway, relay, &mut journal)?;
            Ok(true)
        }
        ExportJournalState::Retiring | ExportJournalState::Retired => {
            Err(TransferError::InvalidState)
        }
    }
}

fn verify_activation_proof(
    bundle: &PortableWebhookBundle,
    relay: &dyn WebhookRelayControl,
    keys: &dyn PeerKeys,
) -> Result<(), TransferError> {
    let binding = relay.binding(&bundle.config.webhook_id)?;
    match &bundle.proof {
        ActivationProof::LeaseRevoked(proof) => {
            if proof.hub_epoch != bundle.old_hub_epoch
                || proof.node_id != bundle.old_hub_node_id
                || binding.hub_epoch != bundle.old_hub_epoch
                || binding.active_hub_node_id.as_deref() != Some(bundle.old_hub_node_id.as_str())
                || binding.state != PublicWebhookBindingState::Migrating
            {
                return Err(TransferError::InvalidProof);
            }
            // Ed25519 signatures are 64 bytes, or 86 unpadded base64url characters.
            if proof.sig.len() != 86 {
                return Err(TransferError::InvalidProof);
            }
            let public = keys.ed25519_public(&proof.node_id)?;
            let sig = base64::Engine::decode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                &proof.sig,
            )
            .map_err(|_| TransferError::InvalidProof)?;
            identity::verify_ed25519(
                &public,
                &OldHubWebhookLeaseRevoked::signing_bytes(
                    proof.hub_epoch,
                    &proof.node_id,
                    proof.revoked_at_ms,
                ),
                &sig,
            )
            .map_err(|_| TransferError::InvalidProof)
        }
        ActivationProof::ExpiredEpochFence { hub_epoch } => {
            if *hub_epoch == bundle.old_hub_epoch
                && binding.hub_epoch == bundle.old_hub_epoch
                && binding.active_hub_node_id.is_none()
                && binding.expired
            {
                Ok(())
            } else {
                Err(TransferError::InvalidProof)
            }
        }
    }
}

/// Webhook ingress start after host recovery, in the order the quarantine needs: recover every transfer journal
/// first, then open the optional isolated listener (`GOAT2_WEBHOOK_LISTEN_ADDR`) and the connection to the relays, and
/// only then start the runner's outbox consumer, so no consumer pass runs while a journal is still being reconciled.
/// No relay is connected yet, so a quarantined journal is deferred here and recovered once one is.
pub fn start_webhook_ingress(host: &crate::core::Host, gateway: Arc<GatewayStore>) {
    let data_dir = &host.options().data_dir;
    let relay = LivePenWebhookRelayControl::new(data_dir, gateway.clone());
    relay.recover();
    if let Some(listener) = goat2_host_core::gateway::isolated_webhook_listener::spawn_from_env(
        gateway.clone(),
        host.approval_values().clone(),
    ) {
        host.track(&listener);
    }
    if let Some(task) = relay.start(host.approval_values().clone()) {
        host.track(&task);
    }
    host.start_scheduler_webhook_consumer(gateway);
}

fn log_recovery(result: Result<RecoveryReport, TransferError>) {
    match result {
        Ok(report) => {
            for issue in &report.issues {
                tracing::warn!(transfer_id = %issue.transfer_id, error = %issue.error, "webhook transfer recovery deferred");
            }
            if report.activated
                + report.rolled_back
                + report.deferred
                + report.retired
                + report.aborted
                > 0
            {
                tracing::info!(
                    activated = report.activated,
                    rolled_back = report.rolled_back,
                    deferred = report.deferred,
                    retired = report.retired,
                    aborted = report.aborted,
                    "webhook transfer journals recovered"
                );
            }
        }
        Err(error) => tracing::warn!(%error, "webhook transfer journal scan failed"),
    }
}

#[cfg(test)]
mod tests;
