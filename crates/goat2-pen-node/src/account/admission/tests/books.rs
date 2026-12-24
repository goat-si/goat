//! The pending and forget books: expiry, the cap of 32, denials, the QR rate limit, the watchers, reloads, matching
//! and the sanitizers; the forget loop's retries, refusals and final answers.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_proto::control::goencode;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::dirs::Home;
use goat2_pen_store::forgets::PendingForget;
use goat2_pen_store::pending::Pending;

use super::super::forgets::{ForgetBook, ForgetError, LoginForget, answered};
use super::super::pending::*;
use super::fixture::*;
use crate::account::Account;
use crate::runtime::bus::StopReason;

fn home() -> (tempfile::TempDir, Home) {
    let dir = tempfile::Builder::new()
        .prefix("p2g-book-")
        .tempdir()
        .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    (dir, home)
}

/// A request with a real card (the book keeps only requests whose card verifies when it loads).
fn request(n: u8, at: i64) -> Pending {
    let id = ident(n);
    let mut card = goat2_pen_proto::mesh::record::Card::make(
        &id,
        ChannelTag::Release,
        "mesh",
        &ident(1).node_id(),
        &"A".repeat(22),
        &format!("node-{n}"),
    )
    .unwrap();
    card.verify(ChannelTag::Release).unwrap();
    let fp = id.fingerprint();
    let mut p = Pending::default();
    p.id = fp[..9].to_owned();
    p.fingerprint = fp;
    p.name = format!("node-{n}");
    p.node_id = id.node_id();
    p.sign_pub = id.sign_pub_b64();
    p.email = EMAIL.into();
    p.sub = SUB.into();
    p.kid = "kid".into();
    p.issuer = LOGIN.into();
    p.assertion = "hash".into();
    p.at = at;
    p.card = Some(card);
    p
}

#[test]
fn expiry_the_cap_denials_and_the_qr_rate_limit() {
    let (_d, home) = home();
    let book = PendingBook::load(&home).unwrap();
    for i in 0..35u8 {
        book.add(request(10 + i, 1000 + i64::from(i)), 2000)
            .unwrap();
    }
    let all = book.all(2000);
    assert_eq!(all.len(), MAX_PENDING);
    assert_eq!(all[0].at, 1003);
    // a later request of the same key replaces the older one
    book.add(request(20, 1500), 2000).unwrap();
    assert_eq!(
        book.all(2000)
            .iter()
            .filter(|p| p.name == "node-20")
            .count(),
        1
    );
    // requests expire after 24 hours
    assert!(book.all(1003 + PENDING_TTL_MS).iter().all(|p| p.at > 1003));
    // five QR challenges per five minutes
    for i in 0..5u8 {
        let p = book.add_with_qr(with_qr(60 + i, 9000), 9000, true).unwrap();
        assert!(!p.qr_challenge.is_empty());
    }
    // past the limit the request is queued all the same, without a challenge
    let p = book.add_with_qr(with_qr(70, 9000), 9000, true).unwrap();
    assert!(p.qr_challenge.is_empty() && p.request_id.is_empty() && p.qr_used);
    assert!(book.all(9000).iter().any(|x| x.name == "node-70"));
    let later = 9000 + 5 * 60 * 1000;
    let p = book.add_with_qr(with_qr(70, later), later, true).unwrap();
    assert!(!p.qr_challenge.is_empty() && !p.qr_used);
    // a repeated request gets its live challenge back, and a new one once too little of it is left
    let first = p.qr_challenge.clone();
    let mut again = with_qr(70, later + 1000);
    again.qr_challenge = "second".into();
    let p = book.add_with_qr(again.clone(), later + 1000, true).unwrap();
    assert_eq!(p.qr_challenge, first);
    let p = book.add_with_qr(again, later + 61_000, true).unwrap();
    assert_eq!(p.qr_challenge.as_str(), "second");
    // a reload keeps what was saved
    let again = PendingBook::load(&home).unwrap();
    assert_eq!(again.all(9000).len(), book.all(9000).len());
    assert_eq!(again.clear_all().unwrap(), MAX_PENDING);
    assert!(PendingBook::load(&home).unwrap().all(9000).is_empty());
}

fn with_qr(n: u8, at: i64) -> Pending {
    let mut p = request(n, at);
    p.request_id = "req".into();
    p.replace_qr("first".into(), "123 456".into(), at + 90_000);
    p
}

const HOUR: i64 = 60 * 60 * 1000;

#[test]
fn denials_within_a_day_last_longer_across_restarts() {
    let (_d, home) = home();
    let r = request(2, 1000);
    let (key, noise) = (r.sign_pub.clone(), ident(2).noise_pub_b64());
    let mut now = 1_000_000;
    for (strikes, ttl) in [(1, HOUR / 4), (2, 2 * HOUR), (3, 24 * HOUR), (1, HOUR / 4)] {
        let book = PendingBook::load(&home).unwrap();
        assert!(!book.is_denied(&key, now));
        book.add(r.clone(), now).unwrap();
        book.remove(&r, true, now).unwrap();
        assert!(book.is_denied(&key, now + ttl - 1), "strike {strikes}");
        assert!(!book.is_denied(&key, now + ttl), "strike {strikes}");
        let v = book.denied_views(now);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].strikes, v[0].denied_until_ms), (strikes, now + ttl));
        assert_eq!(
            (v[0].id.as_str(), v[0].name.as_str()),
            (&r.fingerprint[..9], "node-2")
        );
        let line = String::from_utf8(goencode::marshal(&v).unwrap()).unwrap();
        assert!(!line.contains(&key) && !line.contains(&noise), "{line}");
        now += ttl;
    }
}

#[test]
fn a_day_without_a_denial_starts_over() {
    let (_d, home) = home();
    let r = request(2, 1000);
    let book = PendingBook::load(&home).unwrap();
    book.remove(&r, true, 1000).unwrap();
    book.remove(&r, true, 1000 + 24 * HOUR).unwrap();
    assert_eq!(book.denied_views(1000 + 24 * HOUR)[0].strikes, 1);
    // one millisecond less counts
    let (_d, home) = self::home();
    let book = PendingBook::load(&home).unwrap();
    book.remove(&r, true, 1000).unwrap();
    book.remove(&r, true, 999 + 24 * HOUR).unwrap();
    assert_eq!(book.denied_views(999 + 24 * HOUR)[0].strikes, 2);
}

#[test]
fn a_file_of_an_older_pen_still_denies_and_can_be_cleared() {
    let (_d, home) = home();
    let key = ident(2).sign_pub_b64();
    let file = format!("{{\"pending\":null,\"denied\":{{\"{key}\":9000}}}}");
    std::fs::write(home.path("pending.json"), file).unwrap();
    let book = PendingBook::load(&home).unwrap();
    assert!(book.is_denied(&key, 8999) && !book.is_denied(&key, 9000));
    let v = book.denied_views(1000);
    let want = goat2_pen_proto::identity::fingerprint(ident(2).sign_pub());
    assert_eq!(
        (v[0].fingerprint.as_str(), v[0].strikes),
        (want.as_str(), 1)
    );
    assert_eq!(v[0].id, want[..9]);
    // a second denial while the old one runs is the second strike
    book.deny_key(&key, DenySubject::default(), 2000).unwrap();
    assert_eq!(book.denied_views(2000)[0].strikes, 2);
    assert_eq!(
        book.undeny("ZZ", 2000).unwrap_err(),
        "give the denial's id (8 characters) or the full fingerprint (40)"
    );
    assert!(!book.undeny("0000 0000", 2000).unwrap());
    assert!(book.undeny(&want, 2000).unwrap());
    let again = PendingBook::load(&home).unwrap();
    assert!(!again.is_denied(&key, 2000) && again.denied_views(2000).is_empty());
    // its strikes went with it
    again.deny_key(&key, DenySubject::default(), 3000).unwrap();
    assert_eq!(again.denied_views(3000)[0].strikes, 1);
}

#[test]
fn a_machine_reads_only_its_own_state() {
    let (_d, home) = home();
    let book = PendingBook::load(&home).unwrap();
    let mut r = with_qr(2, 1000);
    r.acct_gen = 7;
    let noise = ident(2).noise_pub_b64();
    assert_eq!(book.status(&noise, 7, 1000), None);
    book.add(r.clone(), 1000).unwrap();
    let queued = |qr_stale| Some(PendingStatus::Queued { qr_stale });
    assert_eq!(book.status(&noise, 7, 1000), queued(false));
    assert_eq!(book.status(&noise, 8, 1000), queued(true));
    assert_eq!(book.status(&ident(3).noise_pub_b64(), 7, 1000), None);
    assert_eq!(book.status("", 7, 1000), None);
    book.clear_qr_challenges().unwrap();
    assert_eq!(book.status(&noise, 7, 1000), queued(true));
    book.remove(&r, true, 2000).unwrap();
    let until_ms = 2000 + HOUR / 4;
    assert_eq!(
        book.status(&noise, 7, 2000),
        Some(PendingStatus::Denied { until_ms })
    );
    assert_eq!(book.status(&noise, 7, until_ms), None);
}

#[test]
fn qr_refresh_rotates_one_queued_machine_and_clearing_burns_every_challenge() {
    let (_d, home) = home();
    let book = PendingBook::load(&home).unwrap();
    let r = request(2, 1000);
    let noise = ident(2).noise_pub_b64();
    book.add(r.clone(), 1000).unwrap();
    let p = book
        .refresh_qr_for_noise(&noise, 0, 2000, 7, "mesh", "me", |_| Ok(()))
        .unwrap();
    assert_eq!(
        (p.qr_expires_at, p.acct_gen, p.qr_used),
        (2000 + DEFAULT_QR_TTL_MS, 7, false)
    );
    assert_eq!(
        (p.mesh_id.as_str(), p.approver_node_id.as_str()),
        ("mesh", "me")
    );
    // the check refuses, and the TTL is clamped to 60..120 s
    assert_eq!(
        book.refresh_qr_for_noise(&noise, 0, 2000, 7, "m", "me", |_| Err("no".into()))
            .unwrap_err(),
        "no"
    );
    let p = book
        .refresh_qr_for_noise(&noise, 500_000, 2000, 7, "m", "me", |_| Ok(()))
        .unwrap();
    assert_eq!(p.qr_expires_at, 2000 + 120_000);
    assert_eq!(
        book.refresh_qr_for_noise("other", 0, 2000, 7, "m", "me", |_| Ok(()))
            .unwrap_err(),
        "no pending join request for this device"
    );
    book.deny_key(&r.sign_pub, DenySubject::default(), 2000)
        .unwrap();
    assert_eq!(
        book.refresh_qr_for_noise(&noise, 0, 2000, 7, "m", "me", |_| Ok(()))
            .unwrap_err(),
        DENIED
    );
    book.clear_qr_challenges().unwrap();
    let p = book.all(2000).remove(0);
    assert!(
        p.qr_used && p.qr_challenge.is_empty() && p.verify_code.is_empty() && p.qr_expires_at == 0
    );
    assert_eq!(
        (clamp_qr_ttl(-1), clamp_qr_ttl(1), clamp_qr_ttl(100_000)),
        (90_000, 60_000, 100_000)
    );
}

#[tokio::test]
async fn watchers_see_each_change_and_the_ninth_is_refused() {
    let (_d, home) = home();
    let book = PendingBook::load(&home).unwrap();
    let mut keep = Vec::new();
    for _ in 0..8 {
        keep.push(book.watch(1000).unwrap());
    }
    assert_eq!(book.watch(1000).unwrap_err(), TOO_MANY_WATCHERS);
    let (key, mut rx, first) = keep.remove(0);
    assert_eq!(first, b"{\"requests\":[],\"t\":\"account-pending\"}\n");
    let r = request(2, 1000);
    book.add(r.clone(), 1000).unwrap();
    let line = rx.recv().await.unwrap();
    let want = format!(
        "{{\"requests\":[{{\"id\":\"{}\",\"fingerprint\":\"{}\",\"name\":\"node-2\",\"nodeId\":\"{}\",\"email\":\"{EMAIL}\",\"at\":1000,\"expiresAt\":{}}}],\"t\":\"account-pending\"}}\n",
        r.id,
        r.fingerprint,
        r.node_id,
        1000 + PENDING_TTL_MS
    );
    assert_eq!(String::from_utf8(line).unwrap(), want);
    book.remove(&r, true, 1000).unwrap();
    assert_eq!(rx.recv().await.unwrap(), first);
    book.unwatch(key);
    drop(keep);
    // a watcher that does not read is dropped once its backlog of 16 is full
    let (_k, mut slow, _) = book.watch(1000).unwrap();
    for i in 0..20u8 {
        book.add(request(30 + i, 1000), 1000).unwrap();
    }
    let mut n = 0;
    while slow.recv().await.is_some() {
        n += 1;
    }
    assert_eq!(n, 16);
}

#[test]
fn matching_quotes_as_go_and_sanitizers_keep_what_go_keeps() {
    let mut p = Pending::default();
    p.fingerprint = "ABCD EF01 2345 6789 ABCD EF01 2345 6789 ABCD EF01".into();
    assert_eq!(
        match_pending(std::slice::from_ref(&p), " abcd ef01 ").unwrap(),
        p
    );
    assert_eq!(
        match_pending(
            std::slice::from_ref(&p),
            "abcdef0123456789abcdef0123456789abcdef01"
        )
        .unwrap(),
        p
    );
    assert_eq!(
        match_pending(&[p.clone(), p.clone()], "abcdef01").unwrap_err(),
        "2 pending requests match \"abcdef01\"; give the full fingerprint"
    );
    assert_eq!(
        match_pending(&[], "zzzzzzzz").unwrap_err(),
        "no pending request matches \"zzzzzzzz\""
    );
    assert_eq!(
        match_pending(&[], "a\tb").unwrap_err(),
        "give the request id (8 characters) or the full fingerprint (40)"
    );
    assert_eq!(sanitize_device_os("  iOS 17/Pro  "), "ios17pro");
    assert_eq!(sanitize_device_os(&"x".repeat(40)).len(), 32);
    assert_eq!(sanitize_ip_region(" 1.2.3.4:443 "), "1.2.3.4");
    assert_eq!(sanitize_ip_region("[::1]:80"), "::1");
    assert_eq!(sanitize_ip_region("direct"), "direct");
    assert_eq!(sanitize_ip_region("https://relay.example"), "https");
    assert_eq!(sanitize_ip_region("a\u{7}b"), "ab");
    assert_eq!(sanitize_ip_region(&"y".repeat(70)).len(), 64);
}

#[test]
fn the_forget_book_keeps_duplicates_refusals_and_restarts() {
    let (_d, home) = home();
    let book = ForgetBook::load(&home).unwrap();
    let f = PendingForget {
        node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        login_url: LOGIN.into(),
    };
    book.add(&[f.clone(), f.clone()]).unwrap();
    book.mark_refused(&f, true).unwrap();
    assert_eq!(book.refused_list(), vec![f.clone(), f.clone()]);
    let again = ForgetBook::load(&home).unwrap();
    assert_eq!(again.refused_list(), vec![f.clone(), f.clone()]);
    again.done(&f).unwrap();
    assert_eq!(again.pending(), vec![f.clone()]);
    assert!(again.refused_list().is_empty());
    assert_eq!(again.clear_all().unwrap(), 1);
    assert_eq!(again.clear_all().unwrap(), 0);
    assert!(ForgetBook::load(&home).unwrap().pending().is_empty());
}

#[test]
fn answered_follows_go() {
    let http = |status, body: &str| {
        Err(ForgetError::Http {
            status,
            body: body.into(),
        })
    };
    assert!(answered(&Ok(())));
    assert!(answered(&http(400, "{\"error\":\"malformed\"}")));
    assert!(!answered(&http(400, "{\"error\":\"stale\"}")));
    assert!(answered(&http(404, "")));
    assert!(answered(&http(409, "")));
    for s in [401, 403, 429, 500, 503] {
        assert!(!answered(&http(s, "")));
    }
    assert!(!answered(&Err(ForgetError::Other("dial".into()))));
    assert_eq!(
        ForgetError::Http {
            status: 403,
            body: " no \n".into()
        }
        .to_string(),
        "login service answered 403: no"
    );
}

/// A login service answering forgets from a script, one answer per call (the last repeats).
struct Scripted(Mutex<Vec<Result<(), ForgetError>>>);

impl LoginForget for Scripted {
    fn forget<'a>(
        &'a self,
        _: &'a Account,
        _: &'a str,
        _: &'a str,
        _: i64,
    ) -> BoxFuture<'a, Result<(), ForgetError>> {
        let mut s = self.0.lock().unwrap();
        let r = if s.len() > 1 {
            s.remove(0)
        } else {
            s[0].clone()
        };
        Box::pin(async move { r })
    }
}

/// The forget loop of a fixture node whose login service answers from ˋscriptˋ; the hooks' records.
struct Looped {
    fx: Fx,
    seen: Arc<Mutex<Vec<(String, bool)>>>,
    retries: tokio::sync::mpsc::UnboundedReceiver<Duration>,
    task: tokio::task::JoinHandle<()>,
    f: PendingForget,
}

fn looped(script: Vec<Result<(), ForgetError>>) -> Looped {
    let seen: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
    let s2 = Arc::clone(&seen);
    let (rtx, retries) = tokio::sync::mpsc::unbounded_channel::<Duration>();
    let mut opts = super::super::Options {
        forget: Some(Arc::new(Scripted(Mutex::new(script)))),
        ..super::super::Options::default()
    };
    opts.on_forget = Some(Arc::new(move |n, e, kept| {
        s2.lock().unwrap().push((
            format!("{n}:{}", e.map(|e| e.to_string()).unwrap_or_default()),
            kept,
        ));
    }));
    // A retry waits for the stop (a new forget's kick wakes the loop first, as Go's buffered kick does).
    opts.retry_after = Some(Arc::new(move |d| {
        let _ = rtx.send(d);
        Box::pin(std::future::pending())
    }));
    let fx = Fx::new(Setup {
        opts,
        ..Setup::default()
    });
    let f = PendingForget {
        node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        login_url: LOGIN.into(),
    };
    fx.acct.forgets_add(std::slice::from_ref(&f)).unwrap();
    let task = tokio::spawn(super::super::forgets::forget_loop(
        Arc::clone(&fx.acct),
        fx.acct.core.stop_signal(),
    ));
    Looped {
        fx,
        seen,
        retries,
        task,
        f,
    }
}

impl Looped {
    async fn stop(self) {
        self.fx.acct.core.stop(StopReason::Stopped);
        tokio::time::timeout(Duration::from_secs(10), self.task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn a_forget_the_service_refuses_403_stays_queued_and_is_shown_in_ls() {
    let mut l = looped(vec![Err(ForgetError::Http {
        status: 403,
        body: "not registered".into(),
    })]);
    // the add's kick runs a second pass at once; then the backoff doubles from 30 s
    let first = l.retries.recv().await.unwrap();
    let second = l.retries.recv().await.unwrap();
    assert_eq!(
        (first, second),
        (Duration::from_secs(30), Duration::from_secs(60))
    );
    let u = l.fx.acct.core.ls_extras().unforgotten;
    assert_eq!(
        (u.len(), u[0].node_id.as_str(), u[0].login_url.as_str()),
        (1, l.f.node_id.as_str(), LOGIN)
    );
    let saved = std::fs::read_to_string(l.fx.home.path("forgets.json")).unwrap();
    assert!(saved.contains("\"refused\": true"), "{saved}");
    assert!(l.fx.logged("login forget bbbbbbbbbbbbbbbbbbbbbbbbbb: login service answered 403: not registered; retrying"));
    l.stop().await;
}

#[tokio::test]
async fn a_stale_refusal_is_retried_and_a_final_answer_ends_the_forget() {
    let l = looped(vec![
        Err(ForgetError::Http {
            status: 400,
            body: "{\"error\":\"stale\"}".into(),
        }),
        Ok(()),
    ]);
    until(|| l.fx.acct.admission.forgets.pending().is_empty()).await;
    let n = &l.f.node_id;
    assert_eq!(
        *l.seen.lock().unwrap(),
        vec![
            (
                format!("{n}:login service answered 400: {{\"error\":\"stale\"}}"),
                true
            ),
            (format!("{n}:"), false),
        ]
    );
    assert!(ForgetBook::load(&l.fx.home).unwrap().pending().is_empty());
    assert!(l.fx.acct.core.ls_extras().unforgotten.is_empty());
    l.stop().await;
}

#[tokio::test]
async fn a_bad_request_is_dropped_and_logged() {
    let l = looped(vec![Err(ForgetError::Http {
        status: 400,
        body: "{\"error\":\"malformed\"}".into(),
    })]);
    until(|| l.fx.acct.admission.forgets.pending().is_empty()).await;
    assert!(!l.seen.lock().unwrap()[0].1);
    assert!(l.fx.logged("login forget bbbbbbbbbbbbbbbbbbbbbbbbbb: login service answered 400:"));
    l.stop().await;
}
