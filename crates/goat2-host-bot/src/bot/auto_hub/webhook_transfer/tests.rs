use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::public_webhook::{PUBLIC_WEBHOOK_RETRY_AFTER_SECS, WebhookEdgeAck};
use goat2_host_core::gateway::edge::edge_ack_for;
use goat2_host_core::gateway::store::GatewayStore;
use goat2_host_core::gateway::transfer::StagedWebhookImport;
use goat2_host_core::gateway::webhooks::{
    GITHUB_REPLAY_RETENTION_SECS, InboundWebhookRequest, WebhookEndpoint, WebhookIngressGateway,
    compute_github_signature,
};
use goat2_host_ports::scheduled_tasks::webhook_transfer::{
    import_webhook_task, snapshot_webhook_task,
};
use goat2_host_ports::scheduled_tasks::{
    LastRunStatus, ScheduleStore, StoredNotificationPolicy, StoredSchedule, StoredTiming,
    TaskRecord, WebhookDeliveryRecord,
};
use goat2_pen_proto::identity::{PenIdentity, verify_ed25519};

use super::recovery::recover_with;
use super::*;

const START_MS: u64 = 1_764_624_000_000;
const SECRET: &str = "PORTABLE_WEBHOOK_PLAINTEXT_SECRET_CANARY_7f4e19";

struct FakeRelay {
    state: Mutex<FakeRelayState>,
}

#[derive(Default)]
struct FakeRelayState {
    bindings: BTreeMap<String, RelayBinding>,
    unavailable: bool,
    fail_holds: bool,
    fail_releases: bool,
    holds: usize,
    published: Vec<WebhookBindUpdate>,
}

impl FakeRelay {
    fn new(webhook_id: &str, old: &PenIdentity, epoch: u64) -> Self {
        let mut bindings = BTreeMap::new();
        bindings.insert(
            webhook_id.into(),
            RelayBinding {
                hub_epoch: epoch,
                active_hub_node_id: Some(old.node_id()),
                state: PublicWebhookBindingState::Active,
                expired: false,
            },
        );
        Self {
            state: Mutex::new(FakeRelayState {
                bindings,
                ..Default::default()
            }),
        }
    }

    fn set_binding(&self, webhook_id: &str, binding: RelayBinding) {
        self.state
            .lock()
            .unwrap()
            .bindings
            .insert(webhook_id.into(), binding);
    }

    fn set_unreachable(&self, unreachable: bool) {
        self.state.lock().unwrap().unavailable = unreachable;
    }

    fn set_hold_fails(&self, fails: bool) {
        self.state.lock().unwrap().fail_holds = fails;
    }

    fn set_release_fails(&self, fails: bool) {
        self.state.lock().unwrap().fail_releases = fails;
    }

    /// The relay lifted the hold: the binding is back on `node` at `epoch`, active.
    fn back_on(&self, webhook_id: &str, node: &PenIdentity, epoch: u64) {
        self.set_binding(
            webhook_id,
            RelayBinding {
                hub_epoch: epoch,
                active_hub_node_id: Some(node.node_id()),
                state: PublicWebhookBindingState::Active,
                expired: false,
            },
        );
    }
}

impl WebhookRelayControl for FakeRelay {
    fn hold(
        &self,
        webhook_id: &str,
        _target_node_id: &str,
        proof: &OldHubWebhookLeaseRevoked,
    ) -> Result<(), TransferError> {
        let mut state = self.state.lock().unwrap();
        if state.unavailable || state.fail_holds {
            return Err(TransferError::RelayUnavailable);
        }
        let binding = state
            .bindings
            .get_mut(webhook_id)
            .ok_or(TransferError::RelayState)?;
        if binding.hub_epoch != proof.hub_epoch {
            return Err(TransferError::RelayState);
        }
        binding.state = PublicWebhookBindingState::Migrating;
        state.holds += 1;
        Ok(())
    }

    fn release(&self, webhook_id: &str, hub_epoch: u64) -> Result<(), TransferError> {
        let mut state = self.state.lock().unwrap();
        if state.unavailable || state.fail_releases {
            return Err(TransferError::RelayUnavailable);
        }
        let binding = state
            .bindings
            .get_mut(webhook_id)
            .ok_or(TransferError::RelayState)?;
        if binding.hub_epoch != hub_epoch {
            return Err(TransferError::RelayState);
        }
        binding.state = PublicWebhookBindingState::Active;
        Ok(())
    }

    fn binding(&self, webhook_id: &str) -> Result<RelayBinding, TransferError> {
        let state = self.state.lock().unwrap();
        if state.unavailable {
            return Err(TransferError::RelayUnavailable);
        }
        state
            .bindings
            .get(webhook_id)
            .cloned()
            .ok_or(TransferError::RelayState)
    }

    fn publish_bind_update(&self, update: &WebhookBindUpdate) -> Result<(), TransferError> {
        let mut state = self.state.lock().unwrap();
        if state.unavailable {
            return Err(TransferError::RelayUnavailable);
        }
        state.published.push(update.clone());
        state.bindings.insert(
            update.webhook_id.clone(),
            RelayBinding {
                hub_epoch: update.hub_epoch,
                active_hub_node_id: Some(update.hub_node_id.clone()),
                state: PublicWebhookBindingState::Active,
                expired: false,
            },
        );
        Ok(())
    }
}

struct FakeSigner<'a>(&'a PenIdentity);

impl NodeSigner for FakeSigner<'_> {
    fn node_id(&self) -> Result<String, TransferError> {
        Ok(self.0.node_id())
    }

    fn sign(&self, message: &[u8]) -> Result<String, TransferError> {
        Ok(URL_SAFE_NO_PAD.encode(
            self.0
                .sign_ed25519(message)
                .map_err(|_| TransferError::IdentityUnavailable)?,
        ))
    }
}

struct FakeKeys {
    own_private: [u8; 32],
    public: BTreeMap<String, ([u8; 32], [u8; 32])>,
}

impl FakeKeys {
    fn new(own: &PenIdentity, peers: &[&PenIdentity]) -> Self {
        Self {
            own_private: *own.noise_priv(),
            public: peers
                .iter()
                .map(|id| (id.node_id(), (*id.sign_pub(), *id.noise_pub())))
                .collect(),
        }
    }
}

impl PeerKeys for FakeKeys {
    fn x25519_public(&self, node_id: &str) -> Result<[u8; 32], TransferError> {
        self.public
            .get(node_id)
            .map(|keys| keys.1)
            .ok_or(TransferError::PeerKeyUnavailable)
    }

    fn ed25519_public(&self, node_id: &str) -> Result<[u8; 32], TransferError> {
        self.public
            .get(node_id)
            .map(|keys| keys.0)
            .ok_or(TransferError::PeerKeyUnavailable)
    }

    fn own_x25519_secret(&self) -> Result<[u8; 32], TransferError> {
        Ok(self.own_private)
    }
}

struct World {
    _temp: tempfile::TempDir,
    source_dir: std::path::PathBuf,
    target_dir: std::path::PathBuf,
    source_gateway: Arc<GatewayStore>,
    target_gateway: Arc<GatewayStore>,
    source_ingress: WebhookIngressGateway,
    old: PenIdentity,
    target: PenIdentity,
    relay: FakeRelay,
    now: Arc<AtomicU64>,
    secret: WebhookSecret,
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source_dir = temp.path().join("source");
        let target_dir = temp.path().join("target");
        let old = PenIdentity::from_seeds([11; 32], [12; 32]).unwrap();
        let target = PenIdentity::from_seeds([21; 32], [22; 32]).unwrap();
        let mut source_tasks = ScheduleStore::open(&source_dir).unwrap();
        source_tasks.insert_task(&task("hook", false)).unwrap();
        let delivery = scheduled_delivery("delivery-1");
        source_tasks.intake_webhook(&delivery).unwrap();
        source_tasks
            .finish_webhook(&delivery.id, true, None)
            .unwrap();
        drop(source_tasks);
        drop(ScheduleStore::open(&target_dir).unwrap());

        let source_gateway =
            Arc::new(GatewayStore::open(source_dir.join("gateway.sqlite")).unwrap());
        let target_gateway =
            Arc::new(GatewayStore::open(target_dir.join("gateway.sqlite")).unwrap());
        let now = Arc::new(AtomicU64::new(START_MS));
        let clock_now = Arc::clone(&now);
        let source_ingress = WebhookIngressGateway::with_store(
            Arc::new(move || clock_now.load(Ordering::SeqCst)),
            Arc::clone(&source_gateway),
        )
        .unwrap();
        let secret = WebhookSecret::new(SECRET.as_bytes().to_vec()).unwrap();
        source_ingress
            .register_endpoint(WebhookEndpoint::github("hook", secret.clone()))
            .unwrap();
        let relay = FakeRelay::new("hook", &old, 7);
        Self {
            _temp: temp,
            source_dir,
            target_dir,
            source_gateway,
            target_gateway,
            source_ingress,
            old,
            target,
            relay,
            now,
            secret,
        }
    }

    /// A `World` whose routine is a URL-token routine (no signature) with its own URL-token endpoint, as the
    /// routine sync registers it (the credential is the routine's URL token).
    fn with_url_token_routine() -> Self {
        let world = Self::new();
        let mut tasks = ScheduleStore::open(&world.source_dir).unwrap();
        let mut routine = tasks.get_task("hook").unwrap().unwrap();
        if let StoredSchedule::Webhook { signature, .. } = &mut routine.schedule {
            *signature = None;
        }
        tasks.update_task(&routine).unwrap();
        drop(tasks);
        let token = routine.webhook_token.unwrap();
        world
            .source_ingress
            .register_endpoint(WebhookEndpoint::bearer_or_path_secret(
                "hook",
                WebhookSecret::new(token.into_bytes()).unwrap(),
            ))
            .unwrap();
        world
    }

    fn request(&self, delivery_id: &str) -> InboundWebhookRequest {
        github_request("hook", &self.secret, delivery_id)
    }

    fn export(
        &self,
        transfer_id: &str,
        portable: bool,
    ) -> Result<PortableWebhookBundle, TransferError> {
        let signer = FakeSigner(&self.old);
        let keys = FakeKeys::new(&self.old, &[&self.old, &self.target]);
        export_portable_webhook(
            &self.source_dir,
            &self.source_gateway,
            &PortableTransferRequest {
                transfer_id: transfer_id.into(),
                task_id: "hook".into(),
                target_hub_node_id: self.target.node_id(),
                old_hub_epoch: 7,
                now_ms: self.now.load(Ordering::SeqCst),
                portable_webhooks: portable,
            },
            &self.relay,
            &signer,
            &keys,
        )
    }

    fn stage(
        &self,
        bundle: &PortableWebhookBundle,
        portable: bool,
    ) -> Result<TransferJournal, TransferError> {
        let signer = FakeSigner(&self.target);
        let keys = FakeKeys::new(&self.target, &[&self.old, &self.target]);
        stage_portable_webhook(
            &self.target_dir,
            &self.target_gateway,
            bundle,
            portable,
            &self.relay,
            &signer,
            &keys,
        )
    }

    fn activate(&self, transfer_id: &str) -> Result<TransferJournal, TransferError> {
        let signer = FakeSigner(&self.target);
        let keys = FakeKeys::new(&self.target, &[&self.old, &self.target]);
        activate_portable_webhook(
            &self.target_dir,
            &self.target_gateway,
            transfer_id,
            &self.relay,
            &signer,
            &keys,
            self.now.load(Ordering::SeqCst),
        )
    }

    fn recover(&self) -> Result<RecoveryReport, TransferError> {
        let signer = FakeSigner(&self.target);
        let keys = FakeKeys::new(&self.target, &[&self.old, &self.target]);
        recover_with(
            &self.target_dir,
            &self.target_gateway,
            &self.relay,
            &signer,
            &keys,
            self.now.load(Ordering::SeqCst),
        )
    }

    fn recover_source(&self) -> Result<RecoveryReport, TransferError> {
        let signer = FakeSigner(&self.old);
        let keys = FakeKeys::new(&self.old, &[&self.old, &self.target]);
        recover_with(
            &self.source_dir,
            &self.source_gateway,
            &self.relay,
            &signer,
            &keys,
            self.now.load(Ordering::SeqCst),
        )
    }

    fn target_ingress(&self) -> WebhookIngressGateway {
        let now = Arc::clone(&self.now);
        WebhookIngressGateway::with_store(
            Arc::new(move || now.load(Ordering::SeqCst)),
            Arc::clone(&self.target_gateway),
        )
        .unwrap()
    }
}

fn task(id: &str, gated: bool) -> TaskRecord {
    TaskRecord {
        id: id.into(),
        project_id: "project".into(),
        title: "Portable hook".into(),
        prompt: "Handle it".into(),
        enabled: true,
        bound_thread_id: Some("thr_source".into()),
        fresh_session: false,
        // A GitHub-signed routine, matching the GitHub endpoint `World` registers for it.
        schedule: StoredSchedule::Webhook {
            signature: Some(goat2_host_ports::scheduled_tasks::StoredWebhookSignature {
                header: "X-Hub-Signature-256".into(),
                prefix: Some("sha256=".into()),
                encoding: Some("hex".into()),
                required: None,
                secret_set: true,
                secret_ref: None,
                scheme: Some("github".into()),
            }),
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
            allow_checks_without_pull_request: None,
            capture_mode: None,
        },
        notification_policy: StoredNotificationPolicy::AllRuns,
        next_run_at_ms: None,
        last_run_status: LastRunStatus::Never,
        last_run: None,
        recent_runs: Vec::new(),
        last_run_error: None,
        run_count: 0,
        last_run_at_ms: None,
        webhook_token: Some("opaque-task-token".into()),
        webhook_secret_digest: Some("digest".into()),
        webhook_signature_secret_ref: Some("external/reference".into()),
        creator_model_selection: None,
        creator_runtime_mode: None,
        creator_cwd: None,
        creator_project_id: None,
        gate_script: gated.then(|| "exit 0".into()),
        gate_timeout_ms: None,
        timing: StoredTiming::default(),
        created_at_ms: START_MS as i64 - 10_000,
        updated_at_ms: START_MS as i64 - 9_000,
        starts_at_ms: None,
        expires_at_ms: None,
    }
}

fn scheduled_delivery(id: &str) -> WebhookDeliveryRecord {
    WebhookDeliveryRecord {
        id: id.into(),
        task_id: "hook".into(),
        received_at_ms: START_MS as i64,
        method: "POST".into(),
        content_type: None,
        body_bytes: 22,
        outcome: "pending".into(),
        signature_verified: true,
        pending_window: Some(true),
        firing_accepted: Some(false),
        missing_fields: Vec::new(),
        error: None,
        request: None,
    }
}

fn github_request(id: &str, secret: &WebhookSecret, delivery: &str) -> InboundWebhookRequest {
    let body = format!(r#"{{"delivery":"{delivery}"}}"#).into_bytes();
    let mut headers = BTreeMap::new();
    headers.insert(
        "X-Hub-Signature-256".into(),
        compute_github_signature(secret, &body),
    );
    headers.insert("X-GitHub-Delivery".into(), delivery.into());
    InboundWebhookRequest::new(id, headers, body)
}

#[test]
fn full_six_part_transfer_serves_target_preserves_replay_and_retires_source() {
    let world = World::new();
    let original = world.request("github-delivery-1");
    assert_eq!(
        edge_ack_for(&world.source_ingress.verify_delivery(&original)),
        WebhookEdgeAck::Stored
    );
    let source_task = snapshot_webhook_task(&world.source_dir, "hook")
        .unwrap()
        .unwrap();
    assert_eq!(source_task.admissions.len(), 1);
    assert_eq!(source_task.deliveries.len(), 1);

    let bundle = world.export("transfer-full", true).unwrap();
    let json = bundle.to_json().unwrap();
    let json_text = std::str::from_utf8(&json).unwrap();
    let debug = format!("{bundle:?}");
    assert!(!json_text.contains(SECRET));
    assert!(!debug.contains(SECRET));
    assert!(!debug.contains(&bundle.sealed_secret.ciphertext));
    assert_eq!(bundle.task.admissions.len(), 1);
    assert_eq!(bundle.task.deliveries.len(), 1);
    assert_eq!(bundle.outbox.len(), 1);
    // Its signature and its id, and both once more for what a relay may bring later.
    let kinds = ["sha256:", "id:", "relay-seen:"].map(|kind| {
        let keys = bundle.replay_nonces.iter();
        keys.filter(|(key, _)| key.starts_with(kind)).count()
    });
    assert_eq!((kinds, bundle.replay_nonces.len()), ([1, 1, 2], 4));
    assert_eq!(bundle.config.webhook_id, "hook");
    assert_eq!(bundle.scheme, WebhookSchemeTransfer::GitHub);
    let decoded = PortableWebhookBundle::from_json(&json).unwrap();

    let journal = world.stage(&decoded, true).unwrap();
    assert_eq!(journal.state, TransferJournalState::GatewayQuarantined);
    let journal_text =
        std::fs::read_to_string(TransferJournal::path(&world.target_dir, "transfer-full").unwrap())
            .unwrap();
    assert!(!journal_text.contains(SECRET));
    assert!(!journal_text.contains(&bundle.sealed_secret.ciphertext));
    assert!(
        !snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .enabled
    );
    assert!(
        world
            .target_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );

    let journal = world.activate("transfer-full").unwrap();
    assert_eq!(journal.state, TransferJournalState::Activated);
    assert_eq!(
        world.activate("transfer-full").unwrap().state,
        TransferJournalState::Activated
    );
    assert_eq!(
        world.stage(&decoded, true).unwrap().state,
        TransferJournalState::Activated
    );
    let target_task = snapshot_webhook_task(&world.target_dir, "hook")
        .unwrap()
        .unwrap();
    assert!(target_task.task.enabled);
    assert_eq!(target_task.admissions, bundle.task.admissions);
    assert_eq!(target_task.deliveries, bundle.task.deliveries);
    assert_eq!(world.target_gateway.pending_webhooks(64).unwrap().len(), 1);
    assert_eq!(
        world
            .target_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .unwrap()
            .secret
            .as_bytes(),
        SECRET.as_bytes()
    );

    world.now.fetch_add(
        (GITHUB_REPLAY_RETENTION_SECS - 3_600) * 1000,
        Ordering::SeqCst,
    );
    let target = world.target_ingress();
    assert_eq!(
        edge_ack_for(&target.verify_delivery(&original)),
        WebhookEdgeAck::Duplicate
    );
    assert_eq!(WebhookEdgeAck::Duplicate.http_status(), 409);
    let fresh = world.request("github-delivery-fresh");
    assert_eq!(
        edge_ack_for(&target.verify_delivery(&fresh)),
        WebhookEdgeAck::Stored
    );

    retire_source_after_activation(&world.source_dir, &world.source_gateway, &journal).unwrap();
    assert!(
        world
            .source_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none()
    );
    assert!(
        snapshot_webhook_task(&world.source_dir, "hook")
            .unwrap()
            .is_none()
    );
    let published = world.relay.state.lock().unwrap().published.clone();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].hub_epoch, 8);
    assert_eq!(published[0].hub_node_id, world.target.node_id());
    verify_ed25519(
        world.target.sign_pub(),
        &WebhookBindUpdate::signing_bytes(
            "hook",
            8,
            &world.target.node_id(),
            published[0].issued_at_ms,
        ),
        &URL_SAFE_NO_PAD.decode(&published[0].sig).unwrap(),
    )
    .unwrap();
}

#[test]
fn consumer_sees_no_staged_rows_until_promotion() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    let bundle = world.export("transfer-race", true).unwrap();

    // Stop after the task transaction first (taken under the transfer's import fence, as staging does): even its
    // pending admission is inert and no outbox row exists.
    world
        .target_gateway
        .fence_webhook_for_import("hook", "transfer-race")
        .unwrap();
    import_webhook_task(&world.target_dir, &bundle.task, "transfer-race").unwrap();
    let mut journal = TransferJournal::new(&bundle);
    journal.state = TransferJournalState::TasksImported;
    journal.save(&world.target_dir).unwrap();
    for _ in 0..100 {
        assert!(
            world
                .target_gateway
                .pending_webhooks(64)
                .unwrap()
                .is_empty()
        );
    }
    assert!(
        !snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .enabled
    );

    world
        .target_gateway
        .stage_webhook_transfer(
            "transfer-race",
            &StagedWebhookImport {
                config: bundle.config.clone(),
                scheme: bundle.scheme.into(),
                timestamp_in_signed_payload: bundle.timestamp_in_signed_payload,
                sealed_secret: bundle.sealed_secret.clone(),
                sealed_url_secret: bundle.sealed_url_secret.clone(),
                public_route: bundle.public_route.clone(),
                replay_nonces: bundle.replay_nonces.clone(),
                outbox: bundle.outbox.clone(),
            },
            START_MS,
        )
        .unwrap();
    journal.state = TransferJournalState::GatewayQuarantined;
    journal.save(&world.target_dir).unwrap();

    let activated = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let reader = {
        let gateway = Arc::clone(&world.target_gateway);
        let target_dir = world.target_dir.clone();
        let activated = Arc::clone(&activated);
        std::thread::spawn(move || {
            let mut reads = 0usize;
            while !activated.load(Ordering::SeqCst) {
                let pending = gateway.pending_webhooks(64).unwrap();
                if pending.len() == 1 {
                    // Promotion won the race with the main thread's completion flag. The consumer finishes a
                    // delivery of a disabled task as failed, so a visible row must already have an enabled task.
                    assert!(
                        snapshot_webhook_task(&target_dir, "hook")
                            .unwrap()
                            .unwrap()
                            .task
                            .enabled,
                        "promoted row visible while the imported task is disabled"
                    );
                    return reads;
                }
                assert!(pending.is_empty());
                reads += 1;
                if reads == 1 {
                    ready_tx.send(()).unwrap();
                }
                std::thread::yield_now();
            }
            assert_eq!(gateway.pending_webhooks(64).unwrap().len(), 1);
            reads
        })
    };
    ready_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    world.activate("transfer-race").unwrap();
    activated.store(true, Ordering::SeqCst);
    assert!(reader.join().unwrap() > 0);
    assert!(
        snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .enabled
    );
}

#[test]
fn boot_recovery_promotes_when_remote_epoch_is_already_active_here() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    let bundle = world.export("transfer-recover-active", true).unwrap();
    world.stage(&bundle, true).unwrap();
    world.relay.set_binding(
        "hook",
        RelayBinding {
            hub_epoch: 8,
            active_hub_node_id: Some(world.target.node_id()),
            state: PublicWebhookBindingState::Active,
            expired: false,
        },
    );
    let report = world.recover().unwrap();
    assert_eq!(report.activated, 1);
    assert_eq!(
        TransferJournal::load(&world.target_dir, "transfer-recover-active")
            .unwrap()
            .state,
        TransferJournalState::Activated
    );
    assert_eq!(world.target_gateway.pending_webhooks(64).unwrap().len(), 1);
    assert!(
        snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .enabled
    );
    assert!(world.relay.state.lock().unwrap().published.is_empty());
}

#[test]
fn boot_recovery_rolls_back_old_epoch_and_keeps_quarantine_when_relay_is_unreachable() {
    let rollback = World::new();
    rollback
        .source_ingress
        .verify_delivery(&rollback.request("github-delivery-1"))
        .unwrap();
    let bundle = rollback.export("transfer-recover-old", true).unwrap();
    rollback.stage(&bundle, true).unwrap();
    // Held for this move at the old epoch: the move may be under way, so nothing is touched.
    assert_eq!(rollback.recover().unwrap().deferred, 1);
    assert_eq!(
        rollback
            .target_gateway
            .staged_webhook_transfer_ids()
            .unwrap(),
        vec!["transfer-recover-old"]
    );
    rollback.relay.back_on("hook", &rollback.old, 7);
    let report = rollback.recover().unwrap();
    assert_eq!(report.rolled_back, 1);
    assert!(
        snapshot_webhook_task(&rollback.target_dir, "hook")
            .unwrap()
            .is_none()
    );
    assert!(
        rollback
            .target_gateway
            .staged_webhook_transfer_ids()
            .unwrap()
            .is_empty()
    );
    assert!(
        rollback
            .target_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );

    let deferred = World::new();
    deferred
        .source_ingress
        .verify_delivery(&deferred.request("github-delivery-1"))
        .unwrap();
    let bundle = deferred.export("transfer-recover-offline", true).unwrap();
    deferred.stage(&bundle, true).unwrap();
    deferred.relay.set_unreachable(true);
    let report = deferred.recover().unwrap();
    assert_eq!(report.deferred, 1);
    assert_eq!(
        deferred
            .target_gateway
            .staged_webhook_transfer_ids()
            .unwrap(),
        vec!["transfer-recover-offline"]
    );
    assert!(
        deferred
            .target_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );
    assert!(
        !snapshot_webhook_task(&deferred.target_dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .enabled
    );
}

#[test]
fn boot_recovery_covers_post_promotion_and_partial_endpoint_crashes() {
    let promoted = World::new();
    promoted
        .source_ingress
        .verify_delivery(&promoted.request("github-delivery-1"))
        .unwrap();
    let bundle = promoted.export("transfer-after-promote", true).unwrap();
    let mut journal = promoted.stage(&bundle, true).unwrap();
    journal.state = TransferJournalState::Activating;
    journal.save(&promoted.target_dir).unwrap();
    promoted
        .target_gateway
        .activate_staged_webhook(
            "transfer-after-promote",
            "hook",
            &promoted.secret,
            None,
            None,
        )
        .unwrap();
    assert_eq!(
        promoted
            .target_gateway
            .promote_webhook_outbox_staging("transfer-after-promote")
            .unwrap(),
        1
    );
    promoted.relay.set_binding(
        "hook",
        RelayBinding {
            hub_epoch: 8,
            active_hub_node_id: Some(promoted.target.node_id()),
            state: PublicWebhookBindingState::Active,
            expired: false,
        },
    );
    assert_eq!(promoted.recover().unwrap().activated, 1);
    assert!(
        snapshot_webhook_task(&promoted.target_dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .enabled
    );

    let partial = World::new();
    let bundle = partial.export("transfer-partial-endpoint", true).unwrap();
    let mut journal = partial.stage(&bundle, true).unwrap();
    journal.state = TransferJournalState::Activating;
    journal.save(&partial.target_dir).unwrap();
    partial
        .target_gateway
        .activate_staged_webhook(
            "transfer-partial-endpoint",
            "hook",
            &partial.secret,
            None,
            None,
        )
        .unwrap();
    // Still held for this move: recovery waits. Once the source took the webhook back, the import is undone.
    assert_eq!(partial.recover().unwrap().deferred, 1);
    partial.relay.back_on("hook", &partial.old, 7);
    assert_eq!(partial.recover().unwrap().rolled_back, 1);
    assert!(
        partial
            .target_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none()
    );
    assert!(
        snapshot_webhook_task(&partial.target_dir, "hook")
            .unwrap()
            .is_none()
    );
}

#[test]
fn pre_quarantine_journals_roll_back_without_asking_the_relay() {
    for state in [
        TransferJournalState::Staged,
        TransferJournalState::TasksImported,
    ] {
        let world = World::new();
        let bundle = world.export("transfer-early", true).unwrap();
        world
            .target_gateway
            .fence_webhook_for_import("hook", "transfer-early")
            .unwrap();
        if state == TransferJournalState::TasksImported {
            import_webhook_task(&world.target_dir, &bundle.task, "transfer-early").unwrap();
        }
        let mut journal = TransferJournal::new(&bundle);
        journal.state = state;
        journal.save(&world.target_dir).unwrap();
        world.relay.set_unreachable(true);
        assert_eq!(world.recover().unwrap().rolled_back, 1);
        assert!(
            snapshot_webhook_task(&world.target_dir, "hook")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            TransferJournal::load(&world.target_dir, "transfer-early")
                .unwrap()
                .state,
            TransferJournalState::RolledBack
        );
        assert!(
            world
                .target_gateway
                .webhook_transfer_fence("hook")
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn default_refusal_gate_script_bad_signature_and_unavailable_relay_stage_nothing() {
    let world = World::new();
    assert!(matches!(
        world.export("transfer-disabled", false),
        Err(TransferError::PortableWebhooksDisabled)
    ));
    assert_eq!(world.relay.state.lock().unwrap().holds, 0);
    world.relay.set_unreachable(true);
    assert!(matches!(
        world.export("transfer-offline", true),
        Err(TransferError::RelayUnavailable)
    ));
    world.relay.set_unreachable(false);

    let gated = World::new();
    let mut store = ScheduleStore::open(&gated.source_dir).unwrap();
    store.delete_task("hook").unwrap();
    store.insert_task(&task("hook", true)).unwrap();
    drop(store);
    assert!(matches!(
        gated.export("transfer-gated", true),
        Err(TransferError::GateScriptLocalOnly)
    ));
    assert_eq!(gated.relay.state.lock().unwrap().holds, 0);

    let mut bundle = world.export("transfer-bad-proof", true).unwrap();
    if let ActivationProof::LeaseRevoked(proof) = &mut bundle.proof {
        proof.sig = URL_SAFE_NO_PAD.encode(world.target.sign_ed25519(b"wrong proof").unwrap());
    }
    assert_eq!(world.stage(&bundle, true), Err(TransferError::InvalidProof));
    assert!(
        world
            .target_gateway
            .staged_webhook_transfer_ids()
            .unwrap()
            .is_empty()
    );
    assert!(
        snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .is_none()
    );
    assert!(
        !TransferJournal::path(&world.target_dir, "transfer-bad-proof")
            .unwrap()
            .exists()
    );

    // The source fence of the refused transfer stays until it is aborted; only then may another transfer export.
    assert_eq!(
        world.export("transfer-target-disabled", true).unwrap_err(),
        TransferError::Fenced
    );
    // An exported bundle aborts only on relay proof that the binding is back on the source.
    world.relay.back_on("hook", &world.old, 7);
    assert!(
        abort_portable_export(
            &world.source_dir,
            &world.source_gateway,
            "hook",
            "transfer-bad-proof",
            &world.relay,
        )
        .unwrap()
    );
    let bundle = world.export("transfer-target-disabled", true).unwrap();
    assert!(matches!(
        world.stage(&bundle, false),
        Err(TransferError::PortableWebhooksDisabled)
    ));
    assert!(
        world
            .target_gateway
            .staged_webhook_transfer_ids()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn seal_open_round_trip_and_wrong_key_tamper_or_associated_data_fail() {
    let target = PenIdentity::from_seeds([31; 32], [32; 32]).unwrap();
    let wrong = PenIdentity::from_seeds([41; 32], [42; 32]).unwrap();
    let secret = WebhookSecret::new(SECRET.as_bytes().to_vec()).unwrap();
    let sealed = crypto::seal_webhook_secret(
        &secret,
        "transfer-crypto",
        &target.node_id(),
        target.noise_pub(),
    )
    .unwrap();
    let opened = crypto::open_webhook_secret(
        &sealed,
        "transfer-crypto",
        &target.node_id(),
        target.noise_priv(),
    )
    .unwrap();
    assert_eq!(opened.as_bytes(), secret.as_bytes());
    assert!(!format!("{sealed:?}").contains(SECRET));
    assert!(!format!("{sealed:?}").contains(&sealed.ciphertext));
    assert!(matches!(
        crypto::open_webhook_secret(
            &sealed,
            "transfer-crypto",
            &target.node_id(),
            wrong.noise_priv()
        ),
        Err(TransferError::Crypto)
    ));
    assert!(matches!(
        crypto::open_webhook_secret(
            &sealed,
            "another-transfer",
            &target.node_id(),
            target.noise_priv()
        ),
        Err(TransferError::Crypto)
    ));
    let mut tampered = sealed.clone();
    let mut ciphertext = URL_SAFE_NO_PAD.decode(&tampered.ciphertext).unwrap();
    ciphertext[0] ^= 1;
    tampered.ciphertext = URL_SAFE_NO_PAD.encode(ciphertext);
    assert!(matches!(
        crypto::open_webhook_secret(
            &tampered,
            "transfer-crypto",
            &target.node_id(),
            target.noise_priv()
        ),
        Err(TransferError::Crypto)
    ));
}

#[test]
fn journal_atomic_reload_permissions_and_invalid_ids() {
    let temp = tempfile::tempdir().unwrap();
    let old = PenIdentity::from_seeds([51; 32], [52; 32]).unwrap();
    let target = PenIdentity::from_seeds([61; 32], [62; 32]).unwrap();
    let mut journal = TransferJournal {
        version: 1,
        transfer_id: "transfer-journal".into(),
        webhook_id: "hook".into(),
        old_hub_node_id: old.node_id(),
        target_hub_node_id: target.node_id(),
        old_hub_epoch: 7,
        task_created_at_ms: 100,
        expired_epoch_fence: false,
        state: TransferJournalState::Staged,
    };
    journal.save(temp.path()).unwrap();
    assert_eq!(
        TransferJournal::load(temp.path(), "transfer-journal").unwrap(),
        journal
    );
    journal.state = TransferJournalState::TasksImported;
    journal.save(temp.path()).unwrap();
    assert_eq!(
        TransferJournal::load(temp.path(), "transfer-journal")
            .unwrap()
            .state,
        TransferJournalState::TasksImported
    );
    assert!(
        !temp
            .path()
            .join("auto_hub/webhook-transfer-transfer-journal.json.tmp")
            .exists()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode =
            std::fs::metadata(TransferJournal::path(temp.path(), "transfer-journal").unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
        assert_eq!(mode, 0o600);
    }
    for invalid in [
        "",
        ".",
        "..",
        "../escape",
        "a/b",
        "a\\b",
        "bad\nid",
        &"x".repeat(129),
    ] {
        assert_eq!(
            TransferJournal::path(temp.path(), invalid),
            Err(TransferError::InvalidTransferId)
        );
    }
    assert_eq!(PUBLIC_WEBHOOK_RETRY_AFTER_SECS, 5);
}

#[test]
fn relay_expired_epoch_fence_allows_a_departed_old_hub() {
    let world = World::new();
    let mut bundle = world.export("transfer-expired", true).unwrap();
    bundle.proof = ActivationProof::ExpiredEpochFence { hub_epoch: 7 };
    world.relay.set_binding(
        "hook",
        RelayBinding {
            hub_epoch: 7,
            active_hub_node_id: None,
            state: PublicWebhookBindingState::Migrating,
            expired: true,
        },
    );
    world.stage(&bundle, true).unwrap();
    assert_eq!(
        world.activate("transfer-expired").unwrap().state,
        TransferJournalState::Activated
    );
}

/// The source fence: once exported, the source neither dispatches the exported rows nor stores new deliveries
/// (a retryable 503) until it retires; an abort hands the rows back to the source consumer.
#[test]
fn source_fence_blocks_source_consumer_and_ingress_until_abort_or_retire() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    assert_eq!(world.source_gateway.pending_webhooks(64).unwrap().len(), 1);
    let bundle = world.export("transfer-fence", true).unwrap();
    assert_eq!(bundle.outbox.len(), 1);
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );
    let late = world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-late"));
    assert_eq!(edge_ack_for(&late), WebhookEdgeAck::Rejected(503));
    // Another transfer can not take the fence; the same one re-exports idempotently.
    assert_eq!(
        world.export("transfer-other", true).unwrap_err(),
        TransferError::Fenced
    );
    assert!(world.export("transfer-fence", true).is_ok());

    // Until the relay confirms the release there is no proof the target can not activate: the fence stays.
    world.relay.set_release_fails(true);
    assert_eq!(
        abort_portable_export(
            &world.source_dir,
            &world.source_gateway,
            "hook",
            "transfer-fence",
            &world.relay,
        )
        .unwrap_err(),
        TransferError::RelayUnavailable
    );
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );
    world.relay.set_release_fails(false);
    assert!(
        abort_portable_export(
            &world.source_dir,
            &world.source_gateway,
            "hook",
            "transfer-fence",
            &world.relay,
        )
        .unwrap()
    );
    assert_eq!(world.source_gateway.pending_webhooks(64).unwrap().len(), 1);
    // Without its fence the source copy is never retired.
    let journal = TransferJournal {
        state: TransferJournalState::Activated,
        ..TransferJournal::new(&bundle)
    };
    assert!(
        retire_source_after_activation(&world.source_dir, &world.source_gateway, &journal).is_err()
    );
    assert!(
        world
            .source_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_some()
    );
}

/// A delivery the source consumer took before the fence (a pending admission) must finish before the export.
#[test]
fn export_waits_for_an_in_flight_source_delivery() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-started"))
        .unwrap();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-unstarted"))
        .unwrap();
    // The consumer read both rows in one batch and started the first one (a retryable failure left it unfinished).
    let batch = world.source_gateway.pending_webhooks(64).unwrap();
    assert_eq!(batch.len(), 2);
    assert!(
        world
            .source_gateway
            .claim_webhook(&batch[0].delivery_id)
            .unwrap()
    );
    assert_eq!(
        world.export("transfer-drain", true).unwrap_err(),
        TransferError::Draining
    );
    // Under the fence the started row stays visible for its retry; the unstarted row of the same batch can no
    // longer be started here (it belongs to the transfer), and new deliveries are a retryable 503.
    let visible = world.source_gateway.pending_webhooks(64).unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].delivery_id, batch[0].delivery_id);
    assert!(
        !world
            .source_gateway
            .claim_webhook(&batch[1].delivery_id)
            .unwrap()
    );
    assert!(
        world
            .source_gateway
            .claim_webhook(&batch[0].delivery_id)
            .unwrap()
    );
    assert_eq!(
        edge_ack_for(
            &world
                .source_ingress
                .verify_delivery(&world.request("github-delivery-2"))
        ),
        WebhookEdgeAck::Rejected(503)
    );
    // The retry finishes on the source; then the export carries only the row the source never started.
    world
        .source_gateway
        .complete_webhook(&batch[0].delivery_id)
        .unwrap();
    let bundle = world.export("transfer-drain", true).unwrap();
    assert_eq!(bundle.outbox.len(), 1);
    assert_eq!(bundle.outbox[0].delivery_id, batch[1].delivery_id);
    assert_eq!(
        ExportJournal::load(&world.source_dir, "transfer-drain")
            .unwrap()
            .state,
        ExportJournalState::Exported
    );
}

/// Source boot recovery: a crash after the fence is reconciled against the relay (abort when the binding is
/// back here, retire when the target is live at old + 1, keep the fence when unreachable), and a crash between
/// the gateway and the task store during retirement is finished.
#[test]
fn source_exports_are_reconciled_at_boot() {
    // Back at the old epoch, out of the hold: abort and hand the rows back.
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    world.export("transfer-src-abort", true).unwrap();
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );
    world.relay.set_binding(
        "hook",
        RelayBinding {
            hub_epoch: 7,
            active_hub_node_id: Some(world.old.node_id()),
            state: PublicWebhookBindingState::Active,
            expired: false,
        },
    );
    let report = world.recover_source().unwrap();
    assert_eq!(report.aborted, 1);
    assert_eq!(world.source_gateway.pending_webhooks(64).unwrap().len(), 1);
    assert_eq!(
        ExportJournal::load(&world.source_dir, "transfer-src-abort")
            .unwrap()
            .state,
        ExportJournalState::Aborted
    );

    // Unreachable relay: the fence stays.
    let world = World::new();
    world.export("transfer-src-wait", true).unwrap();
    world.relay.set_unreachable(true);
    let report = world.recover_source().unwrap();
    assert_eq!(report.deferred, 1);
    assert!(
        world
            .source_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_some()
    );

    // Target live at old + 1: retire both databases; a crash after the gateway part is finished at boot.
    let world = World::new();
    world.export("transfer-src-retire", true).unwrap();
    world.relay.set_binding(
        "hook",
        RelayBinding {
            hub_epoch: 8,
            active_hub_node_id: Some(world.target.node_id()),
            state: PublicWebhookBindingState::Active,
            expired: false,
        },
    );
    let mut journal = ExportJournal::load(&world.source_dir, "transfer-src-retire").unwrap();
    journal.state = ExportJournalState::Retiring;
    journal.save(&world.source_dir).unwrap();
    world
        .source_gateway
        .retire_exported_webhook("hook", "transfer-src-retire")
        .unwrap();
    assert!(
        snapshot_webhook_task(&world.source_dir, "hook")
            .unwrap()
            .is_some()
    );
    let report = world.recover_source().unwrap();
    assert_eq!(report.retired, 1);
    assert!(
        snapshot_webhook_task(&world.source_dir, "hook")
            .unwrap()
            .is_none()
    );
    assert!(
        world
            .source_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        ExportJournal::load(&world.source_dir, "transfer-src-retire")
            .unwrap()
            .state,
        ExportJournalState::Retired
    );
}

#[test]
fn disabled_bundle_is_not_imported() {
    let world = World::new();
    let mut bundle = world.export("transfer-disabled-import", true).unwrap();
    bundle.task.task.enabled = false;
    assert_eq!(
        world.stage(&bundle, true).unwrap_err(),
        TransferError::TaskDisabled
    );
    assert!(
        world
            .target_gateway
            .staged_webhook_transfer_ids()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn disabled_task_is_not_exported() {
    let world = World::new();
    let mut tasks = ScheduleStore::open(&world.source_dir).unwrap();
    let mut disabled = task("hook", false);
    disabled.enabled = false;
    tasks.update_task(&disabled).unwrap();
    drop(tasks);
    assert_eq!(
        world.export("transfer-disabled", true).unwrap_err(),
        TransferError::TaskDisabled
    );
    assert_eq!(
        world.source_gateway.webhook_transfer_fence("hook").unwrap(),
        None
    );
}

/// Only the old epoch proves the transfer never activated remotely; a newer epoch or the next epoch on another
/// node is ambiguous and the quarantine stays (fenced, invisible) instead of being rolled back.
#[test]
fn boot_recovery_defers_ambiguous_epochs() {
    for (epoch, node) in [(9u64, None), (8u64, Some("another-node".to_owned()))] {
        let world = World::new();
        world
            .source_ingress
            .verify_delivery(&world.request("github-delivery-1"))
            .unwrap();
        let bundle = world.export("transfer-ambiguous", true).unwrap();
        world.stage(&bundle, true).unwrap();
        world.relay.set_binding(
            "hook",
            RelayBinding {
                hub_epoch: epoch,
                active_hub_node_id: node,
                state: PublicWebhookBindingState::Active,
                expired: false,
            },
        );
        let report = world.recover().unwrap();
        assert_eq!((report.rolled_back, report.activated), (0, 0));
        assert_eq!(report.deferred, 1);
        assert_eq!(
            world.target_gateway.staged_webhook_transfer_ids().unwrap(),
            vec!["transfer-ambiguous"]
        );
        assert!(
            snapshot_webhook_task(&world.target_dir, "hook")
                .unwrap()
                .is_some()
        );
    }
}

/// #6402 probe 1: once a bundle has left (Exported), a re-export whose relay hold fails must not hand the exported
/// row back to the source consumer: the target may activate it.
#[test]
fn reexport_hold_failure_keeps_the_exported_fence() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    let bundle = world.export("transfer-rehold", true).unwrap();
    world.stage(&bundle, true).unwrap();
    world.relay.set_hold_fails(true);
    assert!(world.export("transfer-rehold", true).is_err());
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ExportJournal::load(&world.source_dir, "transfer-rehold")
            .unwrap()
            .state,
        ExportJournalState::Exported
    );
    world.relay.set_hold_fails(false);
    world.activate("transfer-rehold").unwrap();
    assert_eq!(world.target_gateway.pending_webhooks(64).unwrap().len(), 1);
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty(),
        "the same delivery is pending on both Hubs"
    );
}

/// #6402 probe 2: an abort after the target activated (before the source retired) is refused and keeps the fence.
#[test]
fn late_abort_after_target_activation_is_refused() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    let bundle = world.export("transfer-late-abort", true).unwrap();
    world.stage(&bundle, true).unwrap();
    world.activate("transfer-late-abort").unwrap();
    assert_eq!(world.target_gateway.pending_webhooks(64).unwrap().len(), 1);
    assert_eq!(
        abort_portable_export(
            &world.source_dir,
            &world.source_gateway,
            "hook",
            "transfer-late-abort",
            &world.relay,
        )
        .unwrap_err(),
        TransferError::RelayState
    );
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ExportJournal::load(&world.source_dir, "transfer-late-abort")
            .unwrap()
            .state,
        ExportJournalState::Exported
    );
}

/// #6402 probe 3: another node active at the old epoch is not proof that the target never activated; recovery
/// keeps the fence.
#[test]
fn recovery_does_not_abort_for_another_node_at_the_old_epoch() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    world.export("transfer-other-node", true).unwrap();
    world.relay.back_on("hook", &world.target, 7);
    let report = world.recover_source().unwrap();
    assert_eq!((report.aborted, report.deferred), (0, 1));
    assert!(
        world
            .source_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_some()
    );
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );
    // Back on the source itself: now the abort is proven.
    world.relay.back_on("hook", &world.old, 7);
    assert_eq!(world.recover_source().unwrap().aborted, 1);
    assert_eq!(world.source_gateway.pending_webhooks(64).unwrap().len(), 1);
}

/// #6402 probe 4: a row the source already admitted (e.g. from before claims existed) is never exported, even when
/// its outbox row reads as unstarted.
#[test]
fn export_never_carries_a_row_with_a_source_admission() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-legacy"))
        .unwrap();
    let row = world.source_gateway.pending_webhooks(64).unwrap().remove(0);
    assert_eq!(
        world.source_gateway.claimed_webhook_rows("hook").unwrap(),
        0
    );
    let mut tasks = ScheduleStore::open(&world.source_dir).unwrap();
    let admitted = scheduled_delivery(&row.delivery_id);
    tasks.intake_webhook(&admitted).unwrap();
    assert_eq!(
        world.export("transfer-legacy", true).unwrap_err(),
        TransferError::Draining
    );
    tasks.finish_webhook(&admitted.id, true, None).unwrap();
    drop(tasks);
    world
        .source_gateway
        .complete_webhook(&row.delivery_id)
        .unwrap();
    let bundle = world.export("transfer-legacy", true).unwrap();
    assert!(bundle.outbox.is_empty());
}

/// The routine sync (boot reconcile or a routine write) leaves a webhook this node is importing to the transfer:
/// no endpoint for the inert imported task, so activation is not refused as "live outside this transfer".
#[test]
fn routine_sync_leaves_an_importing_webhook_to_the_transfer() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    let bundle = world.export("transfer-sync", true).unwrap();
    world.stage(&bundle, true).unwrap();
    let now = Arc::clone(&world.now);
    let clock: goat2_host_core::gateway::share_links::ClockFn =
        Arc::new(move || now.load(Ordering::SeqCst));
    let sync = goat2_host_ports::scheduled_tasks::gateway_sync::GatewayRoutineSync::new(
        Arc::new(world.target_ingress()),
        Arc::clone(&world.target_gateway),
        clock,
    );
    let imported = snapshot_webhook_task(&world.target_dir, "hook")
        .unwrap()
        .unwrap()
        .task;
    goat2_host_ports::scheduled_tasks::WebhookEndpointSync::sync(
        &sync,
        "hook",
        Some(&imported),
        None,
    )
    .unwrap();
    assert!(
        world
            .target_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        world.activate("transfer-sync").unwrap().state,
        TransferJournalState::Activated
    );
    assert_eq!(world.target_gateway.pending_webhooks(64).unwrap().len(), 1);
}

#[path = "ownership_tests.rs"]
mod ownership;

/// A hold whose release the relay can not confirm keeps the export open, and recovery finishes it.
#[test]
fn an_abandoned_export_stays_open_until_the_relay_released_its_hold() {
    let world = World::new();
    world
        .source_ingress
        .register_endpoint(WebhookEndpoint::slack("hook", world.secret.clone()))
        .unwrap();
    // The endpoint does not match the routine, so the export gives up after the hold.
    let relay = &world.relay;
    let fenced = || {
        world
            .source_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_some()
    };
    let journal = || ExportJournal::load(&world.source_dir, "transfer-hold").unwrap();
    relay.set_release_fails(true);
    assert_eq!(
        world.export("transfer-hold", true).unwrap_err(),
        TransferError::EndpointOutOfSync
    );
    assert_eq!(journal().state, ExportJournalState::Fenced);
    assert!(journal().hold_requested && fenced());
    assert_eq!(world.recover_source().unwrap().deferred, 1);
    assert!(fenced());
    relay.set_release_fails(false);
    assert_eq!(world.recover_source().unwrap().aborted, 1);
    assert!(!fenced());
    assert_eq!(
        relay.binding("hook").unwrap().state,
        PublicWebhookBindingState::Active
    );
}

#[path = "live_tests.rs"]
mod live;
