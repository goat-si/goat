use super::*;

const CONN: &str = "slack-1";
const ROOM: &str = "C1";

fn room() -> Key {
    key(CONN, ROOM)
}

#[test]
fn failures_back_off_longer_each_time_up_to_an_hour() {
    let mut names = SlackNames::default();
    let mut now = 0;
    let mut waits = Vec::new();
    for _ in 0..8 {
        let (ticket, _wanted) = names.begin(NameKind::Room, &room(), now).unwrap();
        assert!(
            names.begin(NameKind::Room, &room(), now).is_none(),
            "one at a time"
        );
        assert!(names.finish(NameKind::Room, &room(), ticket, Found::Failed, now));
        let started = now;
        while names.begin(NameKind::Room, &room(), now).is_none() {
            now += FIRST_BACKOFF_MS;
        }
        waits.push((now - started) / FIRST_BACKOFF_MS);
        // The probe above reserved a lookup: end it without a further failure.
        names.lookups.insert(
            (NameKind::Room, room()),
            Lookup::Waiting {
                until_ms: now,
                failures: waits.len() as u32,
            },
        );
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60]);
}

#[test]
fn a_stopped_lookup_is_retried_and_a_late_answer_changes_nothing() {
    let names = Mutex::new(SlackNames::default());
    let begin = |at| {
        names
            .lock()
            .unwrap()
            .begin(NameKind::Room, &room(), at)
            .map(|(ticket, wanted)| Ticket {
                names: &names,
                kind: NameKind::Room,
                key: room(),
                ticket,
                wanted: Some(wanted),
            })
    };
    let now = now_ms();
    drop(begin(now).unwrap());
    assert!(begin(now).is_none());
    let late = begin(now + 2 * FIRST_BACKOFF_MS).unwrap();
    names.lock().unwrap().forget_connection(CONN);
    assert!(!late.finish(Found::Name("gone".into())));
    assert_eq!(names.lock().unwrap().get(NameKind::Room, room(), now), None);
}

#[test]
fn an_unconfirmed_name_is_dropped_after_a_week() {
    let mut names = SlackNames::restored(vec![(CONN.into(), ROOM.into(), "ops".into(), 10)]);
    let get = |names: &SlackNames, at| names.get(NameKind::Room, room(), at);
    assert_eq!(get(&names, FORGET_AFTER_MS).as_deref(), Some("ops"));
    assert_eq!(get(&names, FORGET_AFTER_MS + 10), None);
    assert!(names.begin(NameKind::Room, &room(), 10).is_none());
    assert!(
        names.begin(NameKind::Room, &room(), 9).is_some(),
        "the clock went back"
    );
}

#[test]
fn only_a_named_room_or_person_of_the_question_gives_a_name() {
    let info = |extra: Value| {
        let mut info = json!({"id": ROOM, "name": "ops", "isIm": false, "isMpim": false});
        info.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        Found::room(&info, ROOM)
    };
    assert_eq!(info(json!({})), Found::Name("ops".into()));
    // The name of a group message lists its members.
    let group = json!({"isMpim": true, "name": "mpdm-alice--bob-1"});
    assert_eq!(info(group), Found::Unnamed);
    assert_eq!(info(json!({"isIm": true})), Found::Unnamed);
    assert_eq!(info(json!({"name": " "})), Found::Unnamed);
    assert_eq!(info(json!({"id": "C2"})), Found::Failed);
    let users = json!({"users": [{"id": "U2", "name": "bob"}, {"id": "U1", "name": "alice"}]});
    assert_eq!(Found::sender(&users, "U1"), Found::Name("alice".into()));
    assert_eq!(Found::sender(&users, "U3"), Found::Unnamed);
}

/// Counts requests and never answers one.
#[derive(Default)]
struct Silent {
    asked: std::sync::atomic::AtomicUsize,
    running: Arc<()>,
}

#[async_trait::async_trait]
impl SlackToolIo for Silent {
    async fn request(&self, _: &str, _: Value, _: Duration) -> Result<Value, SlackTransportError> {
        let _running = self.running.clone();
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::future::pending().await
    }
}

#[tokio::test]
async fn turning_the_member_lookup_off_stops_a_running_request() {
    let names = Mutex::new(SlackNames::default());
    let sender = key(CONN, "U1");
    let begin = || {
        let begun = names
            .lock()
            .unwrap()
            .begin(NameKind::Sender, &sender, now_ms());
        begun.map(|(ticket, wanted)| Ticket {
            names: &names,
            kind: NameKind::Sender,
            key: sender.clone(),
            ticket,
            wanted: Some(wanted),
        })
    };
    let set = |on| names.lock().unwrap().set_member_lookup(CONN, on);
    let io = Arc::new(Silent::default());
    let asked = || io.asked.load(std::sync::atomic::Ordering::SeqCst);
    let in_time = Duration::from_secs(5);
    assert!(begin().is_none(), "off until turned on");

    // Turned off before the request was made: it is never made.
    set(true);
    let mut ticket = begin().unwrap();
    set(false);
    let answer = ticket.ask(io.clone(), "slack/user_lookup", json!({})).await;
    assert!(answer.is_none() && asked() == 0);
    assert!(!ticket.finish(Found::Name("Alice".into())));

    // Turned off while Slack is slow, or its task is stopped: the request ends.
    for stop_task in [false, true] {
        set(true);
        names.lock().unwrap().lookups.clear();
        let before = asked();
        let mut ticket = begin().unwrap();
        let mut request = Box::pin(ticket.ask(io.clone(), "slack/user_lookup", json!({})));
        let started = async {
            while asked() == before {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            _ = &mut request => panic!("Slack never answers"),
            () = started => {}
        }
        if stop_task {
            drop(request);
            drop(ticket);
        } else {
            set(false);
            assert!(
                tokio::time::timeout(in_time, request)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let ended = async {
            while Arc::strong_count(&io.running) > 1 {
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(in_time, ended)
            .await
            .expect("the request went on");
    }
}

#[test]
fn one_connection_runs_only_a_few_lookups_at_once() {
    let mut names = SlackNames::default();
    let mut begun = Vec::new();
    for n in 0..10 {
        begun.extend(names.begin(NameKind::Room, &key(CONN, &format!("C{n}")), 0));
    }
    assert_eq!(begun.len(), RUNNING_PER_CONNECTION);
    assert!(
        names
            .begin(NameKind::Room, &key("slack-2", "C1"), 0)
            .is_some()
    );
    let first = key(CONN, "C0");
    assert!(names.finish(
        NameKind::Room,
        &first,
        begun[0].0,
        Found::Name("ops".into()),
        0
    ));
    assert!(names.begin(NameKind::Room, &key(CONN, "C9"), 0).is_some());
}

#[test]
fn saved_room_names_stay_bounded_and_need_a_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    let store = SlackConfigStore::open(&path).unwrap();
    store.keep_room_name(CONN, "C0", "gone", 1, 2).unwrap();
    assert!(store.room_names(0, 10).unwrap().is_empty());
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO slack_connections (connection_id, enabled, auth_mode,
                unlinked_runtime_mode_ceiling, channel_scope, allowed_channel_ids_json,
                bot_bindings_json) VALUES (?1, 1, '', '', '', '', '')",
            [CONN],
        )
        .unwrap();
    for (at, room) in [(1, "C1"), (2, "C2"), (3, "C3"), (4, "C1")] {
        store.keep_room_name(CONN, room, "ops", at, 2).unwrap();
    }
    let kept: Vec<_> = store.room_names(0, 10).unwrap();
    let rooms: Vec<_> = kept
        .iter()
        .map(|(_, room, _, at)| (room.as_str(), *at))
        .collect();
    assert_eq!(rooms, [("C1", 4), ("C3", 3)]);
}
