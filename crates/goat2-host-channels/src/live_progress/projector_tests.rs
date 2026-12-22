use goat2_contracts::Epoch;
use serde_json::json;

use super::super::tests::{answer, finished, item, line, opened, resolved, started, text};
use super::*;

fn phase(projector: &Projector) -> Phase {
    projector.view().phase
}

#[test]
fn started_items_become_phases_and_end_with_the_item() {
    let cases = [
        (
            json!({"type":"command_execution","input":"cargo nextest run -p x"}),
            Phase::Testing,
        ),
        (
            json!({"type":"command_execution","input":"bash -lc 'pnpm --filter web test'"}),
            Phase::Testing,
        ),
        (
            json!({"type":"command_execution","input":"/opt/bin/pytest -q"}),
            Phase::Testing,
        ),
        (
            json!({"type":"command_execution","input":"cat latest.txt"}),
            Phase::Command,
        ),
        (
            json!({"type":"command_execution","input":"cat a","commandActions":[{"type":"read","path":"a"}]}),
            Phase::Reading,
        ),
        (
            json!({"type":"command_execution","input":"rg a","commandActions":[{"type":"search","query":"a"}]}),
            Phase::Searching,
        ),
        (
            json!({"type":"file_change","fileName":"a.rs"}),
            Phase::Editing,
        ),
        (json!({"type":"web_search"}), Phase::Web),
        (json!({"type":"file_search"}), Phase::Searching),
    ];
    for (body, expected) in cases {
        let mut projector = Projector::default();
        let shown = body.to_string();
        assert_eq!(
            projector.apply(&started("i1", "running", body.clone())),
            Signal::View
        );
        assert_eq!(phase(&projector), expected, "{shown}");
        let done = line(
            3,
            json!({"type":"item.completed","runId":"r","item":item("i1", "completed", body),"engineLocator":null}),
        );
        projector.apply(&done);
        assert_eq!(phase(&projector), Phase::Working, "{shown}");
    }
}

#[test]
fn a_waiting_run_wins_over_what_it_runs_and_the_newest_item_wins_among_running_ones() {
    let mut projector = Projector::default();
    projector.apply(&text("r1", "reasoning_text"));
    assert_eq!(phase(&projector), Phase::Thinking);
    projector.apply(&text("a1", "assistant_text"));
    assert_eq!(phase(&projector), Phase::Writing);
    assert_eq!(projector.apply(&text("a1", "assistant_text")), Signal::None);
    projector.apply(&started("i1", "running", json!({"type":"web_search"})));
    projector.apply(&started(
        "i2",
        "running",
        json!({"type":"file_change","fileName":"a"}),
    ));
    assert_eq!(phase(&projector), Phase::Editing);
    projector.apply(&opened(4, "q1"));
    assert_eq!(phase(&projector), Phase::Waiting);
    projector.apply(&resolved(5, "q1"));
    assert_eq!(phase(&projector), Phase::Editing);
    projector.apply(&ThreadLive::TextDone {
        item_id: ItemId::new("a1"),
    });
    projector.apply(&started(
        "i2",
        "cancelled",
        json!({"type":"file_change","fileName":"a"}),
    ));
    assert_eq!(phase(&projector), Phase::Web);
}

#[test]
fn only_the_turns_own_plan_is_read() {
    let steps = |status: &str| json!({"type":"todo_list","planId":"p","steps":[{"id":"1","text":"Read","status":status}]});
    let mut projector = Projector::default();
    projector.apply(&started("p1", "running", steps("running")));
    assert_eq!(projector.view().plan[0].state, StepState::Running);
    let mut nested = item("p2", "running", steps("completed"));
    nested["parentItemId"] = json!("sub");
    projector.apply(&ThreadLive::ItemStarted(std::sync::Arc::new(
        serde_json::from_value(nested).unwrap(),
    )));
    assert_eq!(projector.view().plan[0].state, StepState::Running);
}

#[test]
fn run_edges_answers_and_lost_events_are_reported() {
    let mut projector = Projector::default();
    projector.apply(&opened(2, "q1"));
    projector.apply(&started("i1", "running", json!({"type":"web_search"})));
    projector.resync();
    assert_eq!(phase(&projector), Phase::Waiting);
    assert_eq!(projector.apply(&finished(5)), Signal::RunEdge);
    assert_eq!(phase(&projector), Phase::Working);
    assert_eq!(projector.apply(&answer(6, "result")), Signal::Answer(6));
    assert_eq!(projector.apply(&answer(7, "ack")), Signal::None);
    let reset = ThreadLive::Reset {
        epoch: Epoch::new("e"),
        reason: goat2_contracts::ResetReason::EpochChanged,
    };
    assert_eq!(projector.apply(&reset), Signal::RunEdge);
}
