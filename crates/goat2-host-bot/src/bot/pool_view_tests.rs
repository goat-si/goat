//! `host_status.poolMain`: a desktop that lost the Pool's main claim tells its clients where the
//! main bot lives, so its Bot home opens that conversation instead of an empty local one.

use crate::bot::HostBots as _;
use std::sync::atomic::Ordering;

use goat2_contracts::PoolMainBot;

use super::*;
use crate::bot::pool_view;

fn switch_on(host: &Host) {
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
}

fn status_main(host: &Host) -> Option<PoolMainBot> {
    <Host as WsHost>::host_status(host)
        .expect("the host answers its status")
        .pool_main
}

fn founder_main() -> PoolMainBot {
    PoolMainBot::new("goat", "m-founder").unwrap()
}

#[tokio::test]
async fn a_desktop_that_lost_the_main_claim_tells_clients_where_the_main_bot_is() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    switch_on(&host);
    assert_eq!(status_main(&host), None, "nothing is known before the join");
    let mut status = <Host as WsHost>::watch_host_status(&host).unwrap();
    status.borrow_and_update();

    reconcile(&host, &*record, &ctx("m-b", "travel"))
        .await
        .unwrap();

    assert!(main_of(&host).is_none(), "this desktop has no main bot");
    assert_eq!(status_main(&host), Some(founder_main()));
    assert!(
        status.has_changed().unwrap(),
        "host_status subscribers are woken"
    );
    // Another run with nothing new leaves the view as it is.
    reconcile(&host, &*record, &ctx("m-b", "travel"))
        .await
        .unwrap();
    assert!(!pool_view::refresh(&host), "unchanged");
    host.shutdown().await;
}

#[tokio::test]
async fn a_desktop_whose_main_was_archived_still_points_at_the_pool_main() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    switch_on(&host);
    talk_to_main(&host, "keep this").await;

    reconcile(&host, &*record, &ctx("m-b", "travel"))
        .await
        .unwrap();

    let archived = host.bot(&goat2_contracts::BotId::new("goat")).unwrap();
    assert!(archived.archived_at.is_some());
    assert_eq!(status_main(&host), Some(founder_main()));
    host.shutdown().await;
}

#[tokio::test]
async fn the_machine_that_holds_the_main_tells_clients_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    switch_on(&host);

    reconcile(&host, &*record, &ctx("m-founder", "home"))
        .await
        .unwrap();

    assert!(main_of(&host).is_some());
    assert_eq!(status_main(&host), None);
    host.shutdown().await;
}

#[tokio::test]
async fn a_join_cut_off_after_the_claim_still_tells_clients() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    let host = open_host(dir.path()).await;
    switch_on(&host);

    let cut = reconcile_with(&host, &*record, &ctx("m-b", "travel"), &|p| {
        p == Point::Demoted
    })
    .await;

    assert!(cut.is_err(), "the run was cut off");
    assert_eq!(status_main(&host), Some(founder_main()));
    host.shutdown().await;
}

#[tokio::test]
async fn host_start_reads_the_view_from_the_last_run() {
    let dir = tempfile::tempdir().unwrap();
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-b".into()),
            main: Some(MainRef {
                bot_id: "goat".into(),
                machine: "m-founder".into(),
            }),
            local_main: LocalMain::Discarded {
                bot_id: goat2_contracts::BotId::new("goat"),
            },
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    // Host start with the switch on reads the view the last run left.
    let host = open_host_switched(dir.path(), Some(true)).await;
    assert_eq!(status_main(&host), Some(founder_main()));
    host.shutdown().await;
}

#[tokio::test]
async fn with_the_switch_off_clients_are_told_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let record = founded_record();
    // GOAT2_POOL=0 at host start.
    let host = open_host_switched(dir.path(), Some(false)).await;
    // The journal names a main elsewhere, but the switch is off: no view, no wake.
    reconcile(&host, &*record, &ctx("m-b", "travel"))
        .await
        .unwrap();
    assert!(read_journal(dir.path()).unwrap().main_elsewhere());
    assert!(!pool_view::refresh(&host));
    assert_eq!(status_main(&host), None);
    host.shutdown().await;
}

#[test]
fn a_main_whose_ids_cannot_be_sent_is_left_out() {
    let journal = |machine: &str, main_machine: &str, bot: &str| JoinJournal {
        machine: Some(machine.into()),
        main: Some(MainRef {
            bot_id: bot.into(),
            machine: main_machine.into(),
        }),
        ..Default::default()
    };
    assert_eq!(
        pool_view::main_elsewhere(&journal("m-b", "m-founder", "goat")),
        Some(founder_main())
    );
    assert_eq!(
        pool_view::main_elsewhere(&journal("m-b", "m-b", "goat")),
        None
    );
    assert_eq!(
        pool_view::main_elsewhere(&journal("m-b", "bad id/with slash", "goat")),
        None
    );
    assert_eq!(
        pool_view::main_elsewhere(&journal("m-b", "m-founder", " ")),
        None
    );
}
