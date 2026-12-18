//! The book transitions against `pen/internal/mesh/bound_test.go` and `invites_test.go`: the pure functions, and the
//! same functions run through the scratch book of [`super::super::testport`] (the port's contract) on a scratch
//! `offers.json`.

use std::sync::{Arc, Mutex};

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

use super::super::port::{BoundBook, run};
use super::super::testport::ScratchBook;
use super::*;
use crate::membership::Ended;

const NOW: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;

fn txn(offers: &Offers, now: i64) -> Txn<'_> {
    Txn {
        offers,
        retired: false,
        now,
    }
}

fn apply(offers: &mut Offers, change: Change, now: i64) {
    match change {
        Change::Keep => {}
        Change::Save => offers.settle(now),
        Change::Commit { mut next, .. } => {
            next.settle(now);
            *offers = next;
        }
    }
}

fn subject(name: &str) -> Subject {
    let id = PenIdentity::generate().unwrap();
    Subject {
        sign_pub: id.sign_pub_b64(),
        noise_pub: id.noise_pub_b64(),
        name: name.into(),
    }
}

fn invite(id: &str, mint: &str, expires_at: i64) -> Invite {
    Invite {
        id: id.into(),
        secret: Some(vec![7; 32]),
        expires_at,
        subject: Some(subject("j")),
        mint_id: mint.into(),
        ..Invite::default()
    }
}

struct Book {
    _dir: tempfile::TempDir,
    home: Home,
    book: Arc<ScratchBook>,
}

fn book() -> Book {
    let dir = tempfile::Builder::new()
        .prefix("p2g-book-")
        .tempdir_in("/tmp")
        .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let book = ScratchBook::new(&home);
    Book {
        _dir: dir,
        home,
        book,
    }
}

impl Book {
    fn create(&self, x: &Invite, now: i64) -> Result<(), String> {
        run(self.book.as_ref(), &|| now, |t| {
            Ok(((), create_bound(t, x, None)?))
        })
    }
    fn cancel(&self, id: &str, mint: &str, now: i64) -> Result<String, String> {
        run(self.book.as_ref(), &|| now, |t| cancel(t, id, mint))
    }
    fn ack(&self, id: &str, mint: &str, now: i64) -> Result<String, String> {
        run(self.book.as_ref(), &|| now, |t| ack(t, id, mint))
    }
    fn reloaded(&self) -> Arc<ScratchBook> {
        ScratchBook::new(&self.home)
    }
    /// Makes offers.json unwritable: a non-empty folder where it was (the rename onto it fails, as root too).
    fn break_file(&self) {
        let p = self.home.path("offers.json");
        let _ = std::fs::remove_file(&p);
        std::fs::create_dir_all(p.join("x")).unwrap();
    }
}

#[test]
fn fence_refuses_mint_until_acknowledged() {
    let mut offers = Offers::default();
    let (s, c) = cancel(&txn(&offers, 10), "", "mint").unwrap();
    assert_eq!(s, "cancelled");
    apply(&mut offers, c, 10);
    let (s, c) = cancel(&txn(&offers, 11), "", "mint").unwrap();
    assert_eq!(s, "cancelled");
    assert!(matches!(c, Change::Keep));
    let (s, c) = ack(&txn(&offers, 12), "", "mint").unwrap();
    assert_eq!(s, "acked");
    apply(&mut offers, c, 12);
    assert_eq!(ack(&txn(&offers, 13), "", "mint").unwrap().0, "absent");
}

#[test]
fn cancel_live_bound_and_ack_expired() {
    let mut offers = Offers::default();
    offers.by_id.push(invite("a", "m", 100));
    assert_eq!(ack(&txn(&offers, 99), "a", "").unwrap_err(), ERR_LIVE);
    let (s, c) = cancel(&txn(&offers, 99), "a", "").unwrap();
    assert_eq!(s, "cancelled");
    let Change::Commit { ref cancelled, .. } = c else {
        panic!("a live cancel commits");
    };
    assert_eq!(cancelled, &["a".to_owned()]);
    apply(&mut offers, c, 99);
    assert!(offers.by_id[0].secret.is_none());
    assert_eq!(
        (offers.by_id[0].at, offers.by_id[0].state.as_str()),
        (99, "cancelled")
    );
    let (s, c) = ack(&txn(&offers, 100), "", "m").unwrap();
    assert_eq!(s, "acked");
    apply(&mut offers, c, 100);
    assert!(offers.by_id.is_empty());
    offers.by_id.push(Invite {
        id: "b".into(),
        expires_at: 100,
        ..Invite::default()
    });
    let (s, c) = cancel(&txn(&offers, 100), "b", "").unwrap();
    assert_eq!(s, "expired");
    assert!(matches!(c, Change::Save));
    assert_eq!(ack(&txn(&offers, 100), "b", "").unwrap().0, "acked");
}

/// `TestCancelByMintIDBeforeTheCreateRefusesTheCreate`.
#[test]
fn a_cancel_by_mint_before_the_create_refuses_the_create() {
    let b = book();
    assert_eq!(b.cancel("", "mint-1", NOW).unwrap(), "cancelled");
    let again = Book {
        book: b.reloaded(),
        ..book()
    };
    let x = invite("i1", "mint-1", NOW + MINUTE);
    assert_eq!(
        run(again.book.as_ref(), &|| NOW, |t| Ok((
            (),
            create_bound(t, &x, None)?
        )))
        .unwrap_err(),
        ERR_MINT_CANCELLED
    );
    let on_disk = b.home.load_offers().unwrap();
    assert_eq!((on_disk.by_id.len(), on_disk.fences.len()), (0, 1));
    assert!(b.create(&invite("i2", "mint-2", NOW + MINUTE), NOW).is_ok());
    assert_eq!(
        b.create(&invite("i3", "mint-2", NOW + MINUTE), NOW)
            .unwrap_err(),
        ERR_MINT_USED
    );
}

/// `TestBoundInviteTerminalStatesSurviveARestart` (expiry and cancel; burns are P2-B's).
#[test]
fn terminal_states_survive_a_restart() {
    let b = book();
    b.create(&invite("e", "me", NOW + MINUTE), NOW).unwrap();
    b.create(&invite("c", "mc", NOW + MINUTE), NOW).unwrap();
    assert_eq!(b.cancel("c", "", NOW).unwrap(), "cancelled");
    // a later transition settles the expired one as an expired entry
    assert_eq!(
        b.cancel("", "fence", NOW + 2 * MINUTE).unwrap(),
        "cancelled"
    );
    let again = b.reloaded().offers();
    let state = |id: &str| {
        again
            .by_id
            .iter()
            .find(|x| x.id == id)
            .map(|x| (x.state.clone(), x.at))
    };
    assert_eq!(state("e"), Some(("expired".into(), NOW + MINUTE)));
    assert_eq!(state("c"), Some(("cancelled".into(), NOW)));
    assert!(
        again
            .by_id
            .iter()
            .all(|x| x.secret.is_none() && x.expires_at == 0)
    );
}

/// `TestAMintPastItsExpiresAtMakesNothing` and the retired book.
#[test]
fn a_create_past_its_expiry_or_on_a_retired_book_makes_nothing() {
    let b = book();
    assert_eq!(
        b.create(&invite("x", "m", NOW), NOW).unwrap_err(),
        ERR_EXPIRES_FIRST
    );
    b.book.retire();
    assert_eq!(
        b.create(&invite("x", "m", NOW + MINUTE), NOW).unwrap_err(),
        ERR_RETIRED
    );
    assert!(b.home.load_offers().unwrap().by_id.is_empty());
}

/// `TestAckForgetsSettledEntriesAndRefusesALiveOne`.
#[test]
fn ack_forgets_settled_entries_and_refuses_a_live_one() {
    let b = book();
    b.create(&invite("x", "m", NOW + MINUTE), NOW).unwrap();
    assert_eq!(b.ack("x", "", NOW).unwrap_err(), ERR_LIVE);
    b.cancel("x", "", NOW).unwrap();
    b.cancel("", "fence", NOW).unwrap();
    for (id, mint) in [("x", ""), ("", "fence")] {
        assert_eq!(b.ack(id, mint, NOW).unwrap(), "acked");
        assert_eq!(b.ack(id, mint, NOW).unwrap(), "absent");
    }
    assert_eq!(b.home.load_offers().unwrap(), Offers::default());
}

/// `TestABoundTransitionThatCannotBeSavedChangesNothing` (the cancel half).
#[test]
fn a_transition_that_cannot_be_saved_changes_nothing() {
    let b = book();
    b.create(&invite("x", "m", NOW + MINUTE), NOW).unwrap();
    b.break_file();
    assert!(b.cancel("x", "", NOW).is_err());
    assert!(b.cancel("", "fence", NOW).is_err());
    let offers = b.book.offers();
    assert_eq!(offers.by_id[0].state, "");
    assert!(offers.by_id[0].secret.is_some());
    assert!(offers.fences.is_empty());
}

/// `TestAnEmptyReferenceNamesNoInvite`.
#[test]
fn an_empty_reference_names_no_invite() {
    let b = book();
    let mut plain = invite("p", "", NOW + MINUTE);
    plain.subject = None;
    let mut offers = Offers::default();
    offers.by_id.push(plain);
    assert_eq!(cancel(&txn(&offers, NOW), "", "").unwrap().0, "absent");
    assert!(status_entry(&txn(&offers, NOW), "", "").0.is_none());
    assert_eq!(b.cancel("", "", NOW).unwrap(), "absent");
}

/// `TestFencesCountTowardTheCapOnCreates` and the cap on bound entries.
#[test]
fn fences_and_bound_entries_count_toward_the_caps() {
    let mut offers = Offers::default();
    for i in 0..MAX_BOUND_AND_FENCES {
        let (_, c) = cancel(&txn(&offers, NOW), "", &format!("f{i}")).unwrap();
        apply(&mut offers, c, NOW);
    }
    assert_eq!(
        cancel(&txn(&offers, NOW), "", "one-more").unwrap_err(),
        ERR_TOO_MANY_FENCES
    );
    assert_eq!(
        create_bound(&txn(&offers, NOW), &invite("x", "m", NOW + MINUTE), None).unwrap_err(),
        ERR_TOO_MANY
    );
    let mut offers = Offers::default();
    for i in 0..MAX_BOUND {
        let c = create_bound(
            &txn(&offers, NOW),
            &invite(&format!("i{i}"), "", NOW + MINUTE),
            None,
        )
        .unwrap();
        apply(&mut offers, c, NOW);
    }
    assert_eq!(
        create_bound(&txn(&offers, NOW), &invite("x", "", NOW + MINUTE), None).unwrap_err(),
        ERR_TOO_MANY
    );
}

/// `TestStatusSettlesAnExpiredBoundInvite`: the expired entry is written before it is reported, so a clock set back
/// finds it expired still.
#[test]
fn status_settles_an_expired_bound_invite() {
    let b = book();
    b.create(&invite("x", "m", NOW + MINUTE), NOW).unwrap();
    let seen = run(b.book.as_ref(), &|| NOW + 2 * MINUTE, |t| {
        let (x, c) = status_entry(t, "x", "");
        Ok((x, c))
    })
    .unwrap();
    assert_eq!(seen.unwrap().state, "expired");
    let back = run(b.book.as_ref(), &|| NOW + MINUTE / 2, |t| {
        Ok(status_entry(t, "", "m"))
    })
    .unwrap();
    assert_eq!(back.unwrap().state, "expired");
}

/// `TestStatusAnswersAnErrorWhenItCannotSettleAnExpiry`.
#[test]
fn status_answers_an_error_when_it_cannot_settle_an_expiry() {
    let b = book();
    b.create(&invite("x", "m", NOW + MINUTE), NOW).unwrap();
    b.break_file();
    assert!(
        run(b.book.as_ref(), &|| NOW + 2 * MINUTE, |t| Ok(status_entry(
            t, "x", ""
        )))
        .is_err()
    );
}

/// `TestACancelSignalsOnlyItsOwnInvite`: a cancel fires exactly its own invite's hook, a reused mint id's invite has
/// its own, and an ack fires none.
#[test]
fn a_cancel_signals_only_its_own_invite() {
    let b = book();
    let fired: Arc<Mutex<Vec<(&'static str, Ended)>>> = Arc::default();
    let hook = |name: &'static str| -> EndHook {
        let f = Arc::clone(&fired);
        Arc::new(move |e| f.lock().unwrap().push((name, e)))
    };
    let x = invite("x", "m", NOW + MINUTE);
    run(b.book.as_ref(), &|| NOW, |t| {
        Ok(((), create_bound(t, &x, Some(hook("first")))?))
    })
    .unwrap();
    let y = invite("y", "m", NOW + MINUTE);
    assert_eq!(
        run(b.book.as_ref(), &|| NOW, |t| Ok((
            (),
            create_bound(t, &y, Some(hook("second")))?
        )))
        .unwrap_err(),
        ERR_MINT_USED
    );
    b.cancel("", "m", NOW).unwrap();
    assert_eq!(*fired.lock().unwrap(), vec![("first", Ended::Cancelled)]);
    b.ack("x", "", NOW).unwrap();
    run(b.book.as_ref(), &|| NOW, |t| {
        Ok(((), create_bound(t, &y, Some(hook("second")))?))
    })
    .unwrap();
    assert_eq!(fired.lock().unwrap().len(), 1);
    b.cancel("y", "", NOW).unwrap();
    assert_eq!(fired.lock().unwrap()[1], ("second", Ended::Cancelled));
    // a cancel of an ended invite fires nothing more
    b.cancel("y", "", NOW).unwrap();
    assert_eq!(fired.lock().unwrap().len(), 2);
}

/// `CancelAllLive`: every live invite, bound ones kept as cancelled entries, ordinary ones dropped; hooks fire.
#[test]
fn cancel_all_live_ends_every_live_invite() {
    let b = book();
    let fired: Arc<Mutex<Vec<Ended>>> = Arc::default();
    let f = Arc::clone(&fired);
    let x = invite("x", "m", NOW + MINUTE);
    run(b.book.as_ref(), &|| NOW, |t| {
        let f = Arc::clone(&f);
        Ok((
            (),
            create_bound(t, &x, Some(Arc::new(move |e| f.lock().unwrap().push(e))))?,
        ))
    })
    .unwrap();
    b.create(&invite("old", "", NOW + MINUTE / 2), NOW).unwrap();
    b.cancel("", "fence", NOW).unwrap();
    let n = run(b.book.as_ref(), &|| NOW + MINUTE * 3 / 4, |t| {
        Ok(cancel_all_live(t))
    })
    .unwrap();
    assert_eq!(n, 1, "the expired one is not live");
    assert_eq!(*fired.lock().unwrap(), vec![Ended::Cancelled]);
    let offers = b.home.load_offers().unwrap();
    assert_eq!(
        offers.by_id.iter().find(|x| x.id == "x").unwrap().state,
        "cancelled"
    );
    assert_eq!(offers.fences.len(), 1);
    assert_eq!(
        run(b.book.as_ref(), &|| NOW, |t| Ok(cancel_all_live(t))).unwrap(),
        0
    );
}

/// `WaitExpiry` for a bound wait: live with the time left, then expired once written; a failed write is the answer
/// (`TestAWaitDoesNotCallAnUnwrittenRemovalExpired`).
#[test]
fn a_wait_decides_its_expiry_by_the_book() {
    let b = book();
    b.create(&invite("x", "m", NOW + MINUTE), NOW).unwrap();
    let w = |now: i64| run(b.book.as_ref(), &|| now, |t| Ok(wait_expiry(t, "x", None)));
    assert_eq!(w(NOW).unwrap(), WaitState::Live(MINUTE));
    assert_eq!(
        run(b.book.as_ref(), &|| NOW, |t| Ok(wait_expiry(
            t,
            "x",
            Some("cancelled")
        )))
        .unwrap(),
        WaitState::Ended("cancelled".into())
    );
    b.break_file();
    assert!(w(NOW + 2 * MINUTE).is_err());
    let c = book();
    c.create(&invite("x", "m", NOW + MINUTE), NOW).unwrap();
    let w = |now: i64| run(c.book.as_ref(), &|| now, |t| Ok(wait_expiry(t, "x", None)));
    assert_eq!(
        w(NOW + 2 * MINUTE).unwrap(),
        WaitState::Ended("expired".into())
    );
    assert_eq!(w(NOW).unwrap(), WaitState::Ended("expired".into()));
    assert_eq!(
        run(c.book.as_ref(), &|| NOW, |t| Ok(wait_expiry(
            t, "gone", None
        )))
        .unwrap(),
        WaitState::Ended("expired".into())
    );
}

/// The checks before the lock: a subject's keys and name, a mint id's alphabet (`bound.go:89-94`).
#[test]
fn a_malformed_subject_or_mint_is_refused_before_the_lock() {
    let mut s = subject("j");
    assert!(check_bound(&s, "a-b_c.d:9").is_ok());
    assert_eq!(check_bound(&s, "has space").unwrap_err(), ERR_MINT_INVALID);
    assert_eq!(
        check_bound(&s, &"m".repeat(65)).unwrap_err(),
        ERR_MINT_INVALID
    );
    s.name = "Not A Name".into();
    assert_eq!(
        check_bound(&s, "").unwrap_err(),
        "subject name is not a valid node name"
    );
    let mut s = subject("j");
    s.sign_pub.push('=');
    assert_eq!(
        check_bound(&s, "").unwrap_err(),
        "subject keys must be canonical base64url 32-byte keys"
    );
}

/// The port's `run` hands back the transition's value only when the change was carried out.
#[test]
fn run_returns_the_commit_error() {
    let b = book();
    b.break_file();
    let r: Result<(), String> = run(b.book.as_ref() as &dyn BoundBook, &|| NOW, |t| {
        Ok(((), create_bound(t, &invite("x", "", NOW + MINUTE), None)?))
    });
    assert!(r.is_err());
}

/// `CancelAllLive` (`invites.go:456-495`): after a successful commit no cancelled entry keeps a secret, in the book
/// or in a reload; status answers carry no secret; the wipe helpers clear every copy they are given.
#[test]
fn cancelled_secrets_are_wiped_and_status_carries_none() {
    let b = book();
    b.create(&invite("x", "m1", NOW + MINUTE), NOW).unwrap();
    b.create(&invite("y", "m2", NOW + MINUTE), NOW).unwrap();
    let (st, _) = status_entry(&txn(&b.book.offers(), NOW), "x", "");
    assert!(st.unwrap().secret.is_none(), "a status copy has no secret");
    let n = run(b.book.as_ref(), &|| NOW, |t| Ok(cancel_all_live(t))).unwrap();
    assert_eq!(n, 2);
    for book in [b.book.offers(), b.reloaded().offers()] {
        assert!(
            book.by_id
                .iter()
                .all(|x| x.secret.is_none() && x.state == "cancelled")
        );
    }

    let mut o = Offers::default();
    o.by_id.push(invite("a", "", NOW + MINUTE));
    o.fences.push(invite("", "f", NOW + MINUTE));
    wipe_offers(&mut o);
    assert!(o.by_id.iter().chain(&o.fences).all(|x| x.secret.is_none()));
    let owned = Owned(invite("z", "", NOW + MINUTE));
    assert_eq!(owned.id, "z");
    assert!(owned.secret.is_some(), "the owner reads it until it drops");
}
