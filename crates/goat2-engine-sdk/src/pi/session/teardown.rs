//! Ending a session: the ordinary stop, and the forced one that does not wait for the engine.
use super::*;

/// What a forced stop gives the group between TERM and KILL.
const FORCE_GRACE: Duration = Duration::from_millis(300);
/// How long the caller of a forced stop waits. The teardown goes on after that.
const FORCE_CAP: Duration = Duration::from_secs(2);

impl PiSession {
    pub(super) async fn stop(&self) {
        self.flags.exited.store(true, Ordering::SeqCst);
        let mut state = self.shared.lock().await;
        // After Exited nothing more is emitted (its steers were settled before it).
        if !state.exited {
            state.withdraw_wake(&self.events);
            // Settle accepted steers first: nothing will run them after shutdown.
            state.cancel_unread(&self.events);
        }
        state.idle_probe = None;
        state.pending_prompts.clear();
        state.requests.clear();
        state.custom.clear();
        drop(state);
        self.client.conn.close_input().await;
        let mut forced = self.forced.subscribe();
        let mut process = self.process.lock().await;
        // A forced stop takes the process over. What this one had reaped stays recorded in it.
        tokio::select! {
            biased;
            _ = forced.wait_for(|forced| *forced) => {}
            _ = process.shutdown() => {}
        }
    }

    /// Runs on its own task: a caller that stops waiting leaves no half-stopped group behind.
    pub(super) async fn force_stop(&self, reason: &str) {
        self.flags.exited.store(true, Ordering::SeqCst);
        self.forced.send_replace(true);
        let (shared, events) = (Arc::clone(&self.shared), self.events.clone());
        let (client, process) = (Arc::clone(&self.client), Arc::clone(&self.process));
        let reason = reason.to_owned();
        let teardown = tokio::spawn(async move {
            // The pump can hold the state while it waits for the engine's answer. The group ends
            // meanwhile, which ends that wait.
            let settle = async {
                let mut state = shared.lock().await;
                if !state.exited {
                    state.withdraw_wake(&events);
                }
                state.exit(reason, &events);
            };
            let end = async {
                let mut process = process.lock().await;
                if tokio::time::timeout(FORCE_GRACE, process.terminate_group())
                    .await
                    .is_err()
                {
                    // An empty group's id can belong to someone else by now.
                    if process.group_alive() {
                        process.kill_group();
                    }
                    // Reaps what the kill ended.
                    process.terminate_group().await;
                }
            };
            tokio::join!(settle, client.conn.close_input(), end);
        });
        let _ = tokio::time::timeout(FORCE_CAP, teardown).await;
    }
}

impl Shared {
    fn withdraw_wake(&mut self, tx: &mpsc::UnboundedSender<EngineEvent>) {
        if let Some((key, _)) = self.wake.take() {
            let _ = tx.send(EngineEvent::ContinuationWithdrawn { key });
        }
    }
}
