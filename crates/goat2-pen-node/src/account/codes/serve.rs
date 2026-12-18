//! The member's side of a code join: P2-D's desk for kind 0x01 `join-code` sessions. Admission reserves the request
//! (`reserveCodeJoin`); the confirmed session then waits for the joiner's hello (within the hello timeout), shows the
//! request with its code, waits for the person's answer here and the joiner's confirm there, and only then makes a
//! bound invite for exactly that machine (one minute) and serves the ordinary join over the same session.
//!
//! Ports `pen/internal/daemon/codejoin.go:314-462` (`serveCodeJoin`) and the code join cases of `accept.go:98-154`
//! (the reservation in the admit closure, `removeCodeJoin` once the session ends).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::{Arc, Weak};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{Link, close_code};
use goat2_pen_proto::identity::{decode_b64url, encode_b64url};
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::noise::{pair_code, pair_sas};
use tokio::time::Instant;

use super::bound::{create_bound, subject_of};
use super::joins::{Hello, Refused, Reservation};
use super::lines::{CodeMessage, Lines, code_read};
use super::{bound, rendezvous, seams};
use crate::account::Account;
use crate::runtime::Core;
use crate::sessions::{Decision, Desk, Offer, Served, Ticket};

/// How often each side tells the other it still waits (`codejoin.go:386,652`).
pub(crate) const WAIT_EVERY: Duration = Duration::from_secs(30);
/// The bound invite a code join is served under lives this long (`codejoin.go:444`).
pub(crate) const INVITE_LIFE_MS: i64 = 60_000;

/// The desk.
pub(crate) struct CodeJoinDesk(pub(crate) Weak<Account>);

/// What admission reserved, released when the session ends or its handshake fails (Go's deferred `removeCodeJoin`).
struct Held {
    acct: Weak<Account>,
    res: Option<Reservation>,
}

impl Drop for Held {
    fn drop(&mut self) {
        if let (Some(acct), Some(res)) = (self.acct.upgrade(), self.res.as_ref()) {
            acct.codes.joins.remove(&res.id, res.seq);
        }
    }
}

impl Desk for CodeJoinDesk {
    fn admit(&self, _core: &Arc<Core>, offer: &Offer<'_>) -> Decision {
        let Some(acct) = self.0.upgrade() else {
            return Decision::Refuse { code: 0 };
        };
        let name = offer.payload.name.as_deref().unwrap_or_default();
        let path_ok = rendezvous::code_join_path_ok(&acct, offer.conn);
        match acct.reserve_code_join(offer.remote, name, path_ok, offer.conn) {
            Ok(res) => Decision::Admit {
                psk: None,
                ticket: Some(Box::new(Held {
                    acct: Arc::downgrade(&acct),
                    res: Some(res),
                }) as Ticket),
            },
            Err(Refused::NotAdmitted) => Decision::Refuse { code: 0 },
            Err(Refused::Caps) => Decision::Refuse {
                code: close_code::CAPS,
            },
        }
    }

    fn serve(&self, _core: Arc<Core>, served: Served) -> BoxFuture<'static, ()> {
        let acct = self.0.upgrade();
        Box::pin(async move {
            let Served {
                session, ticket, ..
            } = served;
            let held = ticket.and_then(|t| t.downcast::<Held>().ok());
            match (acct, held) {
                (Some(acct), Some(mut held)) => {
                    if let Some(res) = held.res.as_mut() {
                        serve_code_join(&acct, Arc::clone(&session), res).await;
                    }
                    // the request goes once the session is done (removeCodeJoin)
                    drop(held);
                }
                _ => session.close(close_code::NOT_ADMITTED).await,
            }
            session.close(close_code::NORMAL).await;
        })
    }
}

/// Writes `refused` with `reason` and closes 4401.
async fn refuse(link: &Arc<dyn Link>, reason: &str) {
    let lines = Lines::new(Arc::clone(link));
    let _ = lines
        .write(&Msg {
            t: "refused".into(),
            reason: reason.into(),
            ..Msg::default()
        })
        .await;
    link.close(close_code::NOT_ADMITTED).await;
}

/// `serveCodeJoin`.
async fn serve_code_join(
    acct: &Arc<Account>,
    sec: Arc<crate::sessions::Secure>,
    res: &mut Reservation,
) {
    let ttl = non_zero(acct.opts.codes.code_join_ttl, super::DEFAULT_CODE_JOIN_TTL);
    let deadline = Instant::now() + ttl;
    let expires_at = acct.core.now_ms() + i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX);
    let link: Arc<dyn Link> = Arc::clone(&sec) as Arc<dyn Link>;
    let (mut incoming, reader) = code_read(Arc::clone(&link));
    struct Abort(tokio::task::JoinHandle<()>);
    impl Drop for Abort {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let mut reader = Abort(reader);
    let mut stop = acct.core.stop_signal();
    let hello_timeout = non_zero(
        acct.opts.codes.code_join_hello_timeout,
        super::DEFAULT_CODE_JOIN_HELLO_TIMEOUT,
    );
    let hello_at = (hello_timeout < ttl).then(|| Instant::now() + hello_timeout);
    let hello_wait = async move {
        match hello_at {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    };
    let first: CodeMessage = tokio::select! {
        m = incoming.recv() => m.unwrap_or_else(|| Err("closed".into())),
        () = tokio::time::sleep_until(deadline) => return refuse(&link, "expired").await,
        _ = stop.stopped() => return refuse(&link, "expired").await,
        () = hello_wait => return link.close(close_code::TIMEOUT).await,
    };
    let Ok(first) = first else {
        return;
    };
    let canonical = decode_b64url(&first.sign_pub)
        .is_ok_and(|b| b.len() == 32 && encode_b64url(&b) == first.sign_pub);
    if first.t != "hello" || !canonical {
        return link.close(close_code::CRYPTO).await;
    }
    let code = pair_code(&pair_sas(sec.handshake_hash()));
    let hello = Hello {
        sign: &first.sign_pub,
        code,
        expires_at,
    };
    // The book and its sweep epoch before the request is shown to the person (review rounds 3 and 4): the bound invite
    // below is refused at its publication when a deletion's sweep ran since, also one that ran while both sides
    // confirmed (`create_bound`; Go samples after the confirmations, `codejoin.go:429-444`).
    let live = seams::invite_book(acct);
    let since = live.as_ref().map_or(0, |b| b.epoch());
    if acct.is_account_deleting() {
        return link.close(close_code::NOT_ADMITTED).await;
    }
    if !acct.codes.joins.ready(&res.id, res.seq, hello) {
        return link.close(close_code::CAPS).await;
    }
    let mut ticker = tokio::time::interval_at(Instant::now() + WAIT_EVERY, WAIT_EVERY);
    let (mut accepted, mut confirmed) = (false, false);
    let lines = Lines::new(Arc::clone(&link));
    while !accepted || !confirmed {
        tokio::select! {
            a = &mut res.answer, if !accepted => {
                if !a.unwrap_or(false) {
                    return refuse(&link, "declined").await;
                }
                accepted = true;
            }
            m = incoming.recv() => {
                let Some(Ok(m)) = m else {
                    return;
                };
                if m.t == "wait" {
                    continue;
                }
                if m.t != "confirm" || confirmed {
                    return link.close(close_code::CRYPTO).await;
                }
                confirmed = true;
                acct.codes.joins.confirmed(&res.id, res.seq);
            }
            _ = ticker.tick() => {
                if lines.write(&Msg { t: "wait".into(), ..Msg::default() }).await.is_err() {
                    return;
                }
            }
            () = tokio::time::sleep_until(deadline) => return refuse(&link, "expired").await,
            _ = stop.stopped() => return refuse(&link, "expired").await,
        }
    }
    if Instant::now() >= deadline || stop.is_stopped() {
        return refuse(&link, "expired").await;
    }
    if acct.is_account_deleting() {
        return link.close(close_code::NOT_ADMITTED).await;
    }
    // stop the reader and wait for it; a line it already queued must be a wait (or the stop itself)
    reader.0.abort();
    let _ = (&mut reader.0).await;
    if let Ok(m) = incoming.try_recv()
        && !matches!(m, Ok(ref m) if m.t == "wait")
    {
        return link.close(close_code::CRYPTO).await;
    }
    let Some(sign) = acct.codes.joins.sign_of(&res.id, res.seq) else {
        return link.close(close_code::NOT_ADMITTED).await;
    };
    let name = sec.payload().name.clone().unwrap_or_default();
    let made = live.and_then(|book| {
        let sub = subject_of(&sign, sec.remote_static(), &name);
        let at = acct.core.now_ms() + INVITE_LIFE_MS;
        create_bound(acct, book.as_ref(), sub, "", at, None, since).map(|inv| (book, inv))
    });
    let Ok((book, inv)) = made else {
        return link.close(close_code::NOT_ADMITTED).await;
    };
    // the invite is cancelled and forgotten however the join ends
    struct Settle<'a>(&'a Account, Arc<dyn super::port::BoundBook>, String);
    impl Drop for Settle<'_> {
        fn drop(&mut self) {
            if let Err(e) = bound::cancel(self.0, self.1.as_ref(), &self.2, "") {
                self.0.core.log(&format!("code join invite cancel: {e}"));
            }
            if let Err(e) = bound::ack(self.0, self.1.as_ref(), &self.2, "") {
                self.0.core.log(&format!("code join invite ack: {e}"));
            }
        }
    }
    let _settle = Settle(acct, book, inv.id.clone());
    if lines
        .write(&Msg {
            t: "go".into(),
            ..Msg::default()
        })
        .await
        .is_err()
    {
        return;
    }
    let Some(m) = acct.hooks().membership().cloned() else {
        return link.close(close_code::NOT_ADMITTED).await;
    };
    if acct.is_account_deleting() {
        return link.close(close_code::NOT_ADMITTED).await;
    }
    m.serve_join(sec.as_ref(), sec.remote_static(), &inv.id)
        .await;
}

fn non_zero(d: Duration, default: Duration) -> Duration {
    if d.is_zero() { default } else { d }
}
