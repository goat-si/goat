use super::*;

fn route(host: &str, node: Option<&str>) -> ReadRoute {
    ReadRoute {
        host_id: host.into(),
        node_id: node.map(Into::into),
    }
}

fn mark(host: &str, node: Option<&str>, id: &str, seq: u64) -> ReadMark {
    ReadMark {
        key: format!("{}::{id}", node.unwrap_or(host)),
        route: route(host, node),
        machine_name: node.map(Into::into),
        thread_id: id.into(),
        seq,
    }
}

fn many(count: usize) -> Vec<ReadMark> {
    (0..count)
        .map(|i| mark("h", None, &format!("t{i:04}"), 7))
        .collect()
}

fn connected(marks: Vec<ReadMark>) -> ReadQueue {
    let mut queue = ReadQueue::default();
    queue.host_ready("h", "c1", true, true);
    assert!(queue.note(marks).is_empty());
    queue
}

const TAKEN: ReadAnswer = ReadAnswer::Taken {
    missing: Vec::new(),
};

#[test]
fn many_reads_go_in_batches_one_after_the_other() {
    let mut queue = connected(many(1_200));
    let mut sizes = Vec::new();
    loop {
        let commands = queue.next_commands();
        assert!(queue.next_commands().is_empty(), "one at a time");
        let Some(command) = commands.first() else {
            break;
        };
        assert_eq!((commands.len(), command.is_batch), (1, true));
        sizes.push(command.marks.len());
        assert_eq!(
            queue.finish(command.token, &TAKEN, 0).read.len(),
            command.marks.len()
        );
    }
    assert_eq!(sizes, [500, 500, 200]);
    assert_eq!(queue.waiting().count(), 0);
}

#[test]
fn a_read_made_offline_survives_a_restart_and_goes_out_on_the_next_connection() {
    let mut queue = ReadQueue::default();
    queue.note(many(3));
    assert!(queue.next_commands().is_empty());
    let mut queue = ReadQueue::restore(&queue.save());
    assert!(queue.next_commands().is_empty());
    queue.host_ready("h", "c1", true, true);
    assert_eq!(queue.next_commands()[0].marks, many(3));
    // the connection ends before the answer
    queue.host_gone("h");
    queue.host_ready("h", "c2", true, true);
    assert_eq!(queue.next_commands()[0].marks, many(3));
    assert_eq!(
        ReadQueue::restore("not json").save(),
        ReadQueue::default().save()
    );
}

#[test]
fn an_older_read_never_replaces_a_newer_one() {
    let mut queue = connected(vec![mark("h", None, "a", 9), mark("h", None, "a", 4)]);
    let sent = queue.next_commands().remove(0);
    assert_eq!((sent.is_batch, sent.marks[0].seq), (false, 9));
    // a later tap while the command is on its way
    queue.note(vec![mark("h", None, "a", 12)]);
    queue.finish(sent.token, &TAKEN, 0);
    assert_eq!(queue.waiting().collect::<Vec<_>>(), [("h::a", 12)]);
    assert_eq!(queue.next_commands()[0].marks[0].seq, 12);
}

#[test]
fn a_machine_that_is_away_waits_alone_until_it_is_back() {
    let mut queue = connected(vec![
        mark("h", Some("m"), "a", 1),
        mark("h", Some("m"), "b", 1),
        mark("h", None, "c", 1),
    ]);
    let commands = queue.next_commands();
    assert_eq!(commands.len(), 2, "one for each machine");
    let away = commands.iter().find(|c| c.route.node_id.is_some()).unwrap();
    assert_eq!(
        queue.finish(away.token, &ReadAnswer::NotReached, 1_000),
        ReadOutcome::default()
    );
    let route = route("h", Some("m"));
    assert!(!queue.machine_heard(&route, 30_999));
    assert!(queue.next_commands().is_empty(), "too early");
    assert!(queue.machine_heard(&route, 31_000));
    let again = queue.next_commands().remove(0);
    assert_eq!(again.marks.len(), 2);
    queue.finish(again.token, &ReadAnswer::NotReached, 40_000);
    assert!(queue.machine_back(&route));
    assert!(!queue.machine_back(&route), "it was not away any more");
    assert_eq!(queue.next_commands().len(), 1);
}

#[test]
fn an_older_machine_gets_single_marks_a_few_at_a_time() {
    let mut queue = connected(many(6));
    let batch = queue.next_commands().remove(0);
    queue.finish(batch.token, &ReadAnswer::BatchRefused, 0);
    let singles = queue.next_commands();
    assert_eq!(singles.len(), 4);
    assert!(singles.iter().all(|c| !c.is_batch && c.marks.len() == 1));
    queue.finish(singles[0].token, &TAKEN, 0);
    assert_eq!(queue.next_commands().len(), 1);
}

#[test]
fn a_host_that_forwards_no_reads_is_not_asked_to() {
    let mut queue = ReadQueue::default();
    queue.host_ready("h", "c1", true, false);
    queue.note(vec![mark("h", Some("m"), "a", 1)]);
    assert!(queue.next_commands().is_empty());
    queue.host_ready("h", "c1", true, true);
    assert_eq!(queue.next_commands().len(), 1);
}

#[test]
fn refused_and_missing_threads_leave_the_queue_and_are_named() {
    let mut queue = connected(many(3));
    let sent = queue.next_commands().remove(0);
    let answer = ReadAnswer::Taken {
        missing: vec!["t0001".into()],
    };
    let outcome = queue.finish(sent.token, &answer, 0);
    assert_eq!((outcome.read.len(), outcome.refused.len()), (2, 1));
    assert_eq!(outcome.refused[0].thread_id, "t0001");
    queue.note(many(1));
    let sent = queue.next_commands().remove(0);
    assert_eq!(
        queue
            .finish(sent.token, &ReadAnswer::Refused, 0)
            .refused
            .len(),
        1
    );
    assert_eq!(queue.waiting().count(), 0);
}

#[test]
fn a_full_queue_refuses_new_reads_and_keeps_the_waiting_ones() {
    let mut queue = ReadQueue::default();
    assert_eq!(queue.note(many(MAX_WAITING_READS + 1)).len(), 1);
    assert_eq!(queue.waiting().count(), MAX_WAITING_READS);
    assert_eq!(
        queue.note(vec![mark("h", None, "zero", 0)]),
        ["h::zero"],
        "no guess"
    );
    assert!(queue.note(vec![mark("h", None, "t0000", 9)]).is_empty());
}

#[test]
fn an_unpaired_host_and_threads_marked_unread_leave_the_queue() {
    let mut queue = connected(vec![mark("h", None, "a", 1), mark("h2", None, "b", 1)]);
    queue.forget_host("h");
    assert_eq!(queue.waiting().collect::<Vec<_>>(), [("h2::b", 1)]);
    queue.forget(&["h2::b".into()]);
    assert_eq!(queue.waiting().count(), 0);
}

#[test]
fn answers_of_a_host_are_read_the_same_on_every_phone() {
    use serde_json::json;
    let taken = |missing: &[&str]| ReadAnswer::Taken {
        missing: missing.iter().map(|id| (*id).to_owned()).collect(),
    };
    let one_missing = json!({"markReadMany": {"failed": [{"threadId": "b", "code": "not_found", "reason": "thread_not_found"}]}});
    assert_eq!(ReadAnswer::from_value(true, &one_missing), taken(&["b"]));
    assert_eq!(
        ReadAnswer::from_value(true, &json!({})),
        ReadAnswer::Refused
    );
    assert_eq!(ReadAnswer::from_value(false, &json!(null)), taken(&[]));
    for (is_batch, code, answer) in [
        (true, None, ReadAnswer::NotReached),
        (true, Some("unavailable"), ReadAnswer::NotReached),
        (false, Some("peer_unreachable"), ReadAnswer::NotReached),
        (true, Some("failed_precondition"), ReadAnswer::BatchRefused),
        (false, Some("failed_precondition"), ReadAnswer::Refused),
        (true, Some("permission_denied"), ReadAnswer::Refused),
        (false, Some("not_found"), ReadAnswer::Refused),
    ] {
        assert_eq!(
            ReadAnswer::from_error(is_batch, code),
            answer,
            "{is_batch} {code:?}"
        );
    }
}
