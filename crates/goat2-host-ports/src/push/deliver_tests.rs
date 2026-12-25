use super::*;

const OK: Sent = Sent {
    ok: true,
    everywhere: true,
    again: false,
};
const PART: Sent = Sent {
    ok: true,
    everywhere: false,
    again: true,
};
const FAILED: Sent = Sent {
    ok: false,
    everywhere: false,
    again: true,
};
const REFUSED: Sent = Sent {
    ok: false,
    everywhere: false,
    again: false,
};
const UNIT: Duration = Duration::from_secs(1);

fn alert(kind: PushKind, thread: &str, request: Option<&str>, seq: u64) -> DoorbellEvent {
    let mut ev = DoorbellEvent::new(kind, ThreadId::new(thread), None);
    ev.request_id = request.map(str::to_owned);
    ev.seq = seq;
    ev
}
fn ask(thread: &str, request: &str, seq: u64) -> DoorbellEvent {
    alert(PushKind::NeedsYou, thread, Some(request), seq)
}
fn reply(thread: &str, seq: u64) -> DoorbellEvent {
    alert(PushKind::BotReply, thread, None, seq)
}

struct Fx {
    outbox: Outbox,
    now: Instant,
}
impl Fx {
    fn new() -> Self {
        Self {
            outbox: Outbox::default(),
            now: Instant::now(),
        }
    }
    fn later(&mut self, secs: u64) -> &mut Self {
        self.now += Duration::from_secs(secs);
        self
    }
    fn ring(&mut self, ev: DoorbellEvent) {
        self.outbox.alert(ev, self.now);
    }
    /// Sends what is due now and returns "kind thread request seq".
    fn send(&mut self, sent: Sent) -> Option<String> {
        self.send_merging(sent, false)
    }
    fn send_merging(&mut self, sent: Sent, merges: bool) -> Option<String> {
        let job = self.outbox.take(self.now)?;
        let ev = &job.ev;
        let said = format!(
            "{} {} {} {}",
            ev.kind.as_str(),
            ev.thread_id.as_str(),
            ev.request_id.as_deref().unwrap_or("-"),
            ev.seq
        );
        self.outbox.finish(job, sent, merges, UNIT, self.now);
        Some(said)
    }
    fn read(&mut self, thread: &str, seq: u64) -> usize {
        self.outbox.cancel_read(thread, (seq, self.now))
    }
}

#[test]
fn an_unfinished_alert_goes_out_again_five_times() {
    let mut fx = Fx::new();
    fx.ring(ask("t", "r", 1));
    assert!(fx.send(FAILED).is_some());
    for wait in [5, 15, 45, 120, 300] {
        assert_eq!(fx.later(wait - 1).send(FAILED), None, "{wait}");
        assert!(fx.later(1).send(FAILED).is_some(), "{wait}");
    }
    assert_eq!(fx.later(3600).send(OK), None);
    assert!(fx.outbox.slots.is_empty());
    // One the relay refused is not tried again.
    fx.ring(ask("t", "r", 1));
    fx.send(REFUSED);
    assert_eq!(fx.later(3600).send(OK), None);
}

#[test]
fn a_waiting_retry_never_delays_another_alert_and_a_newer_one_replaces_it() {
    let mut fx = Fx::new();
    fx.ring(reply("a", 1));
    fx.send(FAILED);
    fx.ring(reply("b", 2));
    assert_eq!(fx.send(OK).as_deref(), Some("bot_reply b - 2"));
    fx.ring(reply("a", 3));
    assert_eq!(fx.send(OK).as_deref(), Some("bot_reply a - 3"));
    assert_eq!(fx.later(3600).send(OK), None, "the older one is gone");
}

#[test]
fn a_read_or_an_answer_ends_the_retry() {
    let mut fx = Fx::new();
    fx.ring(reply("t", 4));
    fx.ring(ask("t", "r", 5));
    fx.send(FAILED);
    fx.send(FAILED);
    assert_eq!(
        fx.read("t", 3),
        0,
        "it was read only up to before the reply"
    );
    assert_eq!(fx.read("t", 9), 1);
    assert_eq!(fx.outbox.cancel_request("t", "r"), 1);
    assert_eq!(fx.later(3600).send(OK), None);
}

#[test]
fn a_clear_follows_only_what_reached_a_phone_and_is_tried_again() {
    let mut fx = Fx::new();
    fx.outbox.clear_thread("t", fx.now);
    assert_eq!(fx.send(OK), None);
    fx.ring(reply("t", 1));
    fx.send(PART);
    fx.read("t", 1);
    fx.outbox.clear_thread("t", fx.now);
    assert_eq!(fx.send(FAILED).as_deref(), Some("dismiss t - 0"));
    assert_eq!(fx.later(4).send(OK), None);
    assert_eq!(fx.later(1).send(OK).as_deref(), Some("dismiss t - 0"));
    fx.outbox.clear_thread("t", fx.now);
    assert_eq!(fx.later(3600).send(OK), None, "once");
}

#[test]
fn a_clear_wanted_during_the_send_goes_after_it() {
    for sent in [OK, FAILED] {
        let mut fx = Fx::new();
        fx.ring(reply("t", 1));
        let job = fx.outbox.take(fx.now).unwrap();
        fx.read("t", 1);
        assert!(fx.outbox.is_cancelled());
        fx.outbox.clear_thread("t", fx.now);
        fx.outbox.finish(job, sent, false, UNIT, fx.now);
        let clear = sent.ok.then(|| "dismiss t - 0".to_owned());
        assert_eq!(fx.later(3600).send(OK), clear);
        assert_eq!(fx.later(3600).send(OK), None);
    }
}

#[test]
fn a_new_ask_is_not_swept_away_by_a_waiting_clear_of_its_thread() {
    let mut fx = Fx::new();
    fx.ring(reply("t", 1));
    fx.ring(ask("t", "old", 2));
    fx.send(OK);
    fx.send(OK);
    fx.outbox.cancel_request("t", "old");
    fx.read("t", 2);
    fx.outbox.clear_thread("t", fx.now);
    fx.send(FAILED);
    fx.ring(ask("t", "new", 3));
    let mut sent = vec![fx.send(OK).unwrap(), fx.send(OK).unwrap()];
    sent.sort();
    assert_eq!(sent, ["dismiss t old 0", "needs_you t new 3"]);
    assert_eq!(fx.later(3600).send(OK), None);
    // The reply was read: the last answer clears the whole thread.
    assert!(!fx.outbox.has_unread_talk("t"));
    fx.outbox.clear_thread("t", fx.now);
    assert_eq!(fx.send(OK).as_deref(), Some("dismiss t - 0"));
}

#[test]
fn a_failed_clear_of_a_thread_makes_way_for_an_alert_that_came_meanwhile() {
    let mut fx = Fx::new();
    fx.ring(ask("t", "old", 1));
    fx.send(OK);
    fx.outbox.clear_thread("t", fx.now);
    let job = fx.outbox.take(fx.now).unwrap();
    fx.ring(reply("t", 2));
    fx.outbox.finish(job, FAILED, false, UNIT, fx.now);
    let mut sent = vec![fx.send(OK).unwrap(), fx.send(OK).unwrap()];
    sent.sort();
    assert_eq!(sent, ["bot_reply t - 2", "dismiss t old 0"]);
    assert_eq!(fx.later(3600).send(OK), None);
}

#[test]
fn replies_merge_within_their_own_conversation() {
    let mut fx = Fx::new();
    fx.ring(reply("a", 1));
    fx.send_merging(OK, true);
    fx.ring(reply("a", 2));
    fx.ring(reply("b", 3));
    fx.ring(reply("a", 4));
    assert_eq!(
        fx.send_merging(OK, true).as_deref(),
        Some("bot_reply b - 3")
    );
    assert_eq!(fx.send(OK), None);
    assert_eq!(fx.later(3).send(OK).as_deref(), Some("bot_reply a - 4"));
    assert_eq!(fx.later(3600).send(OK), None);
}

#[test]
fn an_unread_reply_is_known_until_it_is_read() {
    let mut fx = Fx::new();
    assert!(!fx.outbox.has_unread_talk("t"));
    fx.ring(reply("t", 5));
    assert!(fx.outbox.has_unread_talk("t"));
    fx.send(OK);
    fx.read("t", 4);
    assert!(fx.outbox.has_unread_talk("t"));
    fx.read("t", 5);
    assert!(!fx.outbox.has_unread_talk("t"));
}

#[test]
fn the_table_stays_bounded_and_drops_what_waits_last() {
    let mut fx = Fx::new();
    fx.ring(ask("waiting", "r", 1));
    for i in 0..MAX_SLOTS + 50 {
        fx.later(1).ring(reply(&format!("t{i}"), 1));
        let job = fx
            .outbox
            .slots
            .get_mut(&Key::Talk(format!("t{i}")))
            .unwrap();
        (job.next, job.reached) = (None, true);
    }
    assert!(fx.outbox.slots.len() <= MAX_SLOTS);
    assert_eq!(fx.send(OK).as_deref(), Some("needs_you waiting r 1"));
}
