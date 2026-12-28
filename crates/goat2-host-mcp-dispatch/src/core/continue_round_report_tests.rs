//! `task.create {continueFrom}` between the end of a child's run and its report on the parent's log.
//! The child's runtime goes idle before the parent's actor writes `child.reported`, so for a moment
//! the child is not busy while the parent's fold still counts it as running. The store refuses a
//! `child.started` then ("child ... is already running").

use goat2_contracts::{
    ChildReported, ChildResultStatus, ChildStarted, ItemId, LogEvent, ParentRef, ProjectText,
    RunId, ThreadCursor, ThreadId, ThreadKind, ThreadStartMcpInput, ThreadStartMcpRole,
};

use super::thread_start_replay_tests::{engine, host_with_parent};
use crate::HostMcp as _;
use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult, thread_start_input};
use crate::core::Host;
use crate::core::commands::{NewThread, create_thread};

const ROUND_2: &str = "Round 2 review";

/// A review child whose first round ended: idle, and still running in its parent's fold.
fn finished_child_not_reported(host: &Host, dir: &tempfile::TempDir, caller: &Caller) -> ThreadId {
    let child = create_thread(
        host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: "Review".into(),
            bot_id: None,
            parent: Some(ParentRef::new(
                caller.thread_id.clone(),
                ItemId::new("it_round_1"),
            )),
            launched_by: None,
            engine: engine(dir),
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    host.append(
        &caller.thread_id,
        vec![LogEvent::ChildStarted(ChildStarted {
            child_thread_id: child.clone(),
            task: "Round 1 review".into(),
            by_item_id: ItemId::new("it_round_1"),
        })],
    )
    .unwrap();
    assert!(!host.runtime_of(&child).is_some_and(|rt| rt.busy));
    assert!(counted_as_running(host, caller, &child));
    child
}

fn counted_as_running(host: &Host, caller: &Caller, child: &ThreadId) -> bool {
    let fold = host.store().fold(&caller.thread_id).unwrap();
    fold.running_child_ids.contains(child)
}

fn round_1_report(host: &Host, child: &ThreadId) -> LogEvent {
    LogEvent::ChildReported(ChildReported {
        child_thread_id: child.clone(),
        child_run_id: Some(RunId::new("run_round_1")),
        status: ChildResultStatus::Completed,
        summary: "Round 1 findings".into(),
        child_cursor: ThreadCursor {
            epoch: host.store().card(child).unwrap().epoch,
            seq: host.store().last_seq(child).unwrap(),
        },
    })
}

fn continue_args(child: &ThreadId) -> ThreadStartMcpInput {
    let mut args = thread_start_input(ROUND_2);
    args.role = Some(ThreadStartMcpRole::Review);
    args.continue_from = Some(ProjectText::parse(child.as_str()).unwrap());
    args
}

fn round_2_inputs(host: &Host, child: &ThreadId) -> usize {
    let lines = host.store().read_after(child, 0).unwrap();
    lines
        .iter()
        .filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text == ROUND_2))
        .count()
}

/// The parent records round 1 only after the call found the child idle and still counted: the call
/// waits for that record and then starts round 2.
#[tokio::test]
async fn a_round_continued_before_the_parent_recorded_the_last_one_waits_for_it() {
    let (dir, host, caller) = host_with_parent();
    let child = finished_child_not_reported(&host, &dir, &caller);
    let mcp = host.mcp();
    // Polled in this order on one thread: the report is written only once the call is pending.
    let (result, ()) = tokio::join!(
        biased;
        mcp.thread_start(&caller, continue_args(&child)),
        async {
            host.append(&caller.thread_id, vec![round_1_report(&host, &child)])
                .unwrap();
        }
    );
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("round 2 starts once round 1 is recorded, got {result:?}");
    };
    assert_eq!(value["started"]["childThreadId"], child.as_str());
    assert_eq!(round_2_inputs(&host, &child), 1);
    let lines = host.store().read_after(&caller.thread_id, 0).unwrap();
    let rounds: Vec<_> = lines
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::ChildStarted(c) if c.child_thread_id == child => Some(c.task.as_str()),
            LogEvent::ChildReported(c) if c.child_thread_id == child => Some(c.summary.as_str()),
            _ => None,
        })
        .take(3)
        .collect();
    assert_eq!(rounds, ["Round 1 review", "Round 1 findings", ROUND_2]);
}

/// The record does not come in time: the call answers a retryable `thread_busy` and writes nothing.
#[tokio::test]
async fn a_round_continued_while_the_last_one_stays_unrecorded_is_a_retryable_busy() {
    let (dir, host, caller) = host_with_parent();
    let child = finished_child_not_reported(&host, &dir, &caller);
    let before = (
        host.store().last_seq(&caller.thread_id),
        host.store().last_seq(&child),
    );
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        host.mcp().thread_start(&caller, continue_args(&child)),
    )
    .await
    .expect("the wait is bounded");
    let error = result.error().expect("round 1 is not recorded yet");
    assert_eq!(
        (&error.code, error.reason.as_str(), error.retryable),
        (&ErrorCode::Conflict, "thread_busy", true),
        "{error:?}"
    );
    let after = (
        host.store().last_seq(&caller.thread_id),
        host.store().last_seq(&child),
    );
    assert_eq!(before, after, "a refused round writes nothing");
}

/// A keyed call that stopped after its own `child.started` and before the child's input: the fold
/// counts the child because of this very round, so its retry sends the input.
#[tokio::test]
async fn a_retry_of_a_recorded_round_without_its_input_still_sends_it() {
    let (dir, host, caller) = host_with_parent();
    let child = finished_child_not_reported(&host, &dir, &caller);
    host.append(
        &caller.thread_id,
        vec![
            round_1_report(&host, &child),
            LogEvent::ChildStarted(ChildStarted {
                child_thread_id: child.clone(),
                task: ROUND_2.into(),
                by_item_id: ItemId::new(format!(
                    "mcp:{}:thread.continue:{child}:round-2",
                    caller.run_id
                )),
            }),
        ],
    )
    .unwrap();
    assert!(counted_as_running(&host, &caller, &child));
    let mut args = continue_args(&child);
    args.client_request_id = Some("round-2".into());
    let result = host.mcp().thread_start(&caller, args).await;
    assert!(matches!(result, SurfaceResult::Ok { .. }), "{result:?}");
    assert_eq!(round_2_inputs(&host, &child), 1);
}
