#![cfg(unix)]
//! What an OmO session tells the host about work it still waits for after a turn (goat2-releases#4): the
//! engine's lifecycle and quiescence, read again when the host asks, and the notice when it has to end.
mod omo_rpc_support;

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{EngineHandle, ProgramStatus};
use omo_rpc_support::{Host, finished, settled, turn, until};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

const FULL: RuntimeMode = RuntimeMode::FullAccess;

fn lifecycle(state: &str, seq: u64, waiting_on: Value) -> Value {
    json!({"state":state,"seq":seq,"waitingOn":waiting_on})
}

fn monitor(seq: u64) -> Value {
    lifecycle(
        "waiting_background",
        seq,
        json!({"children":0,"background":[{"source":"terminal-monitors","activeCount":1}],"human":[]}),
    )
}

fn event(lifecycle: Value) -> Value {
    json!({"type":"session_lifecycle","sessionId":"s","lifecycle":lifecycle})
}

/// The further fields the scripted host answers get_state with from now on.
fn state(host: &Host, fields: Value) {
    let text = fields.to_string();
    let inner = &text[1..text.len() - 1];
    let more = if inner.is_empty() { "" } else { "," };
    std::fs::write(host.0.join("state"), format!("{more}{inner}")).unwrap();
}

async fn after_a_turn(host: &Host) -> EngineHandle {
    let mut handle = host.start(FULL, &[]).await;
    turn(&handle, FULL).await;
    until(&mut handle, finished).await;
    handle
}

#[tokio::test]
async fn what_the_engine_waits_for_decides_whether_it_is_needed() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let quiet = |blockers: &[&str]| json!({"quiet":blockers.is_empty(),"blockers":blockers});
    let failed = |at: u64| json!({"state":"failed","seq":4,"failure":{"reason":"provider_error","retryAtMs":at}});
    let host = Host::new().plays("turn", &[settled()]);
    let mut handle = after_a_turn(&host).await;
    for (needed, fields) in [
        (false, json!({})),
        (
            false,
            json!({"lifecycle":lifecycle("done", 4, Value::Null),"quiescence":quiet(&[])}),
        ),
        (true, json!({"lifecycle":monitor(4)})),
        (
            true,
            json!({"lifecycle":lifecycle("waiting_children", 4, json!({"children":2,"background":[]}))}),
        ),
        (
            true,
            json!({"lifecycle":lifecycle("running", 4, Value::Null)}),
        ),
        (
            true,
            json!({"lifecycle":{"state":"done","seq":4,"restoring":true}}),
        ),
        // A wait for a person comes first in the state, over a monitor that runs too.
        (
            true,
            json!({"lifecycle":lifecycle("waiting_human", 4, json!({"children":0,"background":[{"source":"m"}]}))}),
        ),
        (
            true,
            json!({"lifecycle":lifecycle("held", 4, json!({"children":0,"background":[],"backgroundOmitted":1}))}),
        ),
        // Waiting only for a person needs no process, whatever quiet says.
        (
            false,
            json!({"lifecycle":lifecycle("waiting_human", 4, json!({"children":0,"background":[]})),"quiescence":quiet(&["question"])}),
        ),
        (
            false,
            json!({"lifecycle":lifecycle("paused", 4, Value::Null),"quiescence":quiet(&["run_paused","interrupted_run"])}),
        ),
        (
            true,
            json!({"lifecycle":lifecycle("done", 4, Value::Null),"quiescence":quiet(&["question","session_work"])}),
        ),
        (
            true,
            json!({"lifecycle":lifecycle("done", 4, Value::Null),"quiescence":quiet(&["something_new"])}),
        ),
        (
            true,
            json!({"lifecycle":lifecycle("done", 4, Value::Null),"quiescence":{"quiet":false}}),
        ),
        // A retry is work until its time has passed, unless one is still under way.
        (
            true,
            json!({"lifecycle":failed(now + 3_600_000),"quiescence":quiet(&["retry"])}),
        ),
        (
            false,
            json!({"lifecycle":failed(now - 1),"quiescence":quiet(&["retry"])}),
        ),
        (
            true,
            json!({"lifecycle":failed(now - 1),"quiescence":quiet(&["retry"]),"retryAttempt":1}),
        ),
        (
            true,
            json!({"lifecycle":failed(now - 1),"quiescence":quiet(&["retry"]),"retryWait":{"until":"x"}}),
        ),
    ] {
        // The engine says so when a turn ends: work that ends between turns still holds it for a while.
        state(&host, fields.clone());
        turn(&handle, FULL).await;
        until(&mut handle, finished).await;
        assert_eq!(
            handle.session.background_work_now().await,
            needed,
            "{fields}"
        );
        assert_eq!(
            handle.session.has_pending_background_work(),
            needed,
            "{fields}"
        );
    }
    // The next message is taken while the process is held.
    state(&host, json!({"lifecycle":monitor(4)}));
    turn(&handle, FULL).await;
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_lifecycle_event_counts_until_the_next_one() {
    let host = Host::new().plays("turn", &[event(monitor(4)), settled()]);
    let mut handle = after_a_turn(&host).await;
    assert!(handle.session.has_pending_background_work());
    let _host = host.plays(
        "turn",
        &[event(lifecycle("done", 5, Value::Null)), settled()],
    );
    turn(&handle, FULL).await;
    until(&mut handle, finished).await;
    assert!(!handle.session.has_pending_background_work());
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_event_older_than_the_state_read_at_the_start_is_ignored() {
    let host = Host::new().plays("start", &[event(lifecycle("done", 3, Value::Null))]);
    state(&host, json!({"lifecycle":monitor(4)}));
    let handle = host.start(FULL, &[]).await;
    // Its answer comes after the event.
    std::fs::write(host.0.join("state"), "").unwrap();
    assert!(handle.session.background_work_now().await);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_engine_that_does_not_answer_is_needed_for_two_reads() {
    let host = Host::new().plays("turn", &[settled()]);
    let handle = after_a_turn(&host).await;
    std::fs::write(host.0.join("mute"), "").unwrap();
    for needed in [true, true, false] {
        assert_eq!(handle.session.background_work_now().await, needed);
    }
    // Known work stays known, and an answer starts the count again.
    std::fs::remove_file(host.0.join("mute")).unwrap();
    state(&host, json!({"lifecycle":monitor(4)}));
    assert!(handle.session.background_work_now().await);
    std::fs::write(host.0.join("mute"), "").unwrap();
    for _ in 0..3 {
        assert!(handle.session.background_work_now().await);
    }
    handle.session.shutdown().await;
    assert!(
        !handle.session.background_work_now().await,
        "an ended engine is not needed"
    );
}

#[tokio::test]
async fn ending_the_engine_names_the_work_it_takes_along() {
    let said = |tasks: &str, them: &str| {
        Some(format!(
            "OmO stopped with {tasks} still running. That work ended with it and will not wake this thread. Send a message to have the agent check on {them}."
        ))
    };
    for (fields, records, notice) in [
        (json!({}), vec![], None),
        (
            json!({"lifecycle":monitor(4)}),
            vec![],
            said("1 background task", "it"),
        ),
        (
            json!({"lifecycle":lifecycle("waiting_children", 4, json!({"children":2,"background":[{"source":"m"}]}))}),
            vec![],
            said("1 background task and 2 child tasks", "them"),
        ),
        (
            json!({"lifecycle":{"state":"waiting_children","seq":4}}),
            vec![],
            said("1 child task", "it"),
        ),
        (
            json!({}),
            vec![
                json!({"type":"background_set","items":[{"kind":"bash_session","id":"b"}],"omittedItems":2}),
            ],
            said("3 background tasks", "them"),
        ),
        // The engine is held for this, but nothing of the person's is lost.
        (
            json!({"lifecycle":lifecycle("running", 4, Value::Null)}),
            vec![],
            None,
        ),
    ] {
        for forced in [false, true] {
            let mut records = records.clone();
            records.push(settled());
            let host = Host::new().plays("turn", &records);
            state(&host, fields.clone());
            let handle = after_a_turn(&host).await;
            if forced {
                handle.session.force_shutdown("stopped by the person").await;
            } else {
                handle.session.shutdown().await;
            }
            assert_eq!(
                handle.session.take_dropped_work_notice(),
                notice,
                "{fields} forced={forced}"
            );
            assert_eq!(handle.session.take_dropped_work_notice(), None, "told once");
        }
    }
}

#[tokio::test]
async fn a_replaced_program_waits_for_the_background_work() {
    let host = Host::new().plays("turn", &[settled()]);
    state(&host, json!({"lifecycle":monitor(4)}));
    let mut handle = after_a_turn(&host).await;
    let program = host.0.join("omo");
    let next = host.0.join("next");
    std::fs::copy(&program, &next).unwrap();
    std::fs::rename(&next, &program).unwrap();
    assert_eq!(handle.session.program_status(), ProgramStatus::Unknown);
    state(
        &host,
        json!({"lifecycle":lifecycle("done", 5, Value::Null)}),
    );
    turn(&handle, FULL).await;
    until(&mut handle, finished).await;
    assert!(!handle.session.background_work_now().await);
    assert_eq!(handle.session.program_status(), ProgramStatus::Stale);
    handle.session.shutdown().await;
}
