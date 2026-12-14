//! Real solo control record. The regular local registry also contains an unrelated profile.
use super::*;
use crate::api::WsHost;
use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
use goat2_contracts::{BotId, ClientFrame};
use goat2_control::state::{Command, HUB_ENTRY_VERSION, HubCommand, Response};

async fn owner(dir: &std::path::Path) -> (Host, BotId, Arc<ControlPlaneHandle>) {
    owner_with_archive(dir, false).await
}

async fn owner_with_archive(
    dir: &std::path::Path,
    archived: bool,
) -> (Host, BotId, Arc<ControlPlaneHandle>) {
    let host = open_test_host(dir).await;
    host.set_machine(goat2_contracts::MachineRef {
        node_id: "here".into(),
        name: "Roster test".into(),
    });
    let extra = create_member_bot(&host, "local", "Local only").await;
    if archived {
        super::super::archive_bot(&host, &extra.bot_id)
            .await
            .unwrap();
    }
    let here = host.this_machine().unwrap().node_id;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::from_env(dir.into(), here.clone()))
        .await
        .unwrap();
    let node = cp.node().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while !node
            .read(|s| {
                s.home.as_ref() == Some(&here) && s.entry_format_of(node.id()) >= HUB_ENTRY_VERSION
            })
            .await
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("auto solo bootstrap");
    let claim = Command::PoolMainClaim {
        machine: here.clone(),
        bot_id: "goat".into(),
        node: node.id(),
    };
    assert!(matches!(
        node.propose(claim).await.unwrap().1,
        Response::PoolMain { won: true, .. }
    ));
    let init = HubCommand::Initialize {
        owner: here.clone(),
        node: node.id(),
        roster: [(format!("{here}/goat"), "goat".into())].into(),
    };
    assert!(matches!(
        node.propose(init.into()).await.unwrap().1,
        Response::HubApplied { .. }
    ));
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    (host, extra.bot_id, cp)
}

#[tokio::test]
async fn snapshots_and_list_exclude_unrelated_local_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let (host, extra, cp) = owner(dir.path()).await;
    let profiles = host.bots();
    let listed = run_cmd(
        &host,
        ClientFrame::ListBots {
            machine: None,
            req_id: "list".into(),
            client_request_id: "list".into(),
        },
    )
    .await
    .unwrap()
    .bots
    .unwrap();
    assert!(host.bot(&extra).is_some());
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].bot_id.as_str(), "goat");
    assert_eq!(*listed, profiles);
    assert!(host.bot_event_visible(&profiles[0].bot_id));
    assert!(!host.bot_event_visible(&extra));
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn unrelated_local_bot_cannot_be_managed_as_a_hub_member() {
    let dir = tempfile::tempdir().unwrap();
    let (host, extra, cp) = owner(dir.path()).await;
    let result = super::super::archive_bot(&host, &extra).await;
    assert!(result.is_err());
    assert!(host.bot(&extra).unwrap().archived_at.is_none());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn lifecycle_commits_each_revision_without_importing_local_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let (host, extra, cp) = owner(dir.path()).await;
    let node = cp.node().unwrap();
    let member = create_member_bot(&host, "new", "Hub member").await;
    let id = member.bot_id;
    let key = format!("{}/{id}", host.this_machine().unwrap().node_id);
    let snapshot = || node.read(|s| s.hub.clone().unwrap());
    let added = snapshot().await;
    assert_eq!(added.roster_revision, 2);
    assert_eq!(added.roster[&key], id.to_string());
    assert_eq!(added.roster.len(), 2);
    let archive = ClientFrame::ArchiveBot {
        machine: None,
        req_id: "archive".into(),
        client_request_id: "archive".into(),
        bot_id: id.clone(),
    };
    run_cmd(&host, archive.clone()).await.unwrap();
    run_cmd(&host, archive).await.unwrap();
    assert!(!host.bot_event_visible(&id));
    let archived = snapshot().await;
    assert_eq!(archived.tombstones[&key], 3);
    assert!(!archived.roster.contains_key(&key));
    super::super::restore_bot(&host, &id).await.unwrap();
    let restored = snapshot().await;
    assert_eq!(restored.roster_revision, 4);
    assert_eq!(restored.roster, added.roster);
    assert!(!restored.tombstones.contains_key(&key));
    super::super::archive_bot(&host, &id).await.unwrap();
    super::super::delete_bot(&host, &id).await.unwrap();
    let deleted = snapshot().await;
    assert_eq!(deleted.roster_revision, 6);
    assert_eq!(deleted.roster.len(), 1);
    assert!(deleted.tombstones.contains_key(&key));
    assert!(super::super::restore_bot(&host, &id).await.is_err());
    assert!(host.bot(&extra).is_some());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn learner_cannot_read_or_mutate_its_local_profiles_as_owner() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    host.set_machine(goat2_contracts::MachineRef {
        node_id: "here".into(),
        name: "Roster test".into(),
    });
    let extra = create_member_bot(&host, "extra", "Extra").await;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::from_env(
        dir.path().into(),
        host.this_machine().unwrap().node_id,
    ))
    .await
    .unwrap();
    let leader =
        crate::control_plane::ClusterPeerConfig::new(7, "remote").with_pen_node_id("pen-remote");
    cp.adopt_learner(&uuid::Uuid::new_v4().to_string(), 8, leader)
        .await
        .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    assert!(host.bots().is_empty());
    assert!(host.roster_main().is_none());
    assert!(
        super::super::archive_bot(&host, &extra.bot_id)
            .await
            .is_err()
    );
    let read = run_cmd(
        &host,
        ClientFrame::ListBotNotes {
            req_id: "read".into(),
            client_request_id: "read".into(),
            bot_id: extra.bot_id.clone(),
        },
    )
    .await;
    assert!(read.is_err());
    let create = run_cmd(
        &host,
        ClientFrame::CreateBot {
            machine: None,
            req_id: "new".into(),
            client_request_id: "new".into(),
            name: "Blocked".into(),
            purpose: "Test".into(),
            face: extra.face.clone(),
            model_selection: extra.default_model_selection.clone(),
            approved_fallbacks: None,
            runtime_mode: None,
            final_confirm: None,
        },
    )
    .await;
    assert!(create.is_err());
    assert_eq!(host.bots_snapshot().len(), 2);
    assert_eq!(host.bot(&extra.bot_id).unwrap(), extra);
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn stale_restore_cannot_claim_a_newer_tombstone_even_with_the_same_physical_id() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _, cp) = owner(dir.path()).await;
    let node = cp.node().unwrap();
    let bot = create_member_bot(&host, "stale", "Stale").await;
    let before = node.read(|s| s.hub.clone().unwrap()).await;
    super::super::archive_bot(&host, &bot.bot_id).await.unwrap();
    let removed = node.read(|s| s.hub.clone().unwrap()).await;
    for (roster_revision, roster) in [(3, before.roster), (4, removed.roster)] {
        let edit = HubCommand::Roster {
            generation: 1,
            roster_revision,
            roster,
        };
        assert!(matches!(
            node.propose(edit.into()).await.unwrap().1,
            Response::HubApplied { .. }
        ));
    }
    assert!(super::super::restore_bot(&host, &bot.bot_id).await.is_err());
    assert!(super::super::delete_bot(&host, &bot.bot_id).await.is_err());
    assert!(host.bot(&bot.bot_id).unwrap().archived_at.is_some());
    assert_eq!(
        node.read(|s| s.hub.as_ref().unwrap().roster_revision).await,
        5
    );
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn concurrent_publication_cannot_overwrite_a_newer_roster() {
    use super::super::roster::{self, Edit};
    let dir = tempfile::tempdir().unwrap();
    let (host, extra, cp) = owner(dir.path()).await;
    let node = cp.node().unwrap();
    let main = host.roster_main().unwrap();
    let before = node.read(|s| s.hub.clone().unwrap()).await;
    let effect = async {
        let bot = crate::bot::registry::create_bot(
            &host,
            "Staged".into(),
            "Test".into(),
            main.face,
            main.default_model_selection,
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        let competing = HubCommand::Roster {
            generation: before.generation,
            roster_revision: before.roster_revision,
            roster: before.roster.clone(),
        };
        assert!(matches!(
            node.propose(competing.into()).await.unwrap().1,
            Response::HubApplied { .. }
        ));
        Ok::<_, crate::api::CommandError>(crate::api::CommandValue {
            bot_id: Some(bot.bot_id),
            ..Default::default()
        })
    };
    let refusal = roster::edit(&host, Edit::Create, effect).await.unwrap_err();
    assert_eq!(refusal.reason, "brain_fenced");
    let after = node.read(|s| s.hub.clone().unwrap()).await;
    assert_eq!(after.roster_revision, 2);
    assert_eq!(after.roster, before.roster);
    assert_eq!(host.bots().len(), 1);
    assert!(host.bot(&extra).is_some());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn busy_writer_refuses_roster_edit_before_local_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _, cp) = owner(dir.path()).await;
    let member = create_member_bot(&host, "busy", "Busy").await;
    let node = cp.node().unwrap();
    let before = node.read(|s| s.hub.clone().unwrap()).await;
    let writer = host.bot_runtime().begin_bot_write(&host).await.unwrap();
    let refusal = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        super::super::archive_bot(&host, &member.bot_id),
    )
    .await
    .expect("never wait on a turn")
    .unwrap_err();
    assert_eq!(refusal.reason, "brain_fenced");
    assert_eq!(host.bot(&member.bot_id).unwrap(), member);
    assert!(
        !crate::bot::registry::bot_dir(dir.path(), &member.bot_id)
            .join("roster-archive.json")
            .exists()
    );
    assert_eq!(node.read(|s| s.hub.clone().unwrap()).await, before);
    writer.finish(&host).await.unwrap();
    super::super::archive_bot(&host, &member.bot_id)
        .await
        .unwrap();
    assert!(
        host.bots()
            .iter()
            .any(|b| b.bot_id == member.bot_id && b.archived_at.is_some())
    );
    assert!(host.roster_bot(&member.bot_id).is_none());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn local_settings_can_restore_pre_hub_archive_but_remote_list_and_dispatch_cannot_see_it() {
    let dir = tempfile::tempdir().unwrap();
    let (host, id, cp) = owner_with_archive(dir.path(), true).await;
    let archived = host.bot(&id).unwrap();
    assert!(archived.archived_at.is_some());
    assert!(host.bots().contains(&archived));
    assert!(host.roster_bot(&id).is_none());
    assert!(!host.bot_event_visible(&id));
    let listed = run_cmd(
        &host,
        ClientFrame::ListBots {
            machine: None,
            req_id: "list".into(),
            client_request_id: "list".into(),
        },
    )
    .await
    .unwrap()
    .bots
    .unwrap();
    assert_eq!(*listed, host.roster_bots());
    let restore = ClientFrame::RestoreBot {
        machine: None,
        req_id: "restore".into(),
        client_request_id: "restore".into(),
        bot_id: id.clone(),
    };
    assert!(run_cmd(&host, restore.clone()).await.is_err());
    host.command_from_connection(
        1,
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
        restore,
    )
    .await
    .unwrap();
    assert!(host.roster_bot(&id).unwrap().archived_at.is_none());
    let hub = cp.node().unwrap().read(|s| s.hub.clone().unwrap()).await;
    assert_eq!(hub.roster_revision, 2);
    assert_eq!(hub.roster[&format!("here/{id}")], id.to_string());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn missing_or_corrupt_hub_receipt_never_becomes_a_legacy_restore() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _, cp) = owner(dir.path()).await;
    let bot = create_member_bot(&host, "receipt", "Receipt").await;
    let id = &bot.bot_id;
    super::super::archive_bot(&host, id).await.unwrap();
    let path = crate::bot::registry::bot_dir(dir.path(), id).join("roster-archive.json");
    std::fs::remove_file(&path).unwrap();
    for invalid in [false, true] {
        if invalid {
            std::fs::write(&path, b"{").unwrap();
        }
        assert!(!host.bots().iter().any(|b| b.bot_id == *id));
        assert!(super::super::restore_bot(&host, id).await.is_err());
        assert!(super::super::delete_bot(&host, id).await.is_err());
        assert!(host.bot(id).unwrap().archived_at.is_some());
    }
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn editor_excludes_new_writers_and_releases_gate_on_cancellation() {
    use super::super::roster::{self, Edit};
    use crate::api::{CommandError, CommandValue};
    let dir = tempfile::tempdir().unwrap();
    let (host, _, cp) = owner(dir.path()).await;
    let (started, ready) = tokio::sync::oneshot::channel();
    let edit = roster::edit(&host, Edit::Create, async {
        assert!(
            host.roster_writer().is_err(),
            "a nested begin cannot take a second guard"
        );
        started.send(()).unwrap();
        std::future::pending::<Result<CommandValue, CommandError>>().await
    });
    let mut pending = Box::pin(edit);
    tokio::select! {
        result = &mut pending => panic!("unexpected edit result {result:?}"),
        result = ready => result.unwrap(),
    }
    assert!(host.roster_writer().is_err());
    assert!(host.bot_admission().try_edit().is_none());
    drop(pending);
    assert!(host.roster_writer().unwrap().is_some());
    let member = create_member_bot(&host, "released", "Released").await;
    assert!(host.roster_bot(&member.bot_id).is_some());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn interrupted_restore_publishes_before_local_effects_and_retries_once() {
    use super::super::roster::{self, Edit};
    let dir = tempfile::tempdir().unwrap();
    let (host, _, cp) = owner(dir.path()).await;
    let node = cp.node().unwrap();
    let bot = create_member_bot(&host, "recover", "Recover").await;
    let id = &bot.bot_id;
    let key = format!("here/{id}");
    super::super::archive_bot(&host, id).await.unwrap();
    let archived = host.bot(id).unwrap();
    let before = node.read(|s| s.hub.clone().unwrap()).await;
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut pending = Box::pin(roster::edit(&host, Edit::Restore(id), async {
        started.send(()).unwrap();
        std::future::pending::<crate::api::CommandReply>().await
    }));
    tokio::select! {
        result = &mut pending => panic!("unexpected restore result {result:?}"),
        result = ready => result.unwrap(),
    }
    drop(pending);
    let published = node.read(|s| s.hub.clone().unwrap()).await;
    assert_eq!(published.roster.get(&key), Some(&id.to_string()));
    assert_eq!(published.roster_revision, before.roster_revision + 1);
    assert!(host.is_queue_held(&bot.session_thread_id));
    assert!(host.bots().contains(&archived));
    assert!(host.roster_bot(id).is_none());
    assert!(super::super::delete_bot(&host, id).await.is_err());
    let path = crate::bot::registry::bot_dir(dir.path(), id).join("roster-archive.json");
    let mut stale = published.clone();
    stale.roster_revision += 1;
    assert!(
        crate::control_plane::roster::archived_key(&path, &node, &stale, &archived, || true)
            .is_none()
    );
    let mut replaced = archived.clone();
    replaced.archived_at = Some("2020-01-01T00:00:00Z".into());
    assert!(
        crate::control_plane::roster::archived_key(&path, &node, &published, &replaced, || true)
            .is_none()
    );
    super::super::restore_bot(&host, id).await.unwrap();
    assert!(!host.is_queue_held(&bot.session_thread_id));
    assert!(host.roster_bot(id).is_some());
    assert_eq!(node.read(|s| s.hub.clone().unwrap()).await, published);
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn original_archive_survives_owner_round_trip_only_with_its_discovery_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let (host, id, cp) = owner_with_archive(dir.path(), true).await;
    let node = cp.node().unwrap();
    let archived = host.bot(&id).unwrap();
    assert!(host.bots().contains(&archived));
    let path = crate::bot::registry::bot_dir(dir.path(), &id).join("roster-archive.json");
    let mut hub = node.read(|s| s.hub.clone().unwrap()).await;
    let check = |hub: &goat2_control::state::HubState, bot: &goat2_contracts::BotProfile| {
        crate::control_plane::roster::archived_key(&path, &node, hub, bot, || true)
    };
    hub.generation = 2;
    hub.owner = "away".into();
    assert!(check(&hub, &archived).is_none());
    hub.generation = 3;
    hub.owner = "here".into();
    hub.roster_revision += 2;
    let key = format!("here/{id}");
    assert_eq!(check(&hub, &archived), Some(key.clone()));
    assert!(
        crate::control_plane::roster::archived_key(&path, &node, &hub, &archived, || false)
            .is_none()
    );
    let mut next = hub.roster.clone();
    super::super::roster::Edit::Restore(&id)
        .prepare(&path, &node, &hub, &archived, &mut next, || true)
        .unwrap();
    assert_eq!(next.get(&key), Some(&id.to_string()));
    let mut changed = archived.clone();
    changed.session_thread_id = goat2_contracts::ThreadId::new("other");
    assert!(check(&hub, &changed).is_none());
    hub.tombstones.insert(key.clone(), hub.roster_revision);
    assert!(check(&hub, &archived).is_none());
    hub.tombstones.remove(&key);
    std::fs::remove_file(&path).unwrap();
    assert!(check(&hub, &archived).is_none());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn founder_remembers_an_archive_before_settings_is_opened() {
    let dir = tempfile::tempdir().unwrap();
    let (host, id, cp) = owner_with_archive(dir.path(), true).await;
    let node = cp.node().unwrap();
    let bot = host.bot(&id).unwrap();
    let mut hub = node.read(|s| s.hub.clone().unwrap()).await;
    host.remember_hub_archives(&node, &hub).unwrap();
    hub.generation = 3;
    hub.roster_revision += 2;
    let path = crate::bot::registry::bot_dir(dir.path(), &id).join("roster-archive.json");
    assert_eq!(
        crate::control_plane::roster::archived_key(&path, &node, &hub, &bot, || true),
        Some(format!("here/{id}"))
    );
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn refused_restore_preserves_profile_session_and_queue_for_retry() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _, cp) = owner(dir.path()).await;
    let node = cp.node().unwrap();
    let bot = create_member_bot(&host, "refused", "Refused").await;
    let id = &bot.bot_id;
    super::super::archive_bot(&host, id).await.unwrap();
    let archived = host.bot(id).unwrap();
    let prior = node.read(|s| s.hub.clone().unwrap()).await;
    let mut full = prior.roster.clone();
    for i in 1..256 {
        full.insert(format!("here/fill{i}"), format!("fill{i}"));
    }
    let publish = |roster_revision, roster| HubCommand::Roster {
        generation: prior.generation,
        roster_revision,
        roster,
    };
    let fill = publish(prior.roster_revision, full);
    assert!(matches!(
        node.propose(fill.into()).await.unwrap().1,
        Response::HubApplied { .. }
    ));
    assert!(super::super::restore_bot(&host, id).await.is_err());
    assert_eq!(host.bot(id).unwrap(), archived);
    assert!(
        host.store()
            .card(&bot.session_thread_id)
            .unwrap()
            .archived_at
            .is_some()
    );
    assert!(host.is_queue_held(&bot.session_thread_id));
    assert!(host.bots().contains(&archived));
    let free = publish(prior.roster_revision + 1, prior.roster);
    assert!(matches!(
        node.propose(free.into()).await.unwrap().1,
        Response::HubApplied { .. }
    ));
    super::super::restore_bot(&host, id).await.unwrap();
    assert!(host.roster_bot(id).is_some());
    host.shutdown().await;
    cp.shutdown().await;
}

async fn cancel_lifecycle(host: &Host, id: &BotId, restore: bool) {
    use super::super::roster::{self, Edit};
    let (started, ready) = tokio::sync::oneshot::channel();
    let stamp = crate::util::now_rfc3339();
    let edit = if restore {
        Edit::Restore(id)
    } else {
        Edit::Archive(id, &stamp)
    };
    let mut pending = Box::pin(roster::edit(host, edit, async {
        if !restore {
            super::super::archive_local(host, id, &stamp).await?;
        }
        started.send(()).unwrap();
        std::future::pending::<crate::api::CommandReply>().await
    }));
    tokio::select! {
        result = &mut pending => panic!("unexpected lifecycle result {result:?}"),
        result = ready => result.unwrap(),
    }
    drop(pending);
    assert!(host.bot(id).unwrap().archived_at.is_some());
    assert!(host.is_queue_held(&host.bot(id).unwrap().session_thread_id));
}

async fn check_projection(host: &Host, cp: &ControlPlaneHandle, id: &BotId, restored: bool) {
    let hub = cp.node().unwrap().read(|s| s.hub.clone().unwrap()).await;
    let listed = run_cmd(
        host,
        ClientFrame::ListBots {
            machine: None,
            req_id: "projection".into(),
            client_request_id: "projection".into(),
        },
    )
    .await
    .unwrap()
    .bots
    .unwrap();
    assert_eq!(listed.len(), hub.roster.len());
    assert!(listed.iter().all(|bot| {
        bot.archived_at.is_none()
            && hub
                .roster
                .values()
                .any(|mapped| mapped == bot.bot_id.as_str())
    }));
    assert_eq!(host.roster_bot(id).is_some(), restored);
    assert_eq!(
        host.is_queue_held(&host.bot(id).unwrap().session_thread_id),
        !restored
    );
    assert!(host.bots().iter().any(|bot| bot.bot_id == *id));
}

#[tokio::test]
async fn unrelated_create_finishes_interrupted_restore_before_advancing_revision() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _, cp) = owner(dir.path()).await;
    let id = create_member_bot(&host, "old", "Old").await.bot_id;
    super::super::archive_bot(&host, &id).await.unwrap();
    cancel_lifecycle(&host, &id, true).await;
    create_member_bot(&host, "next", "Next").await;
    check_projection(&host, &cp, &id, true).await;
    assert_eq!(
        cp.node()
            .unwrap()
            .read(|s| s.hub.as_ref().unwrap().roster_revision)
            .await,
        5
    );
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn unrelated_create_finishes_interrupted_archive_before_advancing_revision() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _, cp) = owner(dir.path()).await;
    let id = create_member_bot(&host, "old", "Old").await.bot_id;
    cancel_lifecycle(&host, &id, false).await;
    create_member_bot(&host, "next", "Next").await;
    check_projection(&host, &cp, &id, false).await;
    let hub = cp.node().unwrap().read(|s| s.hub.clone().unwrap()).await;
    assert_eq!(hub.roster_revision, 4);
    assert_eq!(hub.tombstones[&format!("here/{id}")], 3);
    super::super::restore_bot(&host, &id).await.unwrap();
    assert!(host.roster_bot(&id).is_some());
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn restart_reconciles_both_pending_lifecycle_steps_for_roster_readers() {
    for restore in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (host, _, cp) = owner(dir.path()).await;
        let id = create_member_bot(&host, "old", "Old").await.bot_id;
        if restore {
            super::super::archive_bot(&host, &id).await.unwrap();
        }
        cancel_lifecycle(&host, &id, restore).await;
        let machine = host.this_machine().unwrap();
        host.shutdown().await;
        cp.shutdown().await;
        drop((host, cp));
        let host = open_test_host(dir.path()).await;
        host.set_machine(machine.clone());
        let cp = ControlPlaneHandle::start(ControlPlaneConfig::from_env(
            dir.path().into(),
            machine.node_id,
        ))
        .await
        .unwrap();
        assert!(host.control_plane_slot().set(cp.clone()).is_ok());
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while host.roster_main().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owner re-elected");
        host.reconcile_roster().await.unwrap();
        host.reconcile_roster().await.unwrap();
        check_projection(&host, &cp, &id, restore).await;
        let revision = cp
            .node()
            .unwrap()
            .read(|s| s.hub.as_ref().unwrap().roster_revision)
            .await;
        assert_eq!(revision, if restore { 4 } else { 3 });
        host.shutdown().await;
        cp.shutdown().await;
    }
}

#[tokio::test]
async fn stale_or_remapped_pending_intents_block_recovery_and_unrelated_edits() {
    use super::super::roster::{self, Edit};
    for restore in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (host, _, cp) = owner(dir.path()).await;
        let id = create_member_bot(&host, "old", "Old").await.bot_id;
        if restore {
            super::super::archive_bot(&host, &id).await.unwrap();
        }
        cancel_lifecycle(&host, &id, restore).await;
        let node = cp.node().unwrap();
        let before = node.read(|s| s.hub.clone().unwrap()).await;
        let archived = host.bot(&id).unwrap();
        let path = crate::bot::registry::bot_dir(dir.path(), &id).join("roster-archive.json");
        let original: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let intent = if restore { "restoring" } else { "archiving" };
        for field in ["key", "revision", "generation", "bot", "archived_at"] {
            let mut invalid = original.clone();
            match field {
                "key" => invalid[field] = "different/key".into(),
                "revision" | "generation" => invalid[intent][field] = 0.into(),
                _ => invalid[intent][field] = "replaced".into(),
            }
            std::fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
            assert!(host.reconcile_roster().await.is_err());
            let result: crate::api::CommandReply = roster::edit(&host, Edit::Create, async {
                panic!("must refuse before local effects")
            })
            .await;
            assert_eq!(result.unwrap_err().reason, "brain_fenced");
            assert_eq!(node.read(|s| s.hub.clone().unwrap()).await, before);
            assert_eq!(host.bot(&id).unwrap(), archived);
        }
        std::fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();
        host.reconcile_roster().await.unwrap();
        check_projection(&host, &cp, &id, restore).await;
        host.shutdown().await;
        cp.shutdown().await;
    }
}
