//! Ownership of a webhook while a transfer holds it, across both WAL databases and the in-memory gateways: the URL
//! token travels sealed, the boot routine sync and owner writes or requests never act on a webhook a transfer
//! owns (including the crash windows between the two databases), and cached endpoints follow the store.

use goat2_host_core::gateway::webhooks::{WebhookAuthScheme, WebhookGatewayError};
use goat2_host_ports::scheduled_tasks::{
    ScheduleError, ScheduledTaskService, UpdateTaskRequest, gateway_sync,
};

use super::*;

const TOKEN: &str = "opaque-task-token";

/// The host's boot order for the routine sync (`gateway::production`): install it and reconcile every routine.
fn booted_service(
    dir: &std::path::Path,
    gateway: &Arc<GatewayStore>,
    now: &Arc<AtomicU64>,
) -> (Arc<ScheduledTaskService>, Arc<WebhookIngressGateway>) {
    let service = ScheduledTaskService::open(dir, None).unwrap();
    let now = Arc::clone(now);
    let clock: goat2_host_core::gateway::share_links::ClockFn =
        Arc::new(move || now.load(Ordering::SeqCst));
    let ingress =
        Arc::new(WebhookIngressGateway::with_store(clock.clone(), Arc::clone(gateway)).unwrap());
    gateway_sync::install(&service, &ingress, gateway, &clock);
    (service, ingress)
}

fn exec_sql(path: std::path::PathBuf, sql: &str) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

fn files_containing(dir: &std::path::Path, needle: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_containing(&path, needle));
        } else if std::fs::read(&path)
            .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            found.push(path);
        }
    }
    found
}

fn enable(id: &str) -> UpdateTaskRequest {
    UpdateTaskRequest {
        id: id.into(),
        enabled: Some(true),
        ..Default::default()
    }
}

/// The URL token is a credential of its own (it need not equal the gateway secret): the bundle and journals never
/// carry it in the clear, a bundle that does is refused, and the target restores it from its own sealed copy.
#[test]
fn the_url_token_travels_only_sealed_and_is_restored_on_the_target() {
    let world = World::new();
    let bundle = world.export("transfer-token", true).unwrap();
    let json = String::from_utf8(bundle.to_json().unwrap()).unwrap();
    assert!(!json.contains(TOKEN), "bundle JSON carries the URL token");
    assert!(!format!("{bundle:?}").contains(TOKEN));
    assert!(bundle.task.task.webhook_token.is_none());

    let mut plaintext = bundle.clone();
    plaintext.task.task.webhook_token = Some(TOKEN.into());
    assert_eq!(
        plaintext.validate().unwrap_err(),
        TransferError::InvalidBundle
    );

    world.stage(&bundle, true).unwrap();
    let imported = snapshot_webhook_task(&world.target_dir, "hook")
        .unwrap()
        .unwrap()
        .task;
    assert_eq!(imported.webhook_token.as_deref(), Some(TOKEN));
    world.activate("transfer-token").unwrap();
    for dir in [&world.source_dir, &world.target_dir] {
        assert!(files_containing(&dir.join("auto_hub"), TOKEN).is_empty());
    }
}

/// Crash on the target after the task import committed and before gateway staging: the boot routine sync runs
/// before transfer recovery, and must neither register an endpoint for the inert import nor let an owner test,
/// replay or enable act on it. Recovery then rolls the import back.
#[test]
fn a_target_crash_between_task_import_and_gateway_staging_is_left_to_recovery() {
    let world = World::with_url_token_routine();
    let bundle = world.export("transfer-crash-import", true).unwrap();
    let gateway_db = world.target_dir.join("gateway.sqlite");
    exec_sql(
        gateway_db.clone(),
        "CREATE TRIGGER fail_staging BEFORE INSERT ON webhook_transfer_staging \
         BEGIN SELECT RAISE(ABORT, 'injected crash'); END;",
    );
    assert_eq!(
        world.stage(&bundle, true).unwrap_err(),
        TransferError::Gateway
    );
    assert_eq!(
        TransferJournal::load(&world.target_dir, "transfer-crash-import")
            .unwrap()
            .state,
        TransferJournalState::TasksImported
    );
    exec_sql(gateway_db, "DROP TRIGGER fail_staging;");

    let (service, ingress) = booted_service(&world.target_dir, &world.target_gateway, &world.now);
    assert!(
        world
            .target_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none(),
        "boot reconcile registered an endpoint for an inert import"
    );
    assert!(ingress.get_scheme("hook").is_none());
    assert!(
        service
            .send_owner_webhook("hook", None, None, None)
            .is_err()
    );
    assert!(
        matches!(
            service.update_task(enable("hook")).unwrap_err(),
            ScheduleError::Conflict(_)
        ),
        "the inert import was enabled during the transfer"
    );
    assert!(
        world
            .target_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );

    let report = world.recover().unwrap();
    assert_eq!((report.rolled_back, report.deferred), (1, 0));
    assert!(
        snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .is_none()
    );
    assert!(
        world
            .target_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_none()
    );
    assert!(
        world
            .target_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none()
    );
}

/// Crash on the source after the gateway retired the webhook and before the task was deleted: the boot routine
/// sync must not register the endpoint again, and recovery finishes the retirement.
#[test]
fn a_source_crash_between_gateway_retirement_and_task_deletion_recreates_nothing() {
    let world = World::with_url_token_routine();
    let bundle = world.export("transfer-crash-retire", true).unwrap();
    world.stage(&bundle, true).unwrap();
    let journal = world.activate("transfer-crash-retire").unwrap();
    let tasks_db = world
        .source_dir
        .join(goat2_host_ports::scheduled_tasks::SCHEDULED_TASKS_DB_FILE);
    exec_sql(
        tasks_db.clone(),
        "CREATE TRIGGER keep_task BEFORE DELETE ON scheduled_tasks \
         BEGIN SELECT RAISE(ABORT, 'injected crash'); END;",
    );
    assert_eq!(
        retire_source_after_activation(&world.source_dir, &world.source_gateway, &journal)
            .unwrap_err(),
        TransferError::ScheduledTasks
    );
    exec_sql(tasks_db, "DROP TRIGGER keep_task;");

    let (service, ingress) = booted_service(&world.source_dir, &world.source_gateway, &world.now);
    assert!(
        world
            .source_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none(),
        "boot reconcile registered the retired endpoint again"
    );
    assert!(ingress.get_scheme("hook").is_none());
    assert!(
        service
            .send_owner_webhook("hook", None, None, None)
            .is_err()
    );
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );

    let report = world.recover_source().unwrap();
    assert_eq!((report.retired, report.deferred), (1, 0));
    assert!(
        snapshot_webhook_task(&world.source_dir, "hook")
            .unwrap()
            .is_none()
    );
}

/// While a transfer owns the webhook, owner writes (update, token rotation, delete, enable) and owner test or
/// replay requests are refused on both sides before anything commits, and work again once it is over.
#[test]
fn owner_writes_and_requests_are_refused_while_a_transfer_owns_the_webhook() {
    let world = World::new();
    let bundle = world.export("transfer-owned", true).unwrap();
    let (source, _) = booted_service(&world.source_dir, &world.source_gateway, &world.now);
    let retitle = UpdateTaskRequest {
        id: "hook".into(),
        title: Some("Renamed during transfer".into()),
        ..Default::default()
    };
    assert!(matches!(
        source.update_task(retitle.clone()).unwrap_err(),
        ScheduleError::Conflict(_)
    ));
    assert!(matches!(
        source.rotate_webhook_token("hook", None).unwrap_err(),
        ScheduleError::Conflict(_)
    ));
    assert!(matches!(
        source.delete_task("hook", None).unwrap_err(),
        ScheduleError::Conflict(_)
    ));
    assert!(matches!(
        source.delete_tasks_for_thread("thr_source").unwrap_err(),
        ScheduleError::Conflict(_)
    ));
    assert!(source.send_owner_webhook("hook", None, None, None).is_err());
    let unchanged = snapshot_webhook_task(&world.source_dir, "hook")
        .unwrap()
        .unwrap()
        .task;
    assert_eq!(unchanged.title, "Portable hook");
    assert_eq!(unchanged.webhook_token.as_deref(), Some(TOKEN));

    world.stage(&bundle, true).unwrap();
    let (target, _) = booted_service(&world.target_dir, &world.target_gateway, &world.now);
    assert!(matches!(
        target.update_task(enable("hook")).unwrap_err(),
        ScheduleError::Conflict(_)
    ));
    assert!(target.send_owner_webhook("hook", None, None, None).is_err());
    assert!(
        world
            .target_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );

    let journal = world.activate("transfer-owned").unwrap();
    target.update_task(retitle).unwrap();
    assert!(target.send_owner_webhook("hook", None, None, None).is_ok());
    retire_source_after_activation(&world.source_dir, &world.source_gateway, &journal).unwrap();
    assert!(
        snapshot_webhook_task(&world.source_dir, "hook")
            .unwrap()
            .is_none()
    );
}

/// An aborted export hands the webhook back to its owner on the source.
#[test]
fn an_aborted_export_releases_the_task_for_owner_writes() {
    let world = World::new();
    world.relay.set_hold_fails(true);
    assert_eq!(
        world.export("transfer-aborted", true).unwrap_err(),
        TransferError::RelayUnavailable
    );
    let (source, _) = booted_service(&world.source_dir, &world.source_gateway, &world.now);
    source
        .update_task(UpdateTaskRequest {
            id: "hook".into(),
            title: Some("Renamed after abort".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(
        world
            .source_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_none()
    );
}

/// A gateway that cached an endpoint before a transfer changed the store (activation on the target, retirement on
/// the source) follows the store: the activated endpoint resolves, the retired one answers 404 and stores nothing.
#[test]
fn cached_endpoints_follow_the_store_after_activation_and_retirement() {
    let world = World::new();
    let target_ingress = world.target_ingress();
    assert!(target_ingress.get_scheme("hook").is_none());
    assert_eq!(
        world.source_ingress.get_scheme("hook"),
        Some(WebhookAuthScheme::GitHub)
    );
    let bundle = world.export("transfer-cache", true).unwrap();
    world.stage(&bundle, true).unwrap();
    let journal = world.activate("transfer-cache").unwrap();
    assert_eq!(
        target_ingress.get_scheme("hook"),
        Some(WebhookAuthScheme::GitHub)
    );
    assert!(
        target_ingress
            .verify_delivery(&world.request("after-activation"))
            .is_ok()
    );

    retire_source_after_activation(&world.source_dir, &world.source_gateway, &journal).unwrap();
    assert!(world.source_ingress.get_scheme("hook").is_none());
    assert!(matches!(
        world
            .source_ingress
            .verify_delivery(&world.request("after-retirement")),
        Err(WebhookGatewayError::UnknownEndpoint)
    ));
    assert!(
        world
            .source_gateway
            .pending_webhooks(64)
            .unwrap()
            .is_empty()
    );
}

/// A webhook can come back: a later transfer imports it onto the node it was retired from.
#[test]
fn a_retired_webhook_can_be_imported_back_later() {
    let world = World::new();
    let bundle = world.export("transfer-out", true).unwrap();
    world.stage(&bundle, true).unwrap();
    let journal = world.activate("transfer-out").unwrap();
    retire_source_after_activation(&world.source_dir, &world.source_gateway, &journal).unwrap();
    assert!(
        world
            .source_gateway
            .fence_webhook_for_import("hook", "transfer-back")
            .is_ok()
    );
}

/// The two sealed parts are bound to what they are: the URL token never opens as the gateway secret, nor the other
/// way round, and a swapped part fails closed.
#[test]
fn a_sealed_url_token_and_the_sealed_secret_are_not_interchangeable() {
    let world = World::new();
    let bundle = world.export("transfer-purpose", true).unwrap();
    let own = *world.target.noise_priv();
    let target = world.target.node_id();
    let token = bundle.sealed_url_token.as_ref().unwrap();
    assert_eq!(
        crypto::open_url_token(token, "transfer-purpose", &target, &own).unwrap(),
        TOKEN
    );
    assert!(crypto::open_webhook_secret(token, "transfer-purpose", &target, &own).is_err());
    assert!(
        crypto::open_url_token(&bundle.sealed_secret, "transfer-purpose", &target, &own).is_err()
    );
    let mut swapped = bundle.clone();
    swapped.sealed_url_token = Some(bundle.sealed_secret.clone());
    assert_eq!(
        world.stage(&swapped, true).unwrap_err(),
        TransferError::Crypto
    );
    assert!(
        snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .is_none()
    );
    assert!(
        world
            .target_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_none()
    );
}

/// Round 2, finding 1: a crash after the task was enabled and before gateway promotion leaves the transfer owning
/// the task, so an owner write (here a token rotation the still-fenced gateway would silently skip) is refused
/// until promotion has finished.
#[test]
fn the_target_task_stays_held_until_promotion_finishes() {
    let world = World::new();
    world
        .source_ingress
        .verify_delivery(&world.request("github-delivery-1"))
        .unwrap();
    let bundle = world.export("transfer-promote", true).unwrap();
    world.stage(&bundle, true).unwrap();
    let gateway_db = world.target_dir.join("gateway.sqlite");
    exec_sql(
        gateway_db.clone(),
        "CREATE TRIGGER fail_promotion BEFORE DELETE ON webhook_transfer_fences \
         BEGIN SELECT RAISE(ABORT, 'injected crash'); END;",
    );
    assert_eq!(
        world.activate("transfer-promote").unwrap_err(),
        TransferError::Gateway
    );
    let (target, _) = booted_service(&world.target_dir, &world.target_gateway, &world.now);
    assert!(
        matches!(
            target.rotate_webhook_token("hook", None).unwrap_err(),
            ScheduleError::Conflict(_)
        ),
        "an owner write committed before promotion"
    );
    assert!(matches!(
        target.delete_task("hook", None).unwrap_err(),
        ScheduleError::Conflict(_)
    ));
    exec_sql(gateway_db, "DROP TRIGGER fail_promotion;");
    assert_eq!(world.recover().unwrap().activated, 1);
    target.rotate_webhook_token("hook", None).unwrap();
}

/// Round 2, finding 2: rollback deletes the imported task before it drops the gateway fence, so a crash in
/// between never leaves an inert task without its fence for the boot routine sync.
#[test]
fn rollback_keeps_the_fence_until_the_imported_task_is_gone() {
    let world = World::with_url_token_routine();
    let bundle = world.export("transfer-rollback", true).unwrap();
    world.stage(&bundle, true).unwrap();
    let tasks_db = world
        .target_dir
        .join(goat2_host_ports::scheduled_tasks::SCHEDULED_TASKS_DB_FILE);
    exec_sql(
        tasks_db.clone(),
        "CREATE TRIGGER keep_import BEFORE DELETE ON scheduled_tasks \
         BEGIN SELECT RAISE(ABORT, 'injected crash'); END;",
    );
    // The source took the webhook back, so the import is rolled back.
    world.relay.back_on("hook", &world.old, 7);
    let report = world.recover().unwrap();
    assert_eq!((report.rolled_back, report.deferred), (0, 1));
    exec_sql(tasks_db, "DROP TRIGGER keep_import;");
    let (_target, ingress) = booted_service(&world.target_dir, &world.target_gateway, &world.now);
    assert!(
        world
            .target_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none(),
        "boot reconcile registered an endpoint for a half rolled back import"
    );
    assert!(ingress.get_scheme("hook").is_none());
    assert_eq!(world.recover().unwrap().rolled_back, 1);
    assert!(
        snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .is_none()
    );
    assert!(
        world
            .target_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_none()
    );
}

/// Round 2, finding 4: retrying a transfer whose earlier attempt already imported the task, with a snapshot that
/// no longer matches it, removes this transfer's own import instead of leaving it held and orphaned.
#[test]
fn a_conflicting_retry_cleans_up_this_transfers_own_import() {
    let world = World::new();
    let bundle = world.export("transfer-retry", true).unwrap();
    let gateway_db = world.target_dir.join("gateway.sqlite");
    exec_sql(
        gateway_db.clone(),
        "CREATE TRIGGER fail_staging BEFORE INSERT ON webhook_transfer_staging \
         BEGIN SELECT RAISE(ABORT, 'injected crash'); END;",
    );
    assert_eq!(
        world.stage(&bundle, true).unwrap_err(),
        TransferError::Gateway
    );
    exec_sql(gateway_db, "DROP TRIGGER fail_staging;");
    let mut changed = bundle.clone();
    changed.task.task.title = "Changed after the first attempt".into();
    assert!(world.stage(&changed, true).is_err());
    assert!(
        snapshot_webhook_task(&world.target_dir, "hook")
            .unwrap()
            .is_none(),
        "the first attempt's import was left behind"
    );
    assert!(
        world
            .target_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_none()
    );
    let (target, _) = booted_service(&world.target_dir, &world.target_gateway, &world.now);
    assert!(target.get_task("hook").unwrap().is_none());
}

/// Pauses a routine write between its task commit and its gateway sync.
struct PausingSync {
    inner: gateway_sync::GatewayRoutineSync,
    committed: std::sync::mpsc::SyncSender<()>,
    resume: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl goat2_host_ports::scheduled_tasks::WebhookEndpointSync for PausingSync {
    fn sync(
        &self,
        task_id: &str,
        task: Option<&TaskRecord>,
        new_secret: Option<&str>,
    ) -> Result<(), String> {
        let _ = self.committed.send(());
        let _ = self.resume.lock().unwrap().recv();
        self.inner.sync(task_id, task, new_secret)
    }
    fn enqueue(
        &self,
        delivery: &goat2_host_core::gateway::store::PendingWebhook,
    ) -> Result<(), String> {
        self.inner.enqueue(delivery)
    }
}

/// Round 2, finding 3: an export never lands between an owner write's task commit and its gateway sync, so the
/// bundle's URL token and gateway secret are one consistent pair.
#[test]
fn an_export_waits_for_an_owner_write_to_reach_the_gateway() {
    let world = Arc::new(World::with_url_token_routine());
    let service = ScheduledTaskService::open(&world.source_dir, None).unwrap();
    let now = Arc::clone(&world.now);
    let clock: goat2_host_core::gateway::share_links::ClockFn =
        Arc::new(move || now.load(Ordering::SeqCst));
    let ingress = Arc::new(
        WebhookIngressGateway::with_store(clock.clone(), Arc::clone(&world.source_gateway))
            .unwrap(),
    );
    let (committed_tx, committed_rx) = std::sync::mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    service.install_webhook_sync(Arc::new(PausingSync {
        inner: gateway_sync::GatewayRoutineSync::new(
            ingress,
            Arc::clone(&world.source_gateway),
            clock,
        ),
        committed: committed_tx,
        resume: Mutex::new(resume_rx),
    }));
    let rotating = {
        let service = Arc::clone(&service);
        std::thread::spawn(move || service.rotate_webhook_token("hook", None))
    };
    committed_rx.recv().unwrap();
    let (exported_tx, exported_rx) = std::sync::mpsc::channel();
    let exporting = {
        let world = Arc::clone(&world);
        std::thread::spawn(move || {
            let result = world.export("transfer-mid-write", true);
            let _ = exported_tx.send(());
            result
        })
    };
    // Unfixed, the export finishes here, between the token commit and its gateway sync.
    let _ = exported_rx.recv_timeout(std::time::Duration::from_millis(500));
    resume_tx.send(()).unwrap();
    let rotated = rotating.join().unwrap();
    let bundle = exporting.join().unwrap().unwrap();
    let own = *world.target.noise_priv();
    let target = world.target.node_id();
    let secret =
        crypto::open_webhook_secret(&bundle.sealed_secret, "transfer-mid-write", &target, &own)
            .unwrap();
    let token = crypto::open_url_token(
        bundle.sealed_url_token.as_ref().unwrap(),
        "transfer-mid-write",
        &target,
        &own,
    )
    .unwrap();
    assert_ne!(token, TOKEN, "the rotation committed before the export");
    assert_eq!(
        secret.as_bytes(),
        token.as_bytes(),
        "the bundle pairs the new URL token with the old gateway credential"
    );
    rotated.unwrap();
}

/// #6402 verifier (B-06 x B-02): a post-only routine with a semantic filter keeps its routing through the whole
/// transfer, so the target never starts the model turn the owner turned off.
#[test]
fn webhook_routing_survives_export_stage_and_activation() {
    let world = World::new();
    let routing = goat2_host_ports::scheduled_tasks::StoredWebhookRouting {
        semantic_filter: Some(goat2_host_ports::scheduled_tasks::StoredSemanticFilter {
            instruction: "a failed deploy of the api service".into(),
            min_confidence: 0.8,
        }),
        delivery_mode: goat2_host_ports::scheduled_tasks::StoredWebhookDeliveryMode::Post,
    };
    ScheduleStore::open(&world.source_dir)
        .unwrap()
        .set_webhook_routing("hook", Some(&routing))
        .unwrap();
    let bundle = PortableWebhookBundle::from_json(
        &world
            .export("transfer-routing", true)
            .unwrap()
            .to_json()
            .unwrap(),
    )
    .unwrap();
    world.stage(&bundle, true).unwrap();
    world.activate("transfer-routing").unwrap();
    assert_eq!(
        ScheduleStore::open(&world.target_dir)
            .unwrap()
            .webhook_routing("hook")
            .unwrap(),
        Some(routing)
    );
}

/// #6402 verifier: a URL-token rotation whose gateway sync failed leaves the endpoint on the old token. The export
/// refuses that pair (it would make the old credential live on the target) and hands the routine back to its
/// owner; once a save brings the endpoint up to date, the export carries one consistent pair.
#[test]
fn an_export_refuses_a_url_token_routine_whose_endpoint_is_out_of_sync() {
    let world = World::with_url_token_routine();
    // The boot routine sync gives the URL-token routine its own endpoint (credential = the token).
    let (service, _) = booted_service(&world.source_dir, &world.source_gateway, &world.now);
    let endpoint = world
        .source_gateway
        .load_webhook_endpoint("hook")
        .unwrap()
        .unwrap();
    assert_eq!(endpoint.secret.as_bytes(), TOKEN.as_bytes());
    let gateway_db = world.source_dir.join("gateway.sqlite");
    exec_sql(
        gateway_db.clone(),
        "CREATE TRIGGER fail_endpoint_update BEFORE UPDATE ON webhook_endpoints \
         BEGIN SELECT RAISE(ABORT, 'injected sync failure'); END;",
    );
    assert!(service.rotate_webhook_token("hook", None).is_err());
    exec_sql(gateway_db, "DROP TRIGGER fail_endpoint_update;");
    let rotated = service
        .get_task("hook")
        .unwrap()
        .unwrap()
        .webhook_token
        .unwrap();
    assert_ne!(rotated, TOKEN);
    assert_eq!(
        world
            .source_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .unwrap()
            .secret
            .as_bytes(),
        TOKEN.as_bytes()
    );

    assert!(
        world.export("transfer-out-of-sync", true).is_err(),
        "the export paired the rotated URL token with the old endpoint credential"
    );
    assert!(
        world
            .source_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_none()
    );
    service
        .update_task(UpdateTaskRequest {
            id: "hook".into(),
            title: Some("Saved again".into()),
            ..Default::default()
        })
        .unwrap();

    let bundle = world.export("transfer-in-sync", true).unwrap();
    let own = *world.target.noise_priv();
    let target = world.target.node_id();
    let secret =
        crypto::open_webhook_secret(&bundle.sealed_secret, "transfer-in-sync", &target, &own)
            .unwrap();
    let token = crypto::open_url_token(
        bundle.sealed_url_token.as_ref().unwrap(),
        "transfer-in-sync",
        &target,
        &own,
    )
    .unwrap();
    assert_eq!(token, rotated);
    assert_eq!(secret.as_bytes(), token.as_bytes());
}

/// #6402 verifier: the owner switches a signed routine to a URL token and the gateway sync of that save fails, so
/// the endpoint still verifies the old signature. The export refuses the pair (the target would serve the signed
/// scheme for a URL-token routine), hands the routine back, and a save that reaches the gateway lets it through.
#[test]
fn an_export_refuses_a_routine_switched_to_a_url_token_whose_endpoint_is_still_signed() {
    let world = World::new();
    let (service, _) = booted_service(&world.source_dir, &world.source_gateway, &world.now);
    let signed = service.get_task("hook").unwrap().unwrap();
    assert!(signed.schedule.webhook_signature().is_some());
    let mut url_token = signed.schedule.clone();
    if let goat2_host_ports::scheduled_tasks::StoredSchedule::Webhook { signature, .. } =
        &mut url_token
    {
        *signature = None;
    }
    let gateway_db = world.source_dir.join("gateway.sqlite");
    exec_sql(
        gateway_db.clone(),
        "CREATE TRIGGER fail_endpoint_update BEFORE UPDATE ON webhook_endpoints \
         BEGIN SELECT RAISE(ABORT, 'injected sync failure'); END;",
    );
    assert!(
        service
            .update_task(UpdateTaskRequest {
                id: "hook".into(),
                schedule: Some(url_token),
                ..Default::default()
            })
            .is_err()
    );
    exec_sql(gateway_db, "DROP TRIGGER fail_endpoint_update;");
    assert!(
        service
            .get_task("hook")
            .unwrap()
            .unwrap()
            .schedule
            .webhook_signature()
            .is_none()
    );
    assert_eq!(
        world
            .source_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .unwrap()
            .scheme,
        goat2_host_core::gateway::webhooks::WebhookAuthScheme::GitHub
    );

    assert_eq!(
        world.export("transfer-switched", true).unwrap_err(),
        TransferError::EndpointOutOfSync
    );
    assert_eq!(
        ExportJournal::load(&world.source_dir, "transfer-switched")
            .unwrap()
            .state,
        ExportJournalState::Aborted
    );
    assert!(
        world
            .source_gateway
            .webhook_transfer_fence("hook")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        goat2_host_ports::scheduled_tasks::webhook_transfer::webhook_task_transfer_lock(
            &world.source_dir,
            "hook"
        )
        .unwrap(),
        None
    );

    service
        .update_task(UpdateTaskRequest {
            id: "hook".into(),
            title: Some("Saved again".into()),
            ..Default::default()
        })
        .unwrap();
    let bundle = world.export("transfer-switched-again", true).unwrap();
    assert_eq!(bundle.scheme, WebhookSchemeTransfer::BearerOrPathSecret);
    let own = *world.target.noise_priv();
    let target = world.target.node_id();
    let secret = crypto::open_webhook_secret(
        &bundle.sealed_secret,
        "transfer-switched-again",
        &target,
        &own,
    )
    .unwrap();
    assert_eq!(secret.as_bytes(), TOKEN.as_bytes());
}
