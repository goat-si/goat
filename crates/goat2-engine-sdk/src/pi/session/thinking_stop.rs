//! Stops an engine whose model sends nothing but empty thinking.
use super::*;

/// How long an engine may take to end the turn once it is told to stop.
const SETTLE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(50);

/// Tells the engine to stop `turn`, whose failure the translator already holds: the turn then ends with
/// it as any other turn does, keeping the session alive. An engine that does not stop is ended.
pub(super) fn stop_loop_turn(
    turn: String,
    fallback_reason: String,
    shared: Arc<StateLock>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
) {
    tokio::spawn(async move {
        let asked = async {
            client.call_bounded(json!({"type":"abort"}), SETTLE).await?;
            // A message that waits behind the loop would start it again.
            client
                .call_bounded(json!({"type":"clear_queue"}), SETTLE)
                .await?;
            Ok::<_, CallError>(())
        };
        let asked = asked.await.is_ok();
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
        if asked {
            let ended = async {
                while shared.lock().await.turn.as_deref() == Some(turn.as_str()) {
                    tokio::time::sleep(POLL).await;
                }
            };
            if tokio::time::timeout(SETTLE, ended).await.is_ok() {
                return;
            }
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
