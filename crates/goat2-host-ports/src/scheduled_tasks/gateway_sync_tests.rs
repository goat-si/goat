//! Review fix (pre-verification on 326f1cbcdf): overlapping routine writes reach the gateway in
//! commit order, so an older in-flight sync can never overwrite a newer signing secret.

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{WebhookIngressVerdict, WebhookSignatureEncoding};
use goat2_host_gateway::gateway::store::{GatewayStore, PendingWebhook};
use goat2_host_gateway::gateway::webhooks::{
    InboundWebhookRequest, WebhookIngressGateway, WebhookSecret, compute_webhook_signature,
};

use super::gateway_sync::GatewayRoutineSync;
use super::{
    CreateTaskRequest, ScheduledTaskService, StoredNotificationPolicy, StoredSchedule,
    StoredWebhookSignature, TaskRecord, UpdateTaskRequest, WebhookEndpointSync,
};

type Gate = (mpsc::Sender<()>, mpsc::Receiver<()>);

/// The real gateway sync, except that the first sync after [PausingSync::arm] stops until the test
/// releases it.
struct PausingSync {
    inner: GatewayRoutineSync,
    gate: Mutex<Option<Gate>>,
}

impl PausingSync {
    fn arm(&self, gate: Gate) {
        *self.gate.lock().unwrap() = Some(gate);
    }
}

impl WebhookEndpointSync for PausingSync {
    fn sync(
        &self,
        task_id: &str,
        task: Option<&TaskRecord>,
        new_secret: Option<&str>,
    ) -> Result<(), String> {
        let gate = self.gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        self.inner.sync(task_id, task, new_secret)
    }

    fn enqueue(&self, delivery: &PendingWebhook) -> Result<(), String> {
        self.inner.enqueue(delivery)
    }
}

fn signed_update(svc: &ScheduledTaskService, id: &str, secret: &str) {
    svc.update_task(UpdateTaskRequest {
        id: id.to_owned(),
        webhook_secret: Some(Some(secret.to_owned())),
        ..Default::default()
    })
    .unwrap();
}

fn verdict(
    gateway: &WebhookIngressGateway,
    id: &str,
    key: &[u8],
    body: &str,
) -> WebhookIngressVerdict {
    let secret = WebhookSecret::new(key.to_vec()).unwrap();
    let signature = compute_webhook_signature(
        &secret,
        None,
        body.as_bytes(),
        WebhookSignatureEncoding::Hex,
        None,
    );
    let headers = BTreeMap::from([("x-sig".to_owned(), signature)]);
    let request = InboundWebhookRequest::new(id, headers, body.as_bytes().to_vec());
    gateway.verify_delivery(&request).unwrap().verdict
}

#[test]
fn a_stale_in_flight_sync_never_overwrites_a_newer_signing_secret() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ScheduledTaskService::open(dir.path(), None).unwrap();
    let clock: goat2_host_gateway::gateway::share_links::ClockFn = Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    });
    let db = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    let gateway = Arc::new(WebhookIngressGateway::with_store(clock.clone(), db.clone()).unwrap());
    let sync = Arc::new(PausingSync {
        inner: GatewayRoutineSync::new(gateway.clone(), db, clock),
        gate: Mutex::new(None),
    });
    svc.install_webhook_sync(sync.clone());
    let id = svc
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Signed".into(),
            prompt: "Handle {{body.action}}".into(),
            enabled: true,
            schedule: StoredSchedule::Webhook {
                signature: Some(StoredWebhookSignature {
                    header: "x-sig".into(),
                    prefix: None,
                    encoding: Some("hex".into()),
                    required: None,
                    secret_set: true,
                    secret_ref: None,
                    scheme: Some("hmac".into()),
                }),
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            webhook_secret: Some("key-0".into()),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;

    // Write 1 (key-1) commits and stops inside its gateway sync.
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    sync.arm((entered_tx, release_rx));
    let first = {
        let (svc, id) = (svc.clone(), id.clone());
        std::thread::spawn(move || signed_update(&svc, &id, "key-1"))
    };
    entered_rx.recv().unwrap();

    // Write 2 (key-2) starts while write 1 is still syncing. It must not reach the gateway first.
    let (done_tx, done_rx) = mpsc::channel();
    let second = {
        let (svc, id) = (svc.clone(), id.clone());
        std::thread::spawn(move || {
            signed_update(&svc, &id, "key-2");
            done_tx.send(()).unwrap();
        })
    };
    // Bounded check that write 2 waits behind write 1 (it can only finish early without the
    // serialization this test guards).
    let finished_early = done_rx.recv_timeout(Duration::from_millis(500)).is_ok();
    release_tx.send(()).unwrap();
    first.join().unwrap();
    second.join().unwrap();

    assert_eq!(
        verdict(&gateway, &id, b"key-2", r#"{"n":1}"#),
        WebhookIngressVerdict::Accepted,
        "the newest committed secret is the one the gateway verifies"
    );
    assert_eq!(
        verdict(&gateway, &id, b"key-1", r#"{"n":2}"#),
        WebhookIngressVerdict::RejectedInvalidSignature,
        "the older in-flight secret never overwrote the newer one"
    );
    assert!(!finished_early, "write 2 waited for write 1's gateway sync");
    assert_eq!(
        svc.get_task(&id)
            .unwrap()
            .unwrap()
            .webhook_secret_digest
            .as_deref(),
        Some(super::digest_webhook_secret("key-2").as_str())
    );
}

/// W2-B09 with #6383: a phone's signing-secret rotation goes through the same guarded gateway sync,
/// so the live gateway verifies the new secret at once and refuses the old one.
#[test]
fn a_signing_secret_rotation_is_live_on_the_gateway_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ScheduledTaskService::open(dir.path(), None).unwrap();
    let clock: goat2_host_gateway::gateway::share_links::ClockFn = Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    });
    let db = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    let gateway = Arc::new(WebhookIngressGateway::with_store(clock.clone(), db.clone()).unwrap());
    svc.install_webhook_sync(Arc::new(GatewayRoutineSync::new(
        gateway.clone(),
        db,
        clock,
    )));
    let id = svc
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Signed".into(),
            prompt: "Handle {{body.action}}".into(),
            enabled: true,
            schedule: StoredSchedule::Webhook {
                signature: Some(StoredWebhookSignature {
                    header: "x-sig".into(),
                    prefix: None,
                    encoding: Some("hex".into()),
                    required: None,
                    secret_set: true,
                    secret_ref: None,
                    scheme: Some("hmac".into()),
                }),
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            webhook_secret: Some("key-0".into()),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    assert_eq!(
        verdict(&gateway, &id, b"key-0", r#"{"n":0}"#),
        WebhookIngressVerdict::Accepted
    );

    let out =
        super::pending_rotations::rotate_webhook_token(dir.path(), &svc, "rot-live", &id).unwrap();
    let secret = out.webhook_secret_once.expect("live secret");
    assert_eq!(
        verdict(&gateway, &id, secret.as_bytes(), r#"{"n":1}"#),
        WebhookIngressVerdict::Accepted,
        "the gateway verifies the rotated secret"
    );
    assert_eq!(
        verdict(&gateway, &id, b"key-0", r#"{"n":2}"#),
        WebhookIngressVerdict::RejectedInvalidSignature,
        "the old secret stops working at once"
    );
}

/// #6402: the owner's view of a routine with a relay route shows the whole address, and agent JSON never does.
#[test]
fn a_routine_with_a_relay_route_shows_its_public_address_to_the_owner_only() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ScheduledTaskService::open(dir.path(), None).unwrap();
    let clock: goat2_host_gateway::gateway::share_links::ClockFn = Arc::new(|| 1_000_000);
    let db = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
    let gateway = Arc::new(WebhookIngressGateway::with_store(clock.clone(), db.clone()).unwrap());
    let sync = GatewayRoutineSync::new(gateway, db.clone(), clock);
    svc.install_webhook_sync(Arc::new(sync));
    let created = svc
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Token".into(),
            prompt: "Handle it".into(),
            enabled: true,
            schedule: StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            ..Default::default()
        })
        .unwrap();
    let id = created.scheduled_task_id.clone();
    let owner = |view: super::TaskView| goat2_contracts::ScheduledTaskView::from(view);
    assert_eq!(owner(created).webhook_url, None);

    db.relay_offers()
        .set([("hooks.example.com".to_owned(), 1 << 20)].into());
    let route = db.open_public_route(&id, false, false).unwrap();
    let view = svc.get_task_view(&id).unwrap().unwrap();
    assert!(!serde_json::to_string(&view).unwrap().contains("whpub_"));
    assert!(!format!("{view:?}").contains("whpub_"));
    let shown = owner(view);
    let path = shown.webhook_path.unwrap();
    let url_token = path.rsplit('/').next().unwrap();
    let address = format!("{}/{url_token}", route.address());
    assert_eq!(shown.webhook_url, Some(address));
    assert_eq!(shown.webhook_url_unavailable_reason, None);
}

/// A webhook routine with a start is held like a paused one, and the ticker's pass opens it once the start comes. A
/// start that comes while the host is off is opened by the boot reconcile.
#[test]
fn a_webhook_endpoint_opens_at_the_routines_start() {
    use std::sync::atomic::{AtomicI64, Ordering};

    const START: i64 = 1_800_000_000_000;
    let now = Arc::new(AtomicI64::new(START - 1_000));
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let clock = Arc::clone(&now);
        let svc = ScheduledTaskService::open(
            dir.path(),
            Some(Arc::new(move || clock.load(Ordering::SeqCst))),
        )
        .unwrap();
        let clock = Arc::clone(&now);
        let clock: goat2_host_gateway::gateway::share_links::ClockFn =
            Arc::new(move || clock.load(Ordering::SeqCst).unsigned_abs());
        let db = Arc::new(GatewayStore::open(dir.path().join("gateway.sqlite")).unwrap());
        let gateway =
            Arc::new(WebhookIngressGateway::with_store(clock.clone(), db.clone()).unwrap());
        super::gateway_sync::install(&svc, &gateway, &db, &clock);
        (svc, gateway)
    };
    let held = |gateway: &WebhookIngressGateway, id: &str| gateway.get_config(id).unwrap().held;

    let (svc, gateway) = open();
    let create = |starts_at_ms| {
        svc.create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Hook".into(),
            prompt: "Handle {{body.action}}".into(),
            schedule: StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            },
            starts_at_ms: Some(starts_at_ms),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id
    };
    let (soon, later) = (create(START), create(START + 60_000));
    assert!(held(&gateway, &soon) && held(&gateway, &later));
    assert_eq!(svc.open_started().unwrap(), 0);

    now.store(START, Ordering::SeqCst);
    assert_eq!(svc.open_started().unwrap(), 1);
    assert!(!held(&gateway, &soon) && held(&gateway, &later));
    assert_eq!(svc.open_started().unwrap(), 0, "once");

    drop((svc, gateway));
    now.store(START + 60_000, Ordering::SeqCst);
    let (_svc, gateway) = open();
    assert!(!held(&gateway, &soon) && !held(&gateway, &later));
}
