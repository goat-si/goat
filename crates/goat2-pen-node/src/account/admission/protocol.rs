//! The member's side of a confirmed kind 0x04 session (contract "Account join"): an account joiner's assertion is
//! checked against the mesh's binding, then the joiner is admitted via Google (an unlocked mesh), queued for approval
//! (a locked one), or refused; a `check` asks whether the records the joiner holds already make it a member, and a
//! `refresh-qr` rotates a queued joiner's QR challenge.
//!
//! Owner: lane P2-G (account), part `admission`. Ports `pen/internal/mesh/account.go:17-325` (`AccountWait`, `Claim`,
//! `QueuedQR`, `AccountAdmission`, `AccountResult`, `readWithin`, `ServeAccount`, `AdmitAccount`),
//! `pen/internal/mesh/check.go:11-103` (`serveCheck`, `admittedCleanly`) and `refuse` / `refuseNotMember` of
//! `pen/internal/mesh/join.go:147-167`.

use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::Link;
use goat2_pen_proto::identity::{PenIdentity, fill_random};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::mesh::record::{
    Card, NO_EMAIL, NONCE_BYTES, Record, RecordFields, TYPE_ADMIT, VIA_GOOGLE,
};
use goat2_pen_proto::mesh::set::{ERR_FULL, ERR_NOT_MEMBER, RecordSet};
use goat2_pen_proto::mesh::sync::{VERSION, VERSION_SHARED, take};
use goat2_pen_proto::mesh::view::{Member, View};
use goat2_pen_proto::strictjson::Value;
use goat2_pen_proto::wire::close_code;
use tokio::time::Instant;

use super::pending::{DENIED, PendingStatus};
use super::store::{AccountStore, Lines, StoreError, is_member};
use crate::membership::{NOT_MEMBER_REASON, SessionError};

/// `AccountWait`: the bound on the wait for an account joiner's assertion and for its card.
pub(crate) const ACCOUNT_WAIT: Duration = Duration::from_secs(10);

/// `Claim`: what a member's check of an assertion yields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Claim {
    pub sign_pub: String,
    pub noise_pub: String,
    pub email: String,
    /// The assertion's provider account subject.
    pub sub: String,
    /// The canonical account id when the assertion carries one.
    pub account_id: String,
    /// Base64url SHA-256 of the assertion body.
    pub hash: String,
    /// The login key the assertion was checked against.
    pub kid: String,
    /// The login service URL the assertion was checked against.
    pub issuer: String,
}

/// `QueuedQR`: the short-lived QR challenge a locked mesh mints when it queues or refreshes a request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct QueuedQr {
    pub id: String,
    pub qr_request_id: String,
    pub qr_challenge: String,
    pub qr_expires_at: i64,
    pub qr_approver_node_id: String,
    pub qr_verify_code: String,
}

/// `AccountAdmission`: what a member needs to serve one account join. Go's optional closures are the methods with
/// defaults (`QueueWithQR` and `RefreshQR` unset, `Asserted`, `OnAdmit` and `Refresh` doing nothing).
pub(crate) trait AccountAdmission: Send + Sync {
    /// The member's identity.
    fn id(&self) -> &PenIdentity;
    /// Its mesh.
    fn store(&self) -> &dyn AccountStore;
    /// `Now`, Unix ms.
    fn now_ms(&self) -> i64;
    /// `Wait`: the assertion and card waits ([`ACCOUNT_WAIT`] when zero).
    fn wait(&self) -> Duration {
        ACCOUNT_WAIT
    }
    /// `Asserted`: runs once the assertion (or a QR refresh) arrived.
    fn asserted(&self) {}
    /// `Check`: the decision on the assertion against view `v`; an error is the refusal reason.
    fn check(&self, raw: &Value, v: &View) -> Result<Claim, String>;
    /// `Queue`: keeps a request while the mesh is locked; its id.
    fn queue(&self, card: &Card, c: &Claim) -> Result<String, String>;
    /// Whether `QueueWithQR` is set (it then replaces `Queue`).
    fn queues_with_qr(&self) -> bool {
        false
    }
    /// `QueueWithQR`: queues and mints a QR challenge and a 6-digit verify code for the joining machine only.
    fn queue_with_qr(
        &self,
        _card: &Card,
        _c: &Claim,
        _device_os: &str,
    ) -> Result<QueuedQr, String> {
        Err("qr queue not supported".into())
    }
    /// Whether `RefreshQR` is set.
    fn refreshes_qr(&self) -> bool {
        false
    }
    /// `RefreshQR`: rotates the QR challenge of the pending joiner whose Noise key is `remote_noise`.
    fn refresh_qr(&self, _remote_noise: &str, _v: &View) -> Result<QueuedQr, String> {
        Err("qr refresh not supported".into())
    }
    /// `PendingStatus`: what the machine whose Noise key is `remote_noise` may learn about its own request; the outer
    /// `None` when unset, the inner one when this member holds nothing of it.
    fn pending_status(&self, _remote_noise: &str) -> Option<Option<PendingStatus>> {
        None
    }
    /// When the denial of the key that `raw`, an assertion [`Self::check`] refused as denied, names ends; 0 unless the
    /// assertion's Noise key is `remote_noise` (Go's `*mesh.DeniedError`).
    fn denied_until(&self, _raw: &Value, _remote_noise: &str) -> i64 {
        0
    }
    /// `OnAdmit`: called with the admit record after it is stored.
    fn on_admit<'a>(&'a self, _admit: &'a Record) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
    /// `Refresh`: syncs with the other reachable members before the decision (none when unset).
    fn refresh(&self) -> Option<BoxFuture<'_, ()>> {
        None
    }
}

/// `AccountResult`: how a member served an account join.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AccountResult {
    pub admitted: Option<Member>,
    pub queued_id: String,
}

/// `refuse`: a refusal line, then 4401; the error `join refused: <reason>`.
pub(crate) async fn refuse(c: &Lines<'_>, reason: &str) -> SessionError {
    let _ = c
        .write(&Msg {
            t: "refused".into(),
            reason: reason.into(),
            ..Msg::default()
        })
        .await;
    c.link.close(close_code::NOT_ADMITTED).await;
    SessionError::other(format!("join refused: {reason}"))
}

/// `refuseChecked`: refuses with `check`'s text. A denial's end time goes along only when the session holds the key the
/// verified assertion names, so nobody learns another machine's denial with a copied assertion.
async fn refuse_checked(
    c: &Lines<'_>,
    a: &dyn AccountAdmission,
    assertion: &Value,
    remote_b64: &str,
    reason: &str,
) -> SessionError {
    let until = if reason == DENIED {
        a.denied_until(assertion, remote_b64)
    } else {
        0
    };
    if until == 0 {
        return refuse(c, reason).await;
    }
    let _ = c
        .write(&Msg {
            t: "refused".into(),
            reason: reason.into(),
            denied_until_ms: until,
            ..Msg::default()
        })
        .await;
    c.link.close(close_code::NOT_ADMITTED).await;
    SessionError::other(format!("join refused: {reason}"))
}

/// `refuseNotMember`.
pub(crate) async fn refuse_not_member(c: &Lines<'_>) -> SessionError {
    let _ = c
        .write(&Msg {
            t: "refused".into(),
            reason: NOT_MEMBER_REASON.into(),
            not_member: true,
            ..Msg::default()
        })
        .await;
    c.link.close(close_code::NOT_ADMITTED).await;
    SessionError::other(format!("join refused: {NOT_MEMBER_REASON}"))
}

/// `randomNonce`.
fn random_nonce() -> Result<String, SessionError> {
    let mut b = [0u8; NONCE_BYTES];
    fill_random(&mut b).map_err(|e| SessionError::other(e.to_string()))?;
    Ok(b64::encode(&b))
}

/// `readWithin`: one line within `wait`; a peer that sends nothing in time is closed 4408 (the session's own deadline
/// passing first is its context error).
async fn read_within(c: &mut Lines<'_>, wait: Duration) -> Result<Msg, SessionError> {
    let until = (Instant::now() + wait).min(c.deadline);
    match c.read_until(until).await {
        Some(r) => r,
        None if until < c.deadline => Err(c.close(close_code::TIMEOUT).await),
        None => Err(SessionError::other(super::store::DEADLINE)),
    }
}

fn self_name(a: &dyn AccountAdmission, v: &View) -> String {
    v.members
        .get(&a.id().sign_pub_b64())
        .map(|m| m.name.clone())
        .unwrap_or_default()
}

fn qr_line(t: &str, name: String, qr: &QueuedQr) -> Msg {
    Msg {
        t: t.into(),
        id: qr.id.clone(),
        member: name,
        qr_request_id: qr.qr_request_id.clone(),
        qr_challenge: qr.qr_challenge.clone(),
        qr_expires_at: qr.qr_expires_at,
        qr_approver_node_id: qr.qr_approver_node_id.clone(),
        qr_verify_code: qr.qr_verify_code.clone(),
        ..Msg::default()
    }
}

/// `ServeAccount`: the member side of a confirmed kind 0x04 session from `remote` (its Noise static key); every read
/// ends at `deadline` (the session's context).
pub(crate) async fn serve_account(
    link: &dyn Link,
    remote: &[u8; 32],
    a: &dyn AccountAdmission,
    deadline: Instant,
) -> Result<AccountResult, SessionError> {
    let mut c = Lines::new(link, deadline);
    let wait = if a.wait().is_zero() {
        ACCOUNT_WAIT
    } else {
        a.wait()
    };
    let remote_b64 = b64::encode(remote);
    let m = read_within(&mut c, wait).await?;
    if m.t == "check"
        && let Some(assertion) = &m.assertion
    {
        a.asserted();
        serve_check(&mut c, &remote_b64, a, assertion).await?;
        return Ok(AccountResult::default());
    }
    if m.t == "refresh-qr" {
        if !a.refreshes_qr() {
            return Err(refuse(&c, "qr refresh not supported").await);
        }
        if !is_member(a.store(), a.id()) {
            return Err(refuse_not_member(&c).await);
        }
        a.asserted();
        let (mut qr, mut name) = (QueuedQr::default(), String::new());
        let res = a.store().do_as_member(a.id(), &mut |v| {
            name = self_name(a, v);
            qr = a.refresh_qr(&remote_b64, v)?;
            Ok(())
        });
        match res {
            Err(StoreError::NotMember) => return Err(refuse_not_member(&c).await),
            Err(e) => return Err(refuse(&c, &e.to_string()).await),
            Ok(()) => {}
        }
        c.write(&qr_line("qr-refreshed", name, &qr)).await?;
        link.close(close_code::NORMAL).await;
        return Ok(AccountResult {
            admitted: None,
            queued_id: qr.id,
        });
    }
    if m.t == "check-pending" {
        // Answered from the session's authenticated key alone. It does not count as asserted, so it holds no place
        // among the sessions that did present an assertion.
        let Some(status) = a.pending_status(&remote_b64) else {
            return Err(refuse(&c, "expected an assertion").await);
        };
        if !is_member(a.store(), a.id()) {
            return Err(refuse_not_member(&c).await);
        }
        let mut answer = Msg {
            t: "pending-status".into(),
            ..Msg::default()
        };
        match status {
            None => return Err(refuse(&c, "no pending join request for this device").await),
            Some(PendingStatus::Queued { qr_stale }) => {
                answer.status = "queued".into();
                answer.qr_stale = qr_stale;
            }
            Some(PendingStatus::Denied { until_ms }) => {
                answer.status = "denied".into();
                answer.denied_until_ms = until_ms;
            }
        }
        c.write(&answer).await?;
        link.close(close_code::NORMAL).await;
        return Ok(AccountResult::default());
    }
    let Some(assertion) = m.assertion.clone().filter(|_| m.t == "assertion") else {
        return Err(refuse(&c, "expected an assertion").await);
    };
    let device_os = m.device_os;
    // A machine that is not a member (revoked, or its admit never took effect) admits nobody; it still answers the
    // check above, which only reads its records. Checked again after the refresh.
    if !is_member(a.store(), a.id()) {
        return Err(refuse_not_member(&c).await);
    }
    a.asserted();
    let claim = match a.check(&assertion, &a.store().view()) {
        Ok(cl) => cl,
        Err(e) => return Err(refuse_checked(&c, a, &assertion, &remote_b64, &e).await),
    };
    if claim.noise_pub != remote_b64 {
        return Err(refuse(&c, "the assertion is not for this session's key").await);
    }
    let nonce = random_nonce()?;
    let me = a.id().node_id();
    let mesh_id = a.store().mesh_id();
    c.write(&Msg {
        t: "offer".into(),
        mesh: mesh_id.clone(),
        inviter: me.clone(),
        nonce: nonce.clone(),
        ..Msg::default()
    })
    .await?;
    let m = read_within(&mut c, wait).await?;
    let Some(mut card) = m.card.filter(|_| m.t == "card") else {
        return Err(refuse(&c, "expected a card").await);
    };
    if let Err(e) = card.verify(a.store().channel()) {
        return Err(refuse(&c, &e.0).await);
    }
    let cb = card.c.clone();
    if cb.mesh != mesh_id || cb.inviter != me || cb.nonce != nonce {
        return Err(refuse(&c, "card does not answer this offer").await);
    }
    if cb.sign_pub != claim.sign_pub || cb.noise_pub != claim.noise_pub {
        return Err(refuse(&c, "the card's keys are not the assertion's").await);
    }
    // The binding may have changed while the card was on its way, or elsewhere while this member was away: sync,
    // then decide on one view taken now.
    if let Some(r) = a.refresh() {
        r.await;
    }
    let v = a.store().view();
    let claim = match a.check(&assertion, &v) {
        Ok(cl) => cl,
        Err(e) => return Err(refuse_checked(&c, a, &assertion, &remote_b64, &e).await),
    };
    let taken = |v: &View| {
        v.members.values().any(|x| {
            x.sign_pub == cb.sign_pub || x.noise_pub == cb.noise_pub || x.node_id == cb.node_id
        })
    };
    if v.revoked.contains_key(&cb.sign_pub) {
        return Err(refuse(&c, "this key was revoked").await);
    }
    if taken(&v) {
        return Err(refuse(&c, "already a member").await);
    }
    if v.locked {
        return queue(&c, a, &card, &assertion, &device_os, &remote_b64).await;
    }
    // The decision is made again on the view under the store's lock, with the signature: a lock, unbind or rebind
    // merged since the look above takes effect.
    let mut decide = |v: &View| -> Result<(), String> {
        a.check(&assertion, v)?;
        if v.revoked.contains_key(&cb.sign_pub) {
            return Err("this key was revoked".into());
        }
        if taken(v) {
            return Err("already a member".into());
        }
        if v.locked {
            return Err(LOCKED_NOW.into());
        }
        Ok(())
    };
    let admitted = admit_account(
        a.id(),
        a.store(),
        &card,
        &claim,
        a.now_ms(),
        Some(&mut decide),
    );
    let admitted = match admitted {
        Ok(x) => x,
        Err(AdmitError::Refused(e)) if e == LOCKED_NOW => {
            return queue(&c, a, &card, &assertion, &device_os, &remote_b64).await;
        }
        Err(AdmitError::NotMember) => return Err(refuse_not_member(&c).await),
        Err(e) => {
            return Err(refuse_checked(&c, a, &assertion, &remote_b64, &e.to_string()).await);
        }
    };
    a.on_admit(&admitted.admit).await;
    c.write_records(&a.store().records()).await?;
    c.write(&Msg {
        t: "done".into(),
        mesh: a.store().mesh_id(),
        ..Msg::default()
    })
    .await?;
    Ok(AccountResult {
        admitted: Some(admitted.member),
        queued_id: String::new(),
    })
}

/// `errLockedNow`: the mesh was locked between the first look and the signature; the request goes to the queue.
const LOCKED_NOW: &str = "mesh: locked";

/// The locked path of `ServeAccount` (its `queue` closure): the request kept under the store's lock, then `queued`.
async fn queue(
    c: &Lines<'_>,
    a: &dyn AccountAdmission,
    card: &Card,
    assertion: &Value,
    device_os: &str,
    remote_b64: &str,
) -> Result<AccountResult, SessionError> {
    let (mut qr, mut name) = (QueuedQr::default(), String::new());
    let res = a.store().do_as_member(a.id(), &mut |v| {
        let claim = a.check(assertion, v)?;
        name = self_name(a, v);
        if a.queues_with_qr() {
            qr = a.queue_with_qr(card, &claim, device_os)?;
            return Ok(());
        }
        qr = QueuedQr {
            id: a.queue(card, &claim)?,
            ..QueuedQr::default()
        };
        Ok(())
    });
    match res {
        Err(StoreError::NotMember) => return Err(refuse_not_member(c).await),
        Err(e) => return Err(refuse_checked(c, a, assertion, remote_b64, &e.to_string()).await),
        Ok(()) => {}
    }
    c.write(&qr_line("queued", name, &qr)).await?;
    c.link.close(close_code::NORMAL).await;
    Ok(AccountResult {
        admitted: None,
        queued_id: qr.id,
    })
}

/// `serveCheck` (`check.go:16-71`): a joiner this member refused on kind 0x01 asks whether the records it holds make it
/// a member here. Its records are merged into a scratch copy of this member's set; this member's records are sent only
/// if they make the joiner a member through admits none of which this member's own view counts as revoked, else 4401.
/// Nothing the joiner sent is stored.
async fn serve_check(
    c: &mut Lines<'_>,
    remote_b64: &str,
    a: &dyn AccountAdmission,
    assertion: &Value,
) -> Result<(), SessionError> {
    let s = a.store();
    let claim = match a.check(assertion, &s.view()) {
        Ok(cl) => cl,
        Err(e) => return Err(refuse(c, &e).await),
    };
    if claim.noise_pub != remote_b64 {
        return Err(refuse(c, "the assertion is not for this session's key").await);
    }
    let mut scratch = RecordSet::new(s.channel(), &s.mesh_id());
    // `announce(a.Store, Version)`: a set of the shared epoch announces its epoch whatever this node runs.
    let pen = if s.shares() { VERSION_SHARED } else { VERSION }.to_owned();
    c.write(&Msg {
        t: "hello".into(),
        pen,
        have: Some(s.hashes()),
        ..Msg::default()
    })
    .await?;
    scratch.uncapped = true;
    let merged = scratch.merge(&s.records());
    scratch.uncapped = false;
    if merged.full {
        return Err(SessionError::other(ERR_FULL));
    }
    let (mut have, mut got_hello, mut received) = (Vec::new(), false, 0usize);
    loop {
        let m = c.read().await?;
        match m.t.as_str() {
            "hello" => {
                if got_hello {
                    return Err(c.close(close_code::CRYPTO).await);
                }
                got_hello = true;
                have = m.have.unwrap_or_default();
            }
            "records" => {
                if let Err(w) = take(&mut scratch, &m, &mut received, |_| true) {
                    return Err(c.close(w.0).await);
                }
            }
            "done" => {
                if !got_hello {
                    return Err(c.close(close_code::CRYPTO).await);
                }
                if !admitted_cleanly(scratch.view(), &s.view(), &claim.sign_pub) {
                    return Err(refuse(
                        c,
                        "with the records it holds this machine is still not a member here",
                    )
                    .await);
                }
                c.write_records(&s.missing_from(&have)).await?;
                c.write(&Msg {
                    t: "done".into(),
                    ..Msg::default()
                })
                .await?;
                c.link.close(close_code::NORMAL).await;
                return Ok(());
            }
            _ => {}
        }
    }
}

/// `admittedCleanly` (`check.go:73-103`): whether `k` is a member of `v` admitted through keys `own` trusts. Walking
/// from `k` toward the founder through the admits in `v`, it accepts at the first key `own` counts as a member and
/// refuses at the first key `own` revoked; keys `own` never heard of are walked through.
pub(crate) fn admitted_cleanly(v: &View, own: &View, k: &str) -> bool {
    let Some(mut m) = v.members.get(k) else {
        return false;
    };
    for _ in 0..v.members.len() + v.revoked.len() + 1 {
        let key = &m.sign_pub;
        if own.members.contains_key(key) {
            return true;
        }
        if own.revoked.contains_key(key) || m.admitted_by.is_empty() {
            return false;
        }
        match v
            .members
            .get(&m.admitted_by)
            .or_else(|| v.revoked.get(&m.admitted_by))
        {
            Some(next) => m = next,
            None => return false,
        }
    }
    false
}

/// `AdmitAccount`'s `decide`: a refusal on the view under the store's lock, before the signature.
pub(crate) type Decide<'a> = &'a mut dyn FnMut(&View) -> Result<(), String>;

/// `admitted`: the member an admit made, and the admit.
#[derive(Debug, Clone)]
pub(crate) struct Admitted {
    pub member: Member,
    pub admit: Record,
}

/// Why `AdmitAccount` signed nothing (or nothing that counts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AdmitError {
    /// `ErrNotMember`.
    NotMember,
    /// `decide`'s error, as it is.
    Refused(String),
    /// `could not sign the admit: ...` or `admit had no effect`.
    Failed(String),
}

impl std::fmt::Display for AdmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdmitError::NotMember => f.write_str(ERR_NOT_MEMBER),
            AdmitError::Refused(e) | AdmitError::Failed(e) => f.write_str(e),
        }
    }
}

/// `AdmitAccount` (`account.go:300-325`): signs an admit via google for `card` and checks it made the subject a member.
/// `decide` runs on the view under the store's lock right before the signature; its error stops it.
pub(crate) fn admit_account(
    id: &PenIdentity,
    s: &dyn AccountStore,
    card: &Card,
    c: &Claim,
    now_ms: i64,
    decide: Option<Decide<'_>>,
) -> Result<Admitted, AdmitError> {
    let f = RecordFields {
        card: Some(card.clone()),
        via: VIA_GOOGLE.into(),
        email: if c.email.is_empty() {
            NO_EMAIL.into()
        } else {
            c.email.clone()
        },
        assertion: c.hash.clone(),
        ..RecordFields::default()
    };
    let mut none = |_: &View| Ok(());
    let before: &mut dyn FnMut(&View) -> Result<(), String> = match decide {
        Some(d) => d,
        None => &mut none,
    };
    let admit = match s.append_as_member(id, TYPE_ADMIT, now_ms, &f, before) {
        Ok(r) => r,
        Err(StoreError::Refused(e)) => return Err(AdmitError::Refused(e)),
        Err(StoreError::NotMember) => return Err(AdmitError::NotMember),
        Err(StoreError::Failed(e)) => {
            return Err(AdmitError::Failed(format!("could not sign the admit: {e}")));
        }
    };
    match s.view().members.get(&card.c.sign_pub) {
        Some(m) => Ok(Admitted {
            member: m.clone(),
            admit,
        }),
        None => Err(AdmitError::Failed("admit had no effect".into())),
    }
}
