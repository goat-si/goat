//! The same calls and the same answers for a personal bot and a one-click connection, and the rule that progress never
//! touches a reply an answer took.

use tokio::sync::mpsc;

use super::super::Ledger;
use super::super::discord_fake::{APP, FakeDiscord, Refusal, TOKEN};
use super::*;
use crate::bridge_client::{BridgeClientConfig, BridgeHttpClient};
use crate::discord::{
    DiscordChannelManager, DiscordCompleteOAuthRequest, DiscordConfigureByobRequest,
    DiscordRestClient, InMemoryDiscordLeaseBackend,
};
use crate::telegram::{StartTelegramTurnRequest, TelegramTurnTracker};

const ENDED: &str = "Live updates have ended. Open GOAT to see the conversation.";

struct Bed {
    fake: Arc<FakeDiscord>,
    calls: mpsc::UnboundedReceiver<String>,
    hop: DiscordHop,
    lease: Arc<AtomicBool>,
    live: Arc<LiveProgress>,
    dir: tempfile::TempDir,
}

impl Bed {
    async fn new(one_click: bool) -> Self {
        let (fake, mut calls) = FakeDiscord::new();
        let url = FakeDiscord::serve(fake.router()).await;
        let dir = tempfile::tempdir().unwrap();
        let api = DiscordRestClient::with_base_url(url.clone()).unwrap();
        let leases = Arc::new(InMemoryDiscordLeaseBackend::new());
        let secrets = dir.path().join("secrets");
        let manager =
            DiscordChannelManager::open_at(dir.path(), secrets, Arc::new(api), leases).unwrap();
        if one_click {
            let request = DiscordCompleteOAuthRequest {
                connection_id: "dc".into(),
                guild_id: "G1".into(),
                ..Default::default()
            };
            manager.complete_oauth_managed(request).unwrap();
        } else {
            let request = DiscordConfigureByobRequest {
                connection_id: "dc".into(),
                enabled: true,
                bot_token: Some("bot-CANARY".into()),
                ..Default::default()
            };
            manager.configure_byob(request).await.unwrap();
        }
        while calls.try_recv().is_ok() {}
        let lease = Arc::new(AtomicBool::new(true));
        let held = lease.clone();
        let bridge = BridgeClientConfig::from_base_url(&url).unwrap();
        let hop = DiscordHop {
            discord: Arc::new(manager),
            bridge: BridgeHttpClient::new(bridge).unwrap(),
            credentials: Arc::new(|| Some(("jwt".into(), "node".into()))),
            lease: Arc::new(move |_| held.load(Ordering::SeqCst)),
        };
        let live = Arc::new(LiveProgress::with(Ledger::open(dir.path()), true));
        Self {
            fake,
            calls,
            hop,
            lease,
            live,
            dir,
        }
    }

    fn target(&self, direct: bool, reply: Option<CommandReply>) -> DiscordTarget {
        let turns = Arc::new(TelegramTurnTracker::default());
        let request = StartTelegramTurnRequest {
            connection_id: "dc".into(),
            chat_id: "C1".into(),
            message_thread_id: None,
            initiator_user_id: "u-1".into(),
            thread_id: goat2_contracts::ThreadId::new("thr_1"),
        };
        turns.register(1, request);
        DiscordTarget {
            hop: self.hop.clone(),
            connection: "dc".into(),
            place: Place {
                direct,
                channel: "C1".into(),
            },
            reply,
            stop: Some(StopButton {
                turns,
                turn: 1,
                token: "tok".into(),
            }),
            lang: Lang::En,
            active: AtomicBool::new(true),
            find_reply: None,
        }
    }

    /// The calls since the last look.
    fn seen(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.calls.try_recv().ok()).collect()
    }

    /// A row of the message in the reply, as the driver writes it after a post.
    fn row(&self, message: &str) -> Posted {
        let row = Posted {
            platform: PLATFORM,
            connection: "dc".into(),
            channel: "C1".into(),
            message: message.into(),
        };
        self.live.remember(&row);
        row
    }

    fn recorded(&self) -> usize {
        self.live.ledger.of(PLATFORM, "dc", now_ms()).len()
    }
}

fn reply(minutes: u64) -> CommandReply {
    CommandReply {
        application: APP.into(),
        token: Zeroizing::new(TOKEN.into()),
        scope: "G1".into(),
        expires_at_ms: now_ms() + minutes * 60_000,
        original: Arc::default(),
    }
}

fn edit(text: &str) -> LiveChange {
    LiveChange::Edit(text.into())
}

fn close(text: &str) -> LiveChange {
    LiveChange::Close(text.into())
}

#[tokio::test]
async fn both_modes_show_the_same() {
    for one_click in [false, true] {
        let mut bed = Bed::new(one_click).await;
        for command in [None, Some(reply(14))] {
            let slash = command.is_some();
            let target = bed.target(false, command);
            assert_eq!(target.send_typing().await, Outcome::Done(()));
            let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
                panic!("not posted, one_click: {one_click}");
            };
            let text = "Reading files… (1/2)\n▸ *a* <@1> [x](y) `z`";
            assert_eq!(
                target.edit_or_delete(&handle, edit(text)).await,
                Outcome::Done(())
            );
            target.set_active(false);
            assert_eq!(
                target.edit_or_delete(&handle, LiveChange::Delete).await,
                Outcome::Done(())
            );
            let plain = "Reading files… (1/2)\n▸ \\*a\\* \\<@1> \\[x\\](y) \\`z\\` [Stop]";
            let expected = if slash {
                [
                    "reply: Working… [Stop]".into(),
                    format!("reply: {plain}"),
                    "delete reply".into(),
                ]
            } else {
                [
                    "post C1: Working… [Stop]".into(),
                    format!("edit 500: {plain}"),
                    "delete 500".into(),
                ]
            };
            let seen = bed.seen();
            assert_eq!(seen[0], "typing C1");
            assert_eq!(seen[1..], expected);

            let target = bed.target(false, slash.then(|| reply(14)));
            let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
                panic!("not posted, one_click: {one_click}");
            };
            assert_eq!(
                target.edit_or_delete(&handle, close("Stopped.")).await,
                Outcome::Done(())
            );
            let closed = if slash {
                "reply: Stopped."
            } else {
                "edit 500: Stopped."
            };
            assert_eq!(bed.seen()[1..], [closed]);
        }
        assert_eq!(
            bed.fake.stop_id.lock().unwrap().as_deref(),
            Some("goat:stop:tok")
        );
    }
}

/// The bridge deployed today refuses both deletes, each with its own code.
#[tokio::test]
async fn a_bridge_that_cannot_delete_gets_an_edit() {
    let mut bed = Bed::new(true).await;
    bed.fake.bridge_deletes.store(false, Ordering::SeqCst);
    for (command, unknown, edited) in [
        (None, "unknown unsupported_action", "edit 500"),
        (Some(reply(14)), "unknown missing_target", "reply"),
    ] {
        let original = command.as_ref().map(|c| c.original.clone());
        let target = bed.target(false, command);
        let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
            panic!("not posted");
        };
        target.set_active(false);
        bed.seen();
        assert_eq!(
            target.edit_or_delete(&handle, LiveChange::Delete).await,
            Outcome::Done(())
        );
        assert_eq!(
            bed.seen(),
            [unknown.to_owned(), format!("{edited}: {ENDED}")]
        );
        assert!(original.is_none_or(|original| original.spent()));
    }
}

#[tokio::test]
async fn both_modes_read_discords_refusals_alike() {
    let retry = || Outcome::RetryAfter(RETRY);
    let wait = || Outcome::RetryAfter(Duration::from_secs(7));
    let cases: [(Refusal, Outcome, Outcome<LiveHandle>); 6] = [
        ((401, 0, None), Outcome::AuthRejected, Outcome::AuthRejected),
        ((403, 50013, None), Outcome::Refused, Outcome::Refused),
        ((404, 10008, None), Outcome::Gone, Outcome::Gone),
        (
            (400, 40003, Some(7)),
            wait(),
            Outcome::RetryAfter(Duration::from_secs(7)),
        ),
        ((502, 0, None), retry(), Outcome::Ambiguous),
        ((500, 0, None), retry(), Outcome::Ambiguous),
    ];
    for one_click in [false, true] {
        let bed = Bed::new(one_click).await;
        let target = bed.target(false, None);
        for (refusal, edited, posted) in cases.clone() {
            bed.fake.refuse(refusal);
            let handle = LiveHandle("500".into());
            assert_eq!(
                target.edit_or_delete(&handle, edit("a")).await,
                edited,
                "{refusal:?}"
            );
            bed.fake.refuse(refusal);
            assert_eq!(target.post_or_stream("a").await, posted, "{refusal:?}");
        }
        // Last: the personal bot's limiter remembers it.
        bed.fake.refuse((429, 0, Some(7)));
        assert_eq!(target.send_typing().await, wait());
    }
}

/// A known limit holds progress back without a call, so answers go first.
#[tokio::test]
async fn progress_does_not_wait_in_the_shared_limiter() {
    let mut bed = Bed::new(false).await;
    let target = bed.target(false, None);
    bed.fake.refuse((429, 0, Some(60)));
    assert!(matches!(target.send_typing().await, Outcome::RetryAfter(_)));
    bed.seen();
    assert!(matches!(target.send_typing().await, Outcome::RetryAfter(left) if left > RETRY));
    assert!(bed.seen().is_empty());
}

#[tokio::test]
async fn the_way_there_failing_is_not_held_against_the_bot() {
    let bed = Bed::new(true).await;
    let mut unreachable = bed.target(false, None);
    let nowhere = BridgeClientConfig::from_base_url("http://127.0.0.1:1").unwrap();
    unreachable.hop.bridge = BridgeHttpClient::new(nowhere).unwrap();
    assert_eq!(
        unreachable.post_or_stream("Working…").await,
        Outcome::HopUnavailable,
        "nothing was sent, so it is safe to post again"
    );
    bed.fake.bridge_refuses.store(true, Ordering::SeqCst);
    assert_eq!(
        bed.target(false, None).send_typing().await,
        Outcome::HopUnavailable
    );
    for one_click in [false, true] {
        let mut bed = Bed::new(one_click).await;
        bed.lease.store(false, Ordering::SeqCst);
        assert_eq!(
            bed.target(false, None).send_typing().await,
            Outcome::HopUnavailable
        );
        assert!(bed.seen().is_empty(), "no call without the lease");
    }
}

/// The write in flight finishes first, then the answer has the reply for itself.
#[tokio::test]
async fn progress_never_touches_a_reply_an_answer_took() {
    for one_click in [false, true] {
        let mut bed = Bed::new(one_click).await;
        let command = reply(14);
        let original = command.original.clone();
        let target = Arc::new(bed.target(false, Some(command)));
        let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
            panic!("not posted");
        };
        bed.row("700");
        bed.seen();

        let release = bed.fake.hold_next();
        let (slow, held) = (target.clone(), handle.clone());
        let write = tokio::spawn(async move { slow.edit_or_delete(&held, edit("late")).await });
        assert_eq!(bed.calls.recv().await.unwrap(), "reply: late [Stop]");
        let mut answer = Box::pin(original.clone().hold(bed.live.clone()));
        assert!(
            futures_util::poll!(&mut answer).is_pending(),
            "waits for the write"
        );
        release.send(()).unwrap();
        let mut claim = answer.await;
        assert_eq!(write.await.unwrap(), Outcome::Done(()));
        assert_eq!(claim.begin(), AnswerIn::Reply);
        assert_eq!(
            bed.recorded(),
            0,
            "a clean-up after a crash must not find it"
        );
        drop(claim);
        assert!(!target.shows_progress(&handle), "a late record goes again");

        assert_eq!(
            target.edit_or_delete(&handle, edit("later")).await,
            Outcome::Gone
        );
        assert_eq!(target.post_or_stream("again").await, Outcome::Refused);
        assert_eq!(
            target.edit_or_delete(&handle, LiveChange::Delete).await,
            Outcome::Done(())
        );
        assert!(bed.seen().is_empty());
        assert_eq!(
            target.edit_or_delete(&handle, close("Lost?")).await,
            Outcome::Done(())
        );
        assert_eq!(bed.seen(), ["follow-up: Lost?"]);
        let mut next = original.hold(bed.live.clone()).await;
        assert_eq!(next.begin(), AnswerIn::FollowUp, "a later part");
    }
}

/// The sender of an answer can be cancelled after Discord took it: only a clear refusal gives the reply back.
#[tokio::test]
async fn a_cancelled_answer_keeps_the_reply_and_a_refused_one_returns_it() {
    let mut bed = Bed::new(false).await;
    let command = reply(14);
    let original = command.original.clone();
    let target = bed.target(false, Some(command));
    let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
        panic!("not posted");
    };
    bed.row("700");
    let mut claim = original.clone().hold(bed.live.clone()).await;
    assert_eq!(claim.begin(), AnswerIn::Reply);
    claim.refused();
    drop(claim);
    assert_eq!(bed.recorded(), 1);
    assert_eq!(
        target.edit_or_delete(&handle, edit("on")).await,
        Outcome::Done(())
    );

    let mut claim = original.clone().hold(bed.live.clone()).await;
    assert_eq!(claim.begin(), AnswerIn::Reply);
    drop(claim);
    bed.seen();
    assert_eq!(bed.recorded(), 0);
    assert_eq!(
        target.edit_or_delete(&handle, LiveChange::Delete).await,
        Outcome::Done(())
    );
    assert!(bed.seen().is_empty());
}

/// A lost write may land after a later one that succeeded, so an answer never shares its message.
#[tokio::test]
async fn an_unknown_write_sends_the_answer_elsewhere() {
    let bed = Bed::new(true).await;
    let command = reply(14);
    let original = command.original.clone();
    let target = bed.target(false, Some(command));
    bed.fake.refuse((502, 0, None));
    assert_eq!(
        target.post_or_stream("Working…").await,
        Outcome::RetryAfter(RETRY)
    );
    assert!(matches!(
        target.post_or_stream("Working…").await,
        Outcome::Done(_)
    ));
    let mut claim = original.hold(bed.live.clone()).await;
    assert!(!claim.needs_clearing(), "it shows progress");
    assert_eq!(claim.begin(), AnswerIn::FollowUp);
    drop(claim);
    target.set_active(false);
    let handle = LiveHandle("700".into());
    assert_eq!(
        target.edit_or_delete(&handle, LiveChange::Delete).await,
        Outcome::Done(())
    );

    // Nothing shows yet: Discord would put the first follow-up into the same message.
    let command = reply(14);
    let original = command.original.clone();
    let target = bed.target(false, Some(command));
    bed.fake.refuse((502, 0, None));
    assert_eq!(
        target.post_or_stream("Working…").await,
        Outcome::RetryAfter(RETRY)
    );
    let mut claim = original.hold(bed.live.clone()).await;
    assert!(claim.needs_clearing());
    assert_eq!(claim.begin(), AnswerIn::FollowUp);
    assert!(!claim.needs_clearing(), "once is enough");
}

/// A newer message took over while the run goes on: the answer still finds its reply.
#[tokio::test]
async fn a_reply_that_waits_for_its_answer_is_not_deleted() {
    for one_click in [false, true] {
        let mut bed = Bed::new(one_click).await;
        let command = reply(14);
        let original = command.original.clone();
        let target = bed.target(false, Some(command));
        let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
            panic!("not posted");
        };
        bed.seen();
        assert_eq!(
            target.edit_or_delete(&handle, LiveChange::Delete).await,
            Outcome::Done(())
        );
        assert_eq!(bed.seen(), [format!("reply: {ENDED}")]);
        assert_eq!(
            original.hold(bed.live.clone()).await.begin(),
            AnswerIn::Reply
        );
    }
}

#[tokio::test]
async fn a_deleted_reply_leaves_answers_to_follow_ups() {
    let bed = Bed::new(false).await;
    let command = reply(14);
    let original = command.original.clone();
    let target = bed.target(false, Some(command));
    let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
        panic!("not posted");
    };
    bed.fake.refuse((404, 10008, None));
    assert_eq!(
        target.edit_or_delete(&handle, edit("on")).await,
        Outcome::Gone
    );
    assert_eq!(
        original.hold(bed.live.clone()).await.begin(),
        AnswerIn::FollowUp
    );
}

/// The clean-up of a new connection finds a message whose command still waits: it goes through the same lock.
#[tokio::test]
async fn a_clean_up_respects_a_reply_that_is_still_known() {
    for (one_click, taken) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut bed = Bed::new(one_click).await;
        let command = reply(14);
        let original = command.original.clone();
        let target = bed.target(false, Some(command.clone()));
        assert!(matches!(
            target.post_or_stream("Working…").await,
            Outcome::Done(_)
        ));
        bed.seen();
        if taken {
            assert_eq!(
                original.clone().hold(bed.live.clone()).await.begin(),
                AnswerIn::Reply
            );
        }
        let mut sweeper = bed.target(false, None);
        sweeper.set_active(false);
        sweeper.find_reply = Some(Arc::new(move |message| {
            command.original.shows(message).then(|| command.clone())
        }));
        let handle = LiveHandle("700".into());
        assert_eq!(
            sweeper.edit_or_delete(&handle, LiveChange::Delete).await,
            Outcome::Done(())
        );
        let expected: &[&str] = if taken { &[] } else { &["delete reply"] };
        assert_eq!(bed.seen(), expected);
        assert_eq!(
            original.hold(bed.live.clone()).await.begin(),
            AnswerIn::FollowUp
        );
    }
}

/// F8 for both modes, and no secret in the file that outlives the process.
#[tokio::test]
async fn a_message_left_by_a_crash_is_deleted_by_its_id() {
    for one_click in [false, true] {
        let mut bed = Bed::new(one_click).await;
        let target = bed.target(false, Some(reply(14)));
        assert!(matches!(
            target.post_or_stream("Working…").await,
            Outcome::Done(_)
        ));
        bed.row("700");
        bed.seen();
        let file = std::fs::read(bed.dir.path().join("channels/live_progress.sqlite")).unwrap();
        assert!(!String::from_utf8_lossy(&file).contains("CANARY"));
        let hop = bed.hop.clone();
        bed.live.sweep(PLATFORM, "dc", now_ms(), move |address| {
            Arc::new(DiscordTarget {
                hop: hop.clone(),
                connection: "dc".into(),
                place: Place::parse(address),
                reply: None,
                stop: None,
                lang: Lang::En,
                active: AtomicBool::new(false),
                find_reply: None,
            })
        });
        assert_eq!(bed.calls.recv().await.unwrap(), "delete 700");
    }
}

/// After its token ended, a reply is written through its channel. The bridge cannot do that in a direct message.
#[tokio::test]
async fn an_expired_reply_is_reached_through_its_channel() {
    for (one_click, direct) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut bed = Bed::new(one_click).await;
        let mut command = reply(14);
        let target = bed.target(direct, Some(command.clone()));
        let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
            panic!("not posted");
        };
        bed.seen();
        command.expires_at_ms = 0;
        let target = bed.target(direct, Some(command));
        let edited = target.edit_or_delete(&handle, edit("on")).await;
        if one_click && direct {
            assert_eq!(edited, Outcome::Refused);
            assert!(bed.seen().is_empty());
        } else {
            assert_eq!(edited, Outcome::Done(()));
            assert_eq!(bed.seen(), ["edit 700: on [Stop]"]);
        }
    }
}

#[tokio::test]
async fn a_one_click_direct_message_ends_before_its_token_does() {
    for one_click in [false, true] {
        let mut bed = Bed::new(one_click).await;
        let target = bed.target(true, Some(reply(1)));
        let Outcome::Done(handle) = target.post_or_stream("Working…").await else {
            panic!("not posted");
        };
        bed.seen();
        assert_eq!(
            target.edit_or_delete(&handle, edit("on")).await,
            Outcome::Done(())
        );
        let expected = if one_click {
            "reply: Still running. Open GOAT to follow."
        } else {
            "reply: on [Stop]"
        };
        assert_eq!(bed.seen(), [expected]);
        // The bridge has no way to type there.
        let typed = target.send_typing().await;
        assert_eq!(typed == Outcome::Refused, one_click);
        assert_eq!(bed.seen().is_empty(), one_click);
    }
}

#[tokio::test]
async fn a_shared_bot_writes_less_often() {
    let (own, shared) = (Bed::new(false).await, Bed::new(true).await);
    for direct in [true, false] {
        let own = own.target(direct, None).cadence();
        let shared = shared.target(direct, None).cadence();
        assert!(shared.edit > own.edit);
        assert!(own.typing_with_message && !shared.typing_with_message);
    }
}

#[test]
fn a_place_survives_the_ledger() {
    for (direct, address) in [(false, "C1"), (true, "dm:C1")] {
        let place = Place {
            direct,
            channel: "C1".into(),
        };
        assert_eq!(place.address(), address);
        assert_eq!(Place::parse(address), place);
    }
}
