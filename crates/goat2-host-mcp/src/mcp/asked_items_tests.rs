//! [AskedItems] answers as a read of the whole log does, and reads only the last line again.

use super::*;
use goat2_contracts::{ItemCompleted, RequestKind};
use std::cell::Cell;

fn item(id: &str, text: &str) -> TurnItem {
    serde_json::from_value(serde_json::json!({
        "type": "assistant_message", "messageId": id, "id": id, "threadId": "thr", "runId": null, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 0, "status": "completed",
        "title": null, "startedAt": null, "completedAt": null, "updatedAt": "2026-12-28T00:00:00Z",
        "text": text, "streaming": false
    }))
    .unwrap()
}

fn done(run: &str, id: &str, text: &str) -> LogEvent {
    LogEvent::ItemCompleted(Box::new(ItemCompleted::new(
        run.into(),
        item(id, text),
        None,
    )))
}

fn request(id: &str, run: Option<&str>, item: Option<&str>) -> RequestOpened {
    let mut request = RequestOpened::new(
        id.into(),
        run.map(Into::into),
        RequestKind::Question,
        String::new(),
    );
    request.item_id = item.map(Into::into);
    request.opened_at = None;
    request
}

struct Log {
    asked: AskedItems,
    card: ThreadCard,
    lines: Vec<LogLine>,
    reads: Cell<usize>,
}

impl Log {
    fn new() -> Self {
        let card = serde_json::from_value(serde_json::json!({
            "id": "thr", "kind": "user", "title": "Asks", "projectId": null, "botId": null, "parent": null,
            "engine": {
                "providerInstanceId": "codex", "modelSelection": { "instanceId": "codex", "model": "m" },
                "runtimeMode": "full-access", "cwd": "/tmp"
            },
            "status": "idle", "needsYou": null, "latestAnswerExcerpt": "", "followUpMode": "steer", "engineRef": null,
            "archivedAt": null, "updatedAt": "2026-12-28T00:00:00Z", "children": { "running": 0, "total": 0 },
            "epoch": "e", "appliedSeq": 0, "cardSeq": 1
        }))
        .unwrap();
        Self {
            asked: AskedItems::default(),
            card,
            lines: Vec::new(),
            reads: Cell::new(0),
        }
    }

    fn add(&mut self, event: LogEvent) {
        let seq = self.lines.len() as u64 + 1;
        self.lines.push(LogLine::new(
            seq,
            format!("2026-12-28T00:00:{seq:02}Z"),
            event,
        ));
        self.card.applied_seq = seq;
    }

    /// The requests after a fill, checked against the whole log, and the lines the fill read.
    fn fill(&self, open: &[RequestOpened]) -> (Vec<RequestOpened>, usize) {
        let mut filled = open.to_vec();
        self.reads.set(0);
        let read = |after: u64| {
            let lines = self.lines[after as usize..].to_vec();
            self.reads.set(lines.len());
            Ok::<_, ()>(lines)
        };
        self.asked.fill(&self.card, &mut filled, read).unwrap();
        for (got, asked) in filled.iter().zip(open) {
            let whole = request_item(&self.lines, asked).map(|done| &done.item);
            assert_eq!(got.item.as_deref(), asked.item.as_deref().or(whole));
            let opening = |l: &&LogLine| matches!(&l.event, LogEvent::RequestOpened(o) if o.request_id == asked.request_id);
            let at = self.lines.iter().find(opening).map(|l| l.at.clone());
            assert_eq!(got.opened_at, asked.opened_at.clone().or(at));
        }
        (filled, self.reads.get())
    }
}

#[test]
fn new_lines_are_read_once_and_the_answer_is_that_of_the_whole_log() {
    let mut log = Log::new();
    let in_run = request("in-run", Some("r1"), Some("x"));
    let no_run = request("no-run", None, Some("x"));
    let signin = request("signin", Some("r1"), Some("signin:1"));
    let events = [
        done("r0", "x", "another run"),
        done("r1", "x", "first"),
        LogEvent::RequestOpened(in_run.clone()),
        done("r2", "x", "for the thread"),
        LogEvent::RequestOpened(no_run.clone()),
        done("r1", "x", "again"),
        LogEvent::RequestOpened(signin.clone()),
        LogEvent::RequestOpened(no_run.clone()),
        done("r1", "y", "unrelated"),
    ];
    // Every request is asked about from before its first line on, after each new line.
    for event in events {
        log.add(event);
        let (_, read) = log.fill(&[in_run.clone(), no_run.clone(), signin.clone()]);
        assert_eq!(read, 1);
    }
    assert_eq!(log.fill(&[in_run, no_run, signin]).1, 1);
}

#[test]
fn a_request_seen_later_is_searched_from_the_start() {
    let mut log = Log::new();
    let (first, second) = (
        request("a", Some("r"), Some("x")),
        request("b", Some("r"), Some("y")),
    );
    log.add(done("r", "x", "one"));
    log.add(done("r", "y", "two"));
    log.add(LogEvent::RequestOpened(first.clone()));
    log.add(LogEvent::RequestOpened(second.clone()));
    // The fold was read before the second request opened, the log after it.
    assert_eq!(log.fill(std::slice::from_ref(&first)).1, 4);
    assert_eq!(log.fill(&[first.clone(), second.clone()]).1, 4);
    assert_eq!(log.fill(&[first, second]).1, 1);
}

#[test]
fn a_log_that_fails_later_is_reported_though_nothing_is_new() {
    let mut log = Log::new();
    let open = request("a", Some("r"), Some("x"));
    log.add(done("r", "x", "one"));
    log.fill(std::slice::from_ref(&open));
    let failed = log.asked.fill(&log.card, &mut [open], |after| {
        assert_eq!(after, 0, "the last line");
        Err("replaced")
    });
    assert_eq!(failed, Err("replaced"));
}

#[test]
fn a_new_epoch_and_a_failed_read_start_over() {
    let mut log = Log::new();
    let open = request("a", Some("r"), Some("x"));
    log.add(done("r", "x", "one"));
    let failed = log
        .asked
        .fill(&log.card, &mut [open.clone()], |_| Err("no"));
    assert_eq!(failed, Err("no"));
    assert_eq!(log.fill(std::slice::from_ref(&open)).1, 1);
    // A purge rewrote the log: same thread, other lines.
    log.card.epoch = Epoch::from("e2");
    log.lines.clear();
    log.add(done("r", "x", "rewritten"));
    assert_eq!(log.fill(std::slice::from_ref(&open)).1, 1);
    log.asked.keep(&[]);
    assert_eq!(log.fill(&[open]).1, 1);
}

#[test]
fn a_request_that_carries_all_it_needs_reads_nothing() {
    let mut log = Log::new();
    log.add(done("r", "x", "one"));
    let mut open = request("a", Some("r"), None);
    open.opened_at = Some("2026-12-28T00:00:00Z".into());
    assert_eq!(log.fill(&[open]).1, 0);
    assert!(log.asked.lock().is_empty());
}
