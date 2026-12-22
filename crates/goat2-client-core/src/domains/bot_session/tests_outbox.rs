//! Routine errors and the durable bot outbox.

use serde_json::{Value, json};

use super::*;

fn routine(row: Value) -> Value {
    let mut task = json!({
        "scheduledTaskId": "st-1",
        "title": "Morning",
        "prompt": "Go",
        "schedule": { "type": "interval", "everyMs": 60000 }
    });
    for (key, value) in row.as_object().expect("row") {
        task[key] = value.clone();
    }
    let rows = parse_routines_from_json(
        "env-a",
        &json!({ "scheduledTasks": [task] }).to_string(),
        true,
        true,
    )
    .expect("routines");
    serde_json::to_value(&rows[0]).expect("routine json")
}

#[test]
fn routine_last_error_comes_from_the_host_fields_in_order() {
    let failed_run = json!({
        "firingId": "f-1", "status": "failed", "dispatchStatus": "failed",
        "requestedAt": "2026-12-20T09:00:00Z", "error": "no engine"
    });
    let row = routine(json!({
        "lastRunStatus": "failed", "lastRunError": " disk full ", "lastError": "old",
        "lastRun": failed_run, "recentRuns": [failed_run]
    }));
    assert_eq!(row["lastError"], "disk full");
    assert_eq!(row["lastRun"]["error"], "no engine");
    assert_eq!(row["recentRuns"][0]["error"], "no engine");
    // Shipped clients read the error as the reply text too.
    assert_eq!(row["lastRun"]["replyText"], "no engine");

    assert_eq!(
        routine(json!({ "lastRunError": null, "lastRun": failed_run }))["lastError"],
        "no engine"
    );
    assert_eq!(
        routine(json!({ "lastError": "legacy" }))["lastError"],
        "legacy"
    );

    // A reply is not an error, and a routine without one has no field.
    let fine = routine(json!({
        "lastRun": { "firingId": "f-2", "status": "succeeded", "replyText": "All green." }
    }));
    assert!(fine.get("lastError").is_none());
    assert!(fine["lastRun"].get("error").is_none());
}

const ENV: &str = "env-a";

fn message(key: &str, thread: &str) -> BotOutboxRecord {
    serde_json::from_value(json!({
        "clientKey": key, "text": format!("text {key}"), "createdAt": "2026-12-22T00:00:00Z",
        "attachments": [{ "id": "a1", "type": "image", "name": "x.png", "previewUri": "file:///x" }],
        "bot": { "environmentId": ENV, "threadId": thread },
        "expectedPoolOwner": { "clusterId": "c", "generation": "1", "rosterRevision": "2", "nodeId": "n" }
    }))
    .expect("record")
}

/// Applies an event as the app does: stores the rows, then keeps the next state.
fn step(outbox: &mut BotOutbox, disk: &mut Disk, event: Value) -> Option<String> {
    let event: BotOutboxEvent = serde_json::from_value(event).expect("event");
    let change = outbox.apply(event).expect("apply");
    for (key, row) in change.writes {
        match row {
            Some(row) => disk.insert(key, serde_json::to_string(&row).expect("row")),
            None => disk.remove(&key),
        };
    }
    *outbox = change.next;
    change.send.map(|record| record.client_key)
}

type Disk = std::collections::BTreeMap<String, String>;

fn restart(disk: &Disk) -> BotOutbox {
    let rows = disk
        .values()
        .map(|row| serde_json::from_str(row).expect("stored row"))
        .collect();
    BotOutbox::from_rows(ENV, rows).expect("rows")
}

fn states(outbox: &BotOutbox) -> Vec<(&str, BotOutboxStatus)> {
    outbox
        .entries()
        .iter()
        .map(|entry| (entry.record.client_key.as_str(), entry.state))
        .collect()
}

#[test]
fn a_message_waiting_offline_is_sent_after_a_restart_but_an_attempt_is_not_repeated() {
    use BotOutboxStatus::{Failed, Sending, Waiting};
    let (mut outbox, mut disk) = (BotOutbox::new(ENV), Disk::new());
    for key in ["m1", "m2"] {
        step(
            &mut outbox,
            &mut disk,
            json!({ "kind": "submit", "record": message(key, "t1") }),
        );
    }
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "submit", "record": message("other", "t2") }),
    );

    // Killed while offline: everything still waits, in order, and goes when the bot can take it.
    let mut outbox = restart(&disk);
    assert_eq!(
        states(&outbox),
        [("m1", Waiting), ("m2", Waiting), ("other", Waiting)]
    );
    let begin = json!({ "kind": "begin_next", "threadId": "t1" });
    assert_eq!(
        step(&mut outbox, &mut disk, begin.clone()).as_deref(),
        Some("m1")
    );
    // One at a time per bot. Another bot's queue goes on.
    assert_eq!(step(&mut outbox, &mut disk, begin.clone()), None);
    let other = json!({ "kind": "begin_next", "threadId": "t2" });
    assert_eq!(
        step(&mut outbox, &mut disk, other).as_deref(),
        Some("other")
    );
    assert_eq!(
        states(&outbox),
        [("m1", Sending), ("m2", Waiting), ("other", Sending)]
    );

    // Killed during the attempt: its outcome is unknown, so only Retry sends it again, after m2.
    let mut outbox = restart(&disk);
    assert_eq!(
        states(&outbox),
        [("m1", Failed), ("m2", Waiting), ("other", Failed)]
    );
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "retry", "clientKey": "m1" }),
    );
    assert_eq!(
        states(&restart(&disk)),
        [("m2", Waiting), ("other", Failed), ("m1", Waiting)]
    );
    assert_eq!(step(&mut outbox, &mut disk, begin).as_deref(), Some("m2"));

    // Fields this version does not know survive.
    let kept: Value = serde_json::from_str(&disk["m1"]).expect("row");
    assert_eq!(kept["record"]["expectedPoolOwner"]["nodeId"], "n");
    assert_eq!(kept["record"]["attachments"][0]["previewUri"], "file:///x");
}

#[test]
fn outcomes_settle_each_message_once() {
    use BotOutboxStatus::{Accepted, Failed, Rejected, Sending};
    let (mut outbox, mut disk) = (BotOutbox::new(ENV), Disk::new());
    let begin = json!({ "kind": "begin_next", "threadId": "t1" });
    for key in ["m1", "m2", "m3", "m4"] {
        step(
            &mut outbox,
            &mut disk,
            json!({ "kind": "submit", "record": message(key, "t1") }),
        );
        assert_eq!(
            step(&mut outbox, &mut disk, begin.clone()).as_deref(),
            Some(key)
        );
        // A message on its way cannot be discarded.
        step(
            &mut outbox,
            &mut disk,
            json!({ "kind": "discard", "clientKey": key }),
        );
        assert_eq!(states(&outbox).last(), Some(&(key, Sending)));
        let outcome = match key {
            "m1" => json!({ "kind": "accepted", "clientKey": key, "requestKey": "r1" }),
            "m2" => json!({ "kind": "rejected", "clientKey": key, "reason": " " }),
            "m3" => json!({ "kind": "failed", "clientKey": key, "failure": "connection" }),
            _ => json!({ "kind": "acknowledge", "keys": [key] }),
        };
        step(&mut outbox, &mut disk, outcome);
    }
    assert_eq!(
        states(&outbox),
        [("m1", Accepted), ("m2", Rejected), ("m3", Failed)]
    );
    assert_eq!(
        outbox.entries()[1].record.rejection_reason.as_deref(),
        Some("not_accepted")
    );
    assert_eq!(
        outbox.entries()[2].failure,
        Some(BotOutboxFailure::Connection)
    );
    assert_eq!(disk.keys().collect::<Vec<_>>(), ["m2", "m3"]);

    // The reply after the computer's own row leaves no second bubble, and a repeated submit adds nothing.
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "accepted", "clientKey": "m4", "requestKey": "r4" }),
    );
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "submit", "record": message("m1", "t1") }),
    );
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "submit", "record": message("m4", "t1") }),
    );
    // A rejected message is not retried, and late news about a settled one changes nothing.
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "retry", "clientKey": "m2" }),
    );
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "failed", "clientKey": "m1" }),
    );
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "rejected", "clientKey": "m1" }),
    );
    assert_eq!(
        states(&outbox),
        [("m1", Accepted), ("m2", Rejected), ("m3", Failed)]
    );

    // A late acceptance beats an unknown outcome.
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "accepted", "clientKey": "m3", "requestKey": "r3" }),
    );
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "acknowledge", "keys": ["r1", "r3"] }),
    );
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "discard", "clientKey": "m2" }),
    );
    assert!(outbox.entries().is_empty() && disk.is_empty());
}

#[test]
fn restored_messages_go_first_and_bad_ones_are_refused() {
    use BotOutboxStatus::{Failed, Rejected, Waiting};
    let (mut outbox, mut disk) = (BotOutbox::new(ENV), Disk::new());
    step(
        &mut outbox,
        &mut disk,
        json!({ "kind": "submit", "record": message("new", "t1") }),
    );
    let old = |key: &str, status: &str| {
        let mut record = serde_json::to_value(message(key, "t1")).expect("record");
        record["status"] = json!(status);
        record
    };
    let restore = json!({ "kind": "restore", "records": [
        old("o1", "waiting"), old("o2", "failed"), old("o3", "rejected"), old("new", "waiting"), old("o1", "failed")
    ] });
    step(&mut outbox, &mut disk, restore.clone());
    let want = [
        ("o1", Waiting),
        ("o2", Failed),
        ("o3", Rejected),
        ("new", Waiting),
    ];
    assert_eq!(states(&outbox), want);
    step(&mut outbox, &mut disk, restore);
    assert_eq!(states(&restart(&disk)), want);

    let submit = |change: &dyn Fn(&mut BotOutboxRecord)| {
        let mut record = message("bad", "t1");
        change(&mut record);
        outbox.apply(BotOutboxEvent::Submit {
            record: Box::new(record),
        })
    };
    assert!(submit(&|_| ()).is_ok());
    assert!(submit(&|r| r.bot.environment_id = "env-b".to_owned()).is_err());
    assert!(submit(&|r| r.client_key = " ".to_owned()).is_err());
    assert!(submit(&|r| r.text = "x".repeat(BOT_OUTBOX_MAX_MESSAGE_BYTES)).is_err());
    assert!(
        submit(&|r| {
            r.task_id = Some("task".to_owned());
            r.route_to = Some(BotOutboxRoute {
                bot_id: "b".to_owned(),
                thread_id: "t9".to_owned(),
            });
        })
        .is_err()
    );
}

/// A key-value store that outlives the outbox on top of it and can refuse to work.
#[derive(Debug, Clone, Default)]
struct Shared {
    rows: std::rc::Rc<std::cell::RefCell<Disk>>,
    down: std::rc::Rc<std::cell::Cell<bool>>,
}

impl Shared {
    fn check(&self) -> Result<(), BotOutboxError> {
        if self.down.get() {
            return Err(BotOutboxError::Storage {
                reason: "paused".to_owned(),
            });
        }
        Ok(())
    }
}

impl BotOutboxKv for Shared {
    fn scan(&self, prefix: &str) -> Result<Vec<(String, String)>, BotOutboxError> {
        self.check()?;
        let rows = self.rows.borrow();
        let found = rows.iter().filter(|(key, _)| key.starts_with(prefix));
        Ok(found.map(|(k, v)| (k.clone(), v.clone())).collect())
    }

    fn commit(
        &self,
        writes: &std::collections::BTreeMap<String, Option<String>>,
    ) -> Result<(), BotOutboxError> {
        self.check()?;
        for (key, value) in writes {
            match value {
                Some(value) => self.rows.borrow_mut().insert(key.clone(), value.clone()),
                None => self.rows.borrow_mut().remove(key),
            };
        }
        Ok(())
    }
}

type Outboxes = BotOutboxStore<Shared>;

fn act(outboxes: &mut Outboxes, event: Value) -> Result<BotOutboxView, BotOutboxError> {
    outboxes.apply(ENV, serde_json::from_value(event).expect("event"))
}

fn view_states(view: &BotOutboxView) -> Vec<(&str, BotOutboxStatus)> {
    let entries = view.entries.iter();
    entries
        .map(|entry| (entry.record.client_key.as_str(), entry.state))
        .collect()
}

#[test]
fn a_store_that_refuses_a_write_neither_sends_nor_forgets() {
    use BotOutboxStatus::{Accepted, Failed, Waiting};
    let disk = Shared::default();
    let open = || Outboxes::new(Some(disk.clone()));
    let submit = |key: &str| json!({ "kind": "submit", "record": message(key, "t1") });
    let begin = json!({ "kind": "begin_next", "threadId": "t1" });
    let mut outboxes = open();
    assert!(act(&mut outboxes, submit("m1")).expect("submit").saved);
    act(&mut outboxes, submit("m2")).expect("submit");

    disk.down.set(true);
    // Nothing starts, leaves or arrives while it cannot be stored.
    for event in [
        begin.clone(),
        submit("m3"),
        json!({ "kind": "discard", "clientKey": "m1" }),
    ] {
        assert!(matches!(
            act(&mut outboxes, event),
            Err(BotOutboxError::Storage { .. })
        ));
    }
    // An unread store is not taken for an empty one.
    assert!(act(&mut open(), submit("m9")).is_err());
    disk.down.set(false);
    let view = outboxes.project(ENV).expect("view");
    assert_eq!(view_states(&view), [("m1", Waiting), ("m2", Waiting)]);

    let sent = act(&mut outboxes, begin)
        .expect("begin")
        .send
        .expect("message");
    assert_eq!(sent.client_key, "m1");
    // The computer took it while the store was away. The next event stores that too.
    disk.down.set(true);
    let taken = json!({ "kind": "accepted", "clientKey": "m1", "requestKey": "r1" });
    let view = act(&mut outboxes, taken).expect("accepted");
    assert_eq!(
        (view.saved, view_states(&view)[0]),
        (false, ("m1", Accepted))
    );
    let stored = open();
    disk.down.set(false);
    let mut stored = stored;
    assert_eq!(
        view_states(&stored.project(ENV).expect("view"))[0],
        ("m1", Failed)
    );
    assert!(act(&mut outboxes, submit("m3")).expect("submit").saved);
    let view = open().project(ENV).expect("view");
    assert_eq!(view_states(&view), [("m2", Waiting), ("m3", Waiting)]);
}

#[test]
fn removed_computers_and_unreadable_rows() {
    let disk = Shared::default();
    let mut outboxes = Outboxes::new(Some(disk.clone()));
    let submit = json!({ "kind": "submit", "record": message("m1", "t1") });
    act(&mut outboxes, submit.clone()).expect("submit");
    let near = "[\"env-a2\",\"x\"]".to_owned();
    let broken = "[\"env-a\",\"zz\"]".to_owned();
    disk.rows.borrow_mut().insert(near.clone(), "{}".to_owned());
    disk.rows
        .borrow_mut()
        .insert(broken.clone(), "{}".to_owned());

    // A row this version cannot read is reported and kept.
    let mut reopened = Outboxes::new(Some(disk.clone()));
    let view = act(
        &mut reopened,
        json!({ "kind": "discard", "clientKey": "m1" }),
    )
    .expect("discard");
    assert_eq!((view.unreadable, view.entries.len()), (1, 0));
    assert!(disk.rows.borrow().contains_key(&broken));

    act(&mut outboxes, json!({ "kind": "retry", "clientKey": "m1" })).expect("nothing to retry");
    disk.down.set(true);
    assert!(outboxes.clear(ENV).is_err() && outboxes.reopen(ENV).is_err());
    disk.down.set(false);
    // A send that ends after the computer was removed brings nothing back.
    assert!(matches!(
        act(&mut outboxes, submit.clone()),
        Err(BotOutboxError::Removed { .. })
    ));
    assert!(outboxes.project(ENV).expect("view").entries.is_empty());
    outboxes.reopen(ENV).expect("added again");
    assert_eq!(disk.rows.borrow().keys().collect::<Vec<_>>(), [&near]);
    assert_eq!(act(&mut outboxes, submit).expect("submit").entries.len(), 1);
    assert!(outboxes.project(" ").is_err());

    // Without a store the outbox works and says that nothing is saved.
    let mut memory = Outboxes::new(None);
    let view = act(
        &mut memory,
        json!({ "kind": "submit", "record": message("m1", "t1") }),
    );
    assert!(!view.expect("submit").saved);
    assert_eq!(memory.clear(ENV), Ok(0));
}
