//! Read marks and `ThreadCard.unread` (contracts step 2, owner decision): thin `&Host` wiring over
//! `goat2_host_ports::bot::attention`.

use goat2_contracts::{LogLine, ThreadCard, ThreadId};
use goat2_host_ports::bot::attention as pure;

use crate::core::Host;

pub use pure::{Attention, Reading, TimerWake, is_news, stored_marks};

pub(crate) fn begin_timer_wake(
    host: &Host,
    thread: &ThreadId,
    expected_seq: u64,
    at: &str,
) -> (bool, Option<TimerWake>) {
    pure::begin_timer_wake_with(
        &host.options().data_dir,
        &host.inner.bot.state().attention,
        thread,
        expected_seq,
        at,
    )
}

pub(crate) fn commit_timer_wake(host: &Host, thread: &ThreadId, actual_seq: u64, at: &str) -> bool {
    pure::commit_timer_wake_with(
        &host.options().data_dir,
        &host.inner.bot.state().attention,
        thread,
        actual_seq,
        at,
    )
}

pub(crate) fn clear_acked_expired_snooze(host: &Host, thread: &ThreadId) {
    pure::clear_acked_expired_snooze_with(&host.inner.bot.state().attention, thread);
}

pub(crate) fn rollback_timer_wake(host: &Host, thread: &ThreadId, previous: Option<TimerWake>) {
    pure::rollback_timer_wake_with(&host.inner.bot.state().attention, thread, previous);
}

pub(crate) fn forget(host: &Host, thread: &ThreadId) {
    pure::forget_with(
        &host.options().data_dir,
        &host.inner.bot.state().attention,
        thread,
    );
}

pub(crate) fn noted(host: &Host, card: &ThreadCard, lines: &[LogLine]) {
    pure::noted_with(
        &host.options().data_dir,
        &host.inner.bot.state().attention,
        card,
        lines,
    );
}

pub fn serve(host: &Host, card: ThreadCard) -> ThreadCard {
    pure::serve_with(
        &host.options().data_dir,
        &host.inner.bot.state().attention,
        host.store().as_ref(),
        card,
    )
}

pub(crate) fn serve_snapshot(host: &Host, card: ThreadCard) -> (ThreadCard, bool) {
    pure::serve_snapshot_with(&host.inner.bot.state().attention, &*host.inner.store, card)
}

pub(crate) fn refresh_snapshots(host: &Host, threads: Vec<ThreadId>) {
    pure::refresh_snapshots_with(&host.inner.bot.state().attention, threads);
}

fn start_snapshot_worker(host: &Host) {
    let h = host.clone();
    let task = tokio::spawn(async move {
        let notify = h
            .inner
            .bot
            .state()
            .attention
            .lock()
            .expect("attention")
            .pending_notify();
        loop {
            let id = h
                .inner
                .bot
                .state()
                .attention
                .lock()
                .expect("attention")
                .pop_pending();
            let Some(id) = id else {
                notify.notified().await;
                continue;
            };
            let h2 = h.clone();
            if let Err(err) = tokio::task::spawn_blocking(move || {
                if let Some(rollups) = h2.store().rollups() {
                    rollups.resolve_thread(&id);
                }
                h2.note_read_refreshed(std::slice::from_ref(&id));
                h2.publish_refreshed(&id);
            })
            .await
            {
                tracing::warn!(%err, "snapshot unread refresh failed");
            }
        }
    });
    host.track(&task);
}

/// Returns the threads marked and the ones this host does not have.
pub fn mark_read(host: &Host, reading: pure::Reading) -> (Vec<ThreadId>, Vec<ThreadId>) {
    let attention = &host.inner.bot.state().attention;
    let dir = &host.options().data_dir;
    let (found, missing) = pure::mark_found(dir, attention, host.store().as_ref(), reading);
    let mut badge = None;
    for (card, read) in &found {
        host.settle(&card.id, card.open_asks, |s| s.read(read, &mut badge));
    }
    (
        found.into_iter().map(|(card, _)| card.id).collect(),
        missing,
    )
}

pub fn flush(host: &Host) -> std::io::Result<()> {
    let state = host.inner.bot.state();
    pure::flush_with(
        &host.options().data_dir,
        &state.attention,
        &state.attention_flush,
    )
}

pub fn start(host: &Host) {
    let wake = {
        let mut a = host.inner.bot.state().attention.lock().expect("attention");
        pure::load_at(&host.options().data_dir, &mut a);
        a.dirty_notify()
    };
    start_snapshot_worker(host);
    let h = host.clone();
    let task = tokio::spawn(async move {
        let mut backoff = goat2_host_kit::backoff::WriteRetryBackoff::default();
        loop {
            wake.notified().await;
            tokio::time::sleep(backoff.delay()).await;
            let h2 = h.clone();
            let outcome = match tokio::task::spawn_blocking(move || flush(&h2)).await {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(err) => Err(format!("the flush task failed: {err}")),
            };
            if backoff.settle(pure::FILE, outcome) {
                let state = h.inner.bot.state();
                state.attention.lock().expect("attention").mark_dirty();
            }
        }
    });
    host.track(&task);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{CardUpdate, WsHost};
    use crate::core::HostOptions;
    use goat2_contracts::LogEvent;
    use std::sync::Arc;

    fn result(text: &str) -> LogEvent {
        LogEvent::UserNotified(goat2_contracts::UserNotified {
            work: None,
            stall: None,
            webhook: None,
            run_id: None,
            kind: goat2_contracts::NotifyKind::Result,
            text: text.into(),
            source: None,
        })
    }

    #[tokio::test]
    async fn legacy_snapshot_is_refreshed_after_historical_scan() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let id = host.bots_snapshot()[0].session_thread_id.clone();
        host.store().append(&id, vec![result("ready")]).unwrap();
        // More quiet runs than the four pages scanned in an ordinary thread.
        host.store()
            .append(&id, vec![result("NO_REPLY"); 260])
            .unwrap();
        // With `thread_marks` seeded by the store, cold snapshots resolve unread without scanning.
        host.inner
            .bot
            .state()
            .attention
            .lock()
            .unwrap()
            .clear_news_cache(&id);
        let (seeded, seeded_unknown) = host.serve_snapshot_card(host.store().card(&id).unwrap());
        assert!(!seeded_unknown);
        assert!(seeded.unread);
        host.store().flush().unwrap();
        host.shutdown().await;
        drop(host);

        // Simulate a legacy index predating `thread_marks` (`through == 0 < applied_seq`).
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        db.execute_batch("DROP TABLE thread_marks; DROP TABLE group_rollups;")
            .unwrap();
        drop(db);

        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 2, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let (initial, unknown) = host.serve_snapshot_card(host.store().card(&id).unwrap());
        assert!(unknown);
        assert!(!initial.unread);
        // Serving the card looks at four pages only, and does not take that for an answer.
        assert!(!host.serve_card(host.store().card(&id).unwrap()).unread);
        assert!(host.serve_snapshot_card(host.store().card(&id).unwrap()).1);
        let mut rx = host.watch_cards();
        host.refresh_snapshot_cards(vec![id.clone()]);
        let refreshed = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if let Ok(CardUpdate::Refreshed(card)) = rx.recv().await
                    && card.id == id
                {
                    break card;
                }
            }
        })
        .await
        .expect("historical card refresh");
        assert!(refreshed.unread);
        assert!(
            host.serve_snapshot_card(host.store().card(&id).unwrap())
                .0
                .unread
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn silent_bot_runs_keep_the_last_answer_unread() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let id = host.bots_snapshot()[0].session_thread_id.clone();
        let silent = result("`HEARTBEAT_OK`");
        host.append(&id, vec![result("ready")]).unwrap();
        // More quiet runs than the four pages scanned in an ordinary thread.
        host.append(&id, vec![silent.clone(); 260]).unwrap();
        host.inner
            .bot
            .state()
            .attention
            .lock()
            .unwrap()
            .clear_news_cache(&id);
        let card = || host.store().card(&id).unwrap();
        let (snapshot, unknown) = host.serve_snapshot_card(card());
        assert!(!unknown);
        assert!(snapshot.unread);
        assert!(host.serve_card(card()).unread);
        let mark = card().applied_seq;
        host.store().rollups().unwrap().note_read(&id, mark);
        host.append(&id, vec![silent]).unwrap();
        assert!(!host.serve_card(card()).unread);
        host.shutdown().await;
    }
}
