//! Stops an engine whose model is stuck in empty thinking or a streaming echo loop.
use super::*;

/// How long an engine may take to end the turn once it is told to stop.
const SETTLE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(50);

/// Whether a stuck loop may terminate the engine process if the turn does not settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoopStopPolicy {
    /// Empty thinking loop: kill the process if the turn still refuses to settle.
    KillIfStuck,
    /// Echo loop breaker: abort only the degenerate response and never kill a live session.
    ResponseOnly,
}

/// Tells the engine to stop `turn`, whose failure the translator already holds: clears queued
/// prompts first (tolerating engines that reject `clear_queue`), then sends `abort`.
pub(super) fn stop_loop_turn(
    turn: String,
    fallback_reason: String,
    policy: LoopStopPolicy,
    shared: Arc<StateLock>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
) {
    tokio::spawn(async move {
        // Clear any queued prompts before aborting so a waiting prompt cannot restart the loop,
        // tolerating engines where `clear_queue` is unsupported (`CallError::Remote`).
        let cleared = match client
            .call_bounded(json!({"type":"clear_queue"}), SETTLE)
            .await
        {
            Ok(_) | Err(CallError::Remote(_)) => true,
            Err(_) => false,
        };
        let aborted = cleared
            && client
                .call_bounded(json!({"type":"abort"}), SETTLE)
                .await
                .is_ok();
        {
            let mut state = shared.lock().await;
            if state.turn.as_deref() != Some(turn.as_str()) {
                return;
            }
            state.abort_pending = false;
            if state.settled.is_some() && state.pending_prompts.is_empty() {
                start_probe(&mut state, shared.clone(), client.clone(), tx.clone()).await;
            }
        }
        if aborted {
            let ended = async {
                while shared.lock().await.turn.as_deref() == Some(turn.as_str()) {
                    tokio::time::sleep(POLL).await;
                }
            };
            if tokio::time::timeout(SETTLE, ended).await.is_ok() {
                return;
            }
            if policy == LoopStopPolicy::ResponseOnly {
                // Abort was accepted; never tear down the live session on slow settlement.
                return;
            }
        }
        if policy == LoopStopPolicy::ResponseOnly {
            return;
        }
        let mut state = shared.lock().await;
        if state.exited || state.turn.as_deref() != Some(turn.as_str()) {
            return;
        }
        state.fail_turn(&turn, &fallback_reason, &tx);
        let process = state.exit(fallback_reason, &tx);
        drop(state);
        if let Some(process) = process {
            process.lock().await.kill_group();
        }
    });
}
