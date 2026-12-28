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
        let ticket = names.begin(NameKind::Room, &room(), now).unwrap();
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
            .map(|ticket| Ticket {
                names: &names,
                kind: NameKind::Room,
                key: room(),
                ticket,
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
