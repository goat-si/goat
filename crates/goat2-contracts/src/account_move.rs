//! The marks a thread's move to another account of its provider leaves in the log (goat-si/goat#7245). Its running
//! turn ends as stopped by the host with [REASON], and the message [continue_input_id] names carries the work on.
//! Whoever waits for that turn waits for the one that message starts.

use crate::{Fold, InputId, LogEvent, LogLine, RunFinished, RunId, RunOutcome, StoppedBy};

/// run.finished reason of a turn that a move ended.
pub const REASON: &str = "Moved to another account";

const CONTINUE_INPUT_PREFIX: &str = "account-move:";

/// Whether a run ended because its thread was moved, so its work goes on.
pub fn ended(finished: &RunFinished) -> bool {
    finished.outcome == RunOutcome::Interrupted
        && finished.stopped_by == Some(StoppedBy::Host)
        && finished.reason.as_deref() == Some(REASON)
}

/// The message that carries on the work of run. One run is continued once.
pub fn continue_input_id(run: &RunId) -> InputId {
    InputId::new(format!("{CONTINUE_INPUT_PREFIX}{run}"))
}

/// Prefix of the id a message gets when it is sent again after a usage limit: retry:{run}:{message}.
pub const RETRY_INPUT_PREFIX: &str = "retry:";

/// The message that carries on the work of run after its thread moved, for a run that a move ended and for one that
/// reached a usage limit before the move. input is the message the caller waits for, when it knows it. None when the
/// thread did not move after the run: a retry on the same account is a run of its own.
pub fn carried_on(lines: &[LogLine], run: &RunId, input: Option<&InputId>) -> Option<InputId> {
    let is_end =
        |line: &&LogLine| matches!(&line.event, LogEvent::RunFinished(f) if &f.run_id == run);
    let mut after = lines.iter().skip_while(|line| !is_end(line));
    let LogEvent::RunFinished(end) = &after.next()?.event else {
        return None;
    };
    let next = continue_input_id(run);
    if ended(end) {
        return Some(next);
    }
    let retry = format!("{RETRY_INPUT_PREFIX}{run}:");
    let leaf = |id: &InputId| id.as_str().rsplit(':').next().map(str::to_owned);
    let (mut moved, mut first) = (false, None);
    for line in after {
        match &line.event {
            LogEvent::ProviderSwitched(_) => moved = true,
            LogEvent::RunStarted(_) => break,
            LogEvent::InputAccepted(sent)
                if moved
                    && (sent.input_id == next || sent.input_id.as_str().starts_with(&retry)) =>
            {
                if input.is_some_and(|input| leaf(input) == leaf(&sent.input_id)) {
                    return Some(sent.input_id.clone());
                }
                first.get_or_insert_with(|| sent.input_id.clone());
            }
            _ => {}
        }
    }
    first
}

/// Whether the message carries on a turn that a move ended.
pub fn is_continue_input(input_id: &InputId) -> bool {
    input_id.as_str().starts_with(CONTINUE_INPUT_PREFIX)
}

/// Whether the work of a turn that a move ended still waits in the queue.
pub fn waits_to_continue(fold: &Fold) -> bool {
    fold.queued_inputs
        .iter()
        .any(|queued| is_continue_input(&queued.input_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn log(events: &[serde_json::Value]) -> Vec<LogLine> {
        let line = |(seq, event): (usize, &serde_json::Value)| {
            let mut raw = json!({"v": 1, "seq": seq + 1, "at": "2026-12-24T00:00:00.000Z"});
            for (key, value) in event.as_object().unwrap() {
                raw[key] = value.clone();
            }
            serde_json::from_value(raw).unwrap()
        };
        events.iter().enumerate().map(line).collect()
    }

    fn finished(outcome: &str, moved: bool) -> serde_json::Value {
        let mut raw = json!({"type": "run.finished", "runId": "r1", "outcome": outcome});
        if moved {
            raw["reason"] = json!(REASON);
            raw["stoppedBy"] = json!("host");
        }
        raw
    }

    fn sent(id: &str) -> serde_json::Value {
        json!({"type": "input.accepted", "inputId": id, "from": {"kind": "system"}, "mode": "followup",
            "text": "x", "clientRequestId": id, "startsRun": true})
    }

    #[test]
    fn work_is_followed_only_when_its_thread_moved() {
        let selection = json!({"instanceId": "b", "model": "m"});
        let switched = json!({"type": "provider.switched", "contextHandoffId": "h", "providerInstanceId": "b",
            "modelSelection": selection, "fromProviderInstanceId": "a", "fromModelSelection": selection,
            "strategy": "full_thread_summary"});
        let later = json!({"type": "run.started", "runId": "r2", "inputIds": [], "generation": 1, "engineRef": null});
        let run = RunId::new("r1");
        let next = |events: &[serde_json::Value], input: Option<&str>| {
            carried_on(&log(events), &run, input.map(InputId::new).as_ref())
                .map(|id| id.to_string())
        };
        let failed = finished("failed", false);
        let (one, two) = (sent("retry:r1:one"), sent("retry:r1:two"));
        let moved = [failed.clone(), switched.clone(), one.clone(), two.clone()];
        assert_eq!(next(&moved, Some("two")).as_deref(), Some("retry:r1:two"));
        assert_eq!(
            next(&moved, Some("retry:r0:two")).as_deref(),
            Some("retry:r1:two")
        );
        assert_eq!(next(&moved, None).as_deref(), Some("retry:r1:one"));
        let goal = [failed.clone(), switched.clone(), sent("account-move:r1")];
        assert_eq!(next(&goal, Some("one")).as_deref(), Some("account-move:r1"));
        let host = [finished("interrupted", true)];
        assert_eq!(next(&host, None).as_deref(), Some("account-move:r1"));
        // The same account again after its reset, a later run, a stop by a person, and a run that is not over.
        assert_eq!(next(&[failed.clone(), one.clone()], None), None);
        assert_eq!(
            next(&[failed.clone(), switched.clone(), later, one], None),
            None
        );
        assert_eq!(next(&[finished("interrupted", false)], None), None);
        assert_eq!(next(&[switched], None), None);
    }
}
