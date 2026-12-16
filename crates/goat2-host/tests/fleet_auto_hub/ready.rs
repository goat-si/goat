//! #6135. A second reader of the applied record must not hide a Ready owner's bots.
use super::*;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_contracts::{BotId, HostFrame};
use goat2_host::bot::{pool, pool_brain};
use std::collections::BTreeSet;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;

async fn cards(desktop: &Desktop, ready: &PoolOwner) -> Vec<BotProfile> {
    let host = &desktop.host;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(Arc::new(host.clone()));
    let mut server = tokio::task::JoinSet::new();
    server.spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=test"))
        .await
        .unwrap();

    // The WebSocket is connected and the host operational. Pin one applied read for
    // the initial cards answer and synchronous projections only. An async status
    // feed would itself wait on a busy record and mask a missing snapshot.
    let node = desktop.cp.node().unwrap();
    let (entered, held) = oneshot::channel();
    let (release, done) = std::sync::mpsc::sync_channel(1);
    let reader = tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(node.read(|_| {
            entered.send(()).unwrap();
            done.recv_timeout(Duration::from_secs(30))
                .expect("snapshot stalled");
        }))
    });
    held.await.unwrap();
    socket
        .send(Message::text(
            r#"{"type":"subscribe_cards","subId":"bots"}"#,
        ))
        .await
        .unwrap();
    let mut bots = Vec::new();
    loop {
        let Message::Text(text) = socket.next().await.expect("cards socket closed").unwrap() else {
            continue;
        };
        match serde_json::from_str::<HostFrame>(&text).unwrap() {
            HostFrame::BotChanged { sub_id, bot }
                if sub_id == "bots" && bot.archived_at.is_none() =>
            {
                bots.push(*bot)
            }
            HostFrame::CardsCaughtUp { sub_id, .. } if sub_id == "bots" => break,
            HostFrame::Error { code, .. } => panic!("subscribe_cards failed: {code}"),
            _ => {}
        }
    }
    let status = owner(host);
    let lookups: Vec<_> = ready
        .roster
        .values()
        .map(|id| host.roster_bot(&BotId::from(id.as_str())))
        .collect();
    release.send(()).unwrap();
    reader.await.unwrap();
    socket.close(None).await.unwrap();
    server.shutdown().await;

    let ids: BTreeSet<_> = bots.iter().map(|b| b.bot_id.as_str()).collect();
    assert_eq!(
        ids,
        ready.roster.values().map(String::as_str).collect(),
        "active BotChanged snapshot"
    );
    assert_eq!(bots.len(), ready.roster.len());
    assert_eq!(status.as_ref(), Some(ready));
    for (id, lookup) in ready.roster.values().zip(lookups) {
        assert_eq!(
            lookup.as_ref(),
            bots.iter().find(|b| b.bot_id.as_str() == id),
            "lookup for {id}"
        );
    }
    bots
}

pub(super) async fn check_owner(desktop: &Desktop, ready: &PoolOwner, label: &str) {
    assert_eq!(ready.phase, PoolOwnerPhase::Ready);
    let host = &desktop.host;
    wait("local brain lease", || {
        pool_brain::held(host).is_some_and(|lease| {
            lease.machine == ready.node_id && lease.expires_at_ms > pool_brain::now_ms()
        })
    })
    .await;
    let bots = timeout(Duration::from_secs(30), cards(desktop, ready))
        .await
        .expect("cards snapshot");
    let mut stale = ready.clone();
    stale.roster_revision += 1;
    let stale_text = format!("stale-{label}");
    let refusal = timeout(
        Duration::from_secs(60),
        host.command(input(&bots[0], &stale_text, Some(&stale))),
    )
    .await
    .expect("stale SendInput timed out")
    .unwrap_err();
    assert_eq!(refusal.reason, "not_available");
    assert!(
        !host
            .store()
            .read_after(&bots[0].session_thread_id, 0)
            .unwrap()
            .iter()
            .any(|line| matches!(&line.event, LogEvent::InputAccepted(i) if i.text == stale_text))
    );

    // Real sends require exclusive Raft applies. Keep taking short reads while
    // they run, relinquishing the record on every iteration.
    let node = desktop.cp.node().unwrap();
    let (started, running) = oneshot::channel();
    let (watch, guard) = oneshot::channel::<()>();
    let reader = tokio::spawn(async move {
        node.read(|_| started.send(()).unwrap()).await;
        while !watch.is_closed() {
            node.read(|s| s.hub.clone()).await;
            tokio::task::yield_now().await;
        }
    });
    running.await.unwrap();
    for bot in bots {
        talk(host, &bot, label, Some(ready)).await;
        desktop.history(&bot, label);
    }
    drop(guard);
    reader.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn solo_ready_cards_and_sends_survive_applied_readers_and_restart() {
    let desktop = Desktop::upgrade(B).await;
    check_owner(&desktop, &desktop.solo, "solo").await;
    let Desktop {
        host,
        cp,
        dir,
        main,
        planner,
        solo,
    } = desktop;
    host.shutdown().await;
    drop((host, cp));
    assert!(dir.path().join("control/auto-initialized").is_file());
    let journal = pool::read_journal(dir.path()).unwrap();
    assert!(journal.enrolled && journal.local_main == pool::LocalMain::Kept);
    // Reopen the original record with the earlier, enrolled-but-unfinished
    // join step. Startup must reconcile it from the committed main.
    let mut unfinished = journal.clone();
    unfinished.main = None;
    unfinished.local_main = pool::LocalMain::Undecided;
    pool::write_journal(dir.path(), &unfinished).unwrap();
    let host = Desktop::open(B, dir.path(), 2).await;
    let reopened = Desktop::install(host, main, planner, dir).await;
    assert_eq!(reopened.solo, solo);
    assert_eq!(pool::read_journal(reopened.dir.path()).unwrap(), journal);
    reopened.history(&reopened.main, "solo");
    reopened.history(reopened.planner.as_ref().unwrap(), "solo");
    check_owner(&reopened, &solo, "restart").await;
    reopened.host.shutdown().await;
}
