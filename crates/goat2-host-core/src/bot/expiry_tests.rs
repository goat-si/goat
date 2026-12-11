//! Perf-R8: the expiry tick runs only while a thread has an open ask (or bot proposals are on).

use std::sync::Arc;

use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn host(dir: &std::path::Path) -> Host {
    let (store, _) = LaneAStore::open_unsynced(dir).unwrap();
    let mut opts = HostOptions::new(dir.to_owned(), 1, "test".into(), dir.display().to_string());
    opts.bot_proposals_enabled = false;
    Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_idle_host_never_runs_the_expiry_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    super::expiry::start(&host);
    settle().await;
    let tick = host.options().bot_guards.expiry_tick;
    for _ in 0..5 {
        tokio::time::advance(tick).await;
        settle().await;
    }
    assert_eq!(
        host.inner.bot.state().expiry.passes(),
        0,
        "no sweep without an open ask"
    );
}

#[tokio::test(start_paused = true)]
async fn an_open_ask_arms_the_expiry_sweep_and_its_close_disarms_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    super::expiry::start(&host);
    settle().await;
    let tick = host.options().bot_guards.expiry_tick;
    let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.open_asks = 1;
    let _ = host
        .inner
        .cards_tx
        .send(crate::api::CardUpdate::Changed(Arc::new(card.clone())));
    settle().await;
    tokio::time::advance(tick).await;
    settle().await;
    assert_eq!(
        host.inner.bot.state().expiry.passes(),
        1,
        "an open ask arms the sweep"
    );
    card.open_asks = 0;
    let _ = host
        .inner
        .cards_tx
        .send(crate::api::CardUpdate::Changed(Arc::new(card)));
    settle().await;
    for _ in 0..5 {
        tokio::time::advance(tick).await;
        settle().await;
    }
    assert_eq!(
        host.inner.bot.state().expiry.passes(),
        1,
        "asleep once the ask is closed"
    );
}

/// Review R1 P2: a pending escalation body with no open ask (a crash between writing it and
/// opening its request) still arms the sweep, which removes it once it expired.
#[tokio::test(start_paused = true)]
async fn an_orphaned_escalation_body_keeps_the_sweep_armed() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("bot/pending_escalations");
    std::fs::create_dir_all(&pending).unwrap();
    std::fs::write(pending.join("orphan.json"), "{}").unwrap();
    let host = host(dir.path());
    super::expiry::start(&host);
    settle().await;
    tokio::time::advance(host.options().bot_guards.expiry_tick).await;
    settle().await;
    assert_eq!(
        host.inner.bot.state().expiry.passes(),
        1,
        "a pending body arms the sweep"
    );
}

/// Review R2 P2: a stale refresh that re-adds a thread whose asks closed keeps the sweep armed for
/// one pass at most: the sweep checks the set against the store.
#[tokio::test(start_paused = true)]
async fn a_stale_refresh_arms_the_sweep_once_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    super::expiry::start(&host);
    settle().await;
    let tick = host.options().bot_guards.expiry_tick;
    let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.open_asks = 1;
    let _ = host
        .inner
        .cards_tx
        .send(crate::api::CardUpdate::Refreshed(Arc::new(card)));
    settle().await;
    for _ in 0..5 {
        tokio::time::advance(tick).await;
        settle().await;
    }
    assert_eq!(
        host.inner.bot.state().expiry.passes(),
        1,
        "one pass, then the store says no ask is open"
    );
}
