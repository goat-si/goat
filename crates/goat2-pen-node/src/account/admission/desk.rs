//! The member's admission desk for kind 0x04 `account` sessions (P2-D's [`DeskPath::Account`]): the four account
//! session slots, the session itself with the daemon's answers to the protocol's questions (the assertion check, the
//! queue, the QR challenge, the sync before the decision, the push after an admit).
//!
//! Owner: lane P2-G (account), part `admission`. Ports `pen/internal/daemon/account.go:33-205` (`MaxAccountSessions`,
//! `accountRefreshTimeout`, `acctSlot`, `reserveAccount`, `releaseAccount`, `checkAssertion`, `queueRequest`,
//! `serveAccount`) and the account branch of `accept.go:130-138,189-191,233-234,250-262`.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{BoxConn, Link as _};
use goat2_pen_proto::identity::{PenIdentity, fingerprint};
use goat2_pen_proto::mesh::record::{Card, Record};
use goat2_pen_proto::mesh::view::{Member, View};
use goat2_pen_proto::strictjson::Value;
use goat2_pen_proto::wire::close_code;
use goat2_pen_store::pending::Pending;
use tokio::time::Instant;

use super::assertion::{self, binding, decode_key};
use super::pending::{DENIED, PendingStatus, sanitize_ip_region};
use super::protocol::{AccountAdmission, Claim, QueuedQr, serve_account};
use super::store::AccountStore;
use crate::account::Account;
use crate::membership::MESH_SESSION_TIMEOUT;
use crate::runtime::Core;
use crate::sessions::{Decision, Desk, Offer, Secure, Served};

/// `MaxAccountSessions`: kind 0x04 sessions at once on a member.
pub(crate) const MAX_ACCOUNT_SESSIONS: usize = 4;
/// `accountRefreshTimeout`: the bound on the sync with the other members before a Google admit is decided.
const ACCOUNT_REFRESH_TIMEOUT: Duration = Duration::from_secs(5);

/// `acctSlot`: one running kind 0x04 session; asserted ones are no longer evictable.
pub(crate) struct Slot {
    conn: BoxConn,
    pub(crate) asserted: AtomicBool,
}

/// The account session slots (Go's `d.acct` under `d.mu`).
#[derive(Default)]
pub(crate) struct Slots(Mutex<Vec<Arc<Slot>>>);

impl std::fmt::Debug for Slots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slots")
            .field("taken", &self.lock().len())
            .finish()
    }
}

impl Slots {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Arc<Slot>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `reserveAccount`: counts a session; a fifth evicts the oldest that sent no assertion (closed 4429), and with
    /// none to evict it is refused (`errCaps`, 4429).
    pub(crate) fn reserve(&self, conn: &BoxConn) -> Option<Arc<Slot>> {
        let victim = {
            let mut list = self.lock();
            let mut victim = None;
            if list.len() >= MAX_ACCOUNT_SESSIONS {
                let i = list
                    .iter()
                    .position(|s| !s.asserted.load(Ordering::SeqCst))?;
                victim = Some(list.remove(i));
            }
            let slot = Arc::new(Slot {
                conn: conn.clone(),
                asserted: AtomicBool::new(false),
            });
            list.push(Arc::clone(&slot));
            (victim, slot)
        };
        let (victim, slot) = victim;
        if let Some(v) = victim {
            tokio::spawn(async move { v.conn.close(close_code::CAPS).await });
        }
        Some(slot)
    }

    /// `releaseAccount`.
    pub(crate) fn release(&self, slot: &Arc<Slot>) {
        let mut list = self.lock();
        if let Some(i) = list.iter().position(|s| Arc::ptr_eq(s, slot)) {
            list.remove(i);
        }
    }

    /// `closeAllAccountSessions` (`account.go:2351-2362`): empties the slots under the lock, then closes each session
    /// 4401 outside it and returns (the count) only once every close completed, as Go's inline `Close`.
    pub(crate) async fn close_all(&self) -> usize {
        let slots = std::mem::take(&mut *self.lock());
        let n = slots.len();
        futures_util::future::join_all(
            slots.iter().map(|s| s.conn.close(close_code::NOT_ADMITTED)),
        )
        .await;
        n
    }

    /// How many slots are taken.
    #[cfg(test)]
    pub(crate) fn taken(&self) -> usize {
        self.lock().len()
    }
}

/// The desk's ticket: the slot reserved at message 1, released when the session (or its failed handshake) ends.
pub(crate) struct SlotTicket {
    slots: Arc<Slots>,
    pub(crate) slot: Arc<Slot>,
}

impl Drop for SlotTicket {
    fn drop(&mut self) {
        self.slots.release(&self.slot);
    }
}

/// The member's desk for `DeskPath::Account` (it holds the lane weakly: the sessions lane outlives nothing here).
pub(crate) struct AccountDesk(pub Weak<Account>);

impl Desk for AccountDesk {
    fn admit(&self, _core: &Arc<Core>, offer: &Offer<'_>) -> Decision {
        let Some(acct) = self.0.upgrade() else {
            return Decision::Refuse { code: 0 };
        };
        let slots = Arc::clone(&acct.admission.slots);
        match slots.reserve(offer.conn) {
            Some(slot) => Decision::Admit {
                psk: None,
                ticket: Some(Box::new(SlotTicket { slots, slot })),
            },
            None => Decision::Refuse {
                code: close_code::CAPS,
            },
        }
    }

    fn serve(&self, _core: Arc<Core>, served: Served) -> BoxFuture<'static, ()> {
        let acct = self.0.upgrade();
        Box::pin(async move {
            let ticket = served.ticket.and_then(|t| t.downcast::<SlotTicket>().ok());
            let Some(acct) = acct else {
                served.session.close(close_code::NOT_ADMITTED).await;
                return;
            };
            let observed = sanitize_ip_region(&served.relay);
            acct.serve_account(
                served.session,
                ticket.as_ref().map(|t| Arc::clone(&t.slot)),
                &observed,
            )
            .await;
            drop(ticket);
        })
    }
}

/// `accountAdmissions` counted while an admission runs (an outgoing join waits them out).
pub(crate) struct Counted<'a>(&'a AtomicI32);

impl<'a> Counted<'a> {
    pub(crate) fn new(n: &'a AtomicI32) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        Counted(n)
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The daemon's answers to one served session's questions (the closures of Go's `serveAccount`).
pub(crate) struct Admission<'a> {
    acct: &'a Arc<Account>,
    store: Arc<dyn AccountStore>,
    slot: Option<Arc<Slot>>,
    observed: &'a str,
    /// The joiner's Noise key, base64url.
    joiner: String,
}

impl Admission<'_> {
    /// The members but the joiner.
    fn others(&self) -> Vec<Member> {
        self.acct
            .core
            .view()
            .sorted_members()
            .into_iter()
            .filter(|m| m.noise_pub != self.joiner)
            .collect()
    }
}

impl AccountAdmission for Admission<'_> {
    fn id(&self) -> &PenIdentity {
        &self.acct.id
    }
    fn store(&self) -> &dyn AccountStore {
        self.store.as_ref()
    }
    fn now_ms(&self) -> i64 {
        self.acct.core.now_ms()
    }
    fn wait(&self) -> Duration {
        self.acct.opts.admission.account_wait
    }
    fn asserted(&self) {
        if let Some(s) = &self.slot {
            s.asserted.store(true, Ordering::SeqCst);
        }
    }
    fn check(&self, raw: &Value, v: &View) -> Result<Claim, String> {
        self.acct.check_assertion(raw, v)
    }
    fn queue(&self, card: &Card, c: &Claim) -> Result<String, String> {
        self.acct.queue_request(card, c)
    }
    fn queues_with_qr(&self) -> bool {
        true
    }
    fn queue_with_qr(&self, card: &Card, c: &Claim, device_os: &str) -> Result<QueuedQr, String> {
        self.acct
            .queue_request_with_qr(card, c, device_os, self.observed)
    }
    fn refreshes_qr(&self) -> bool {
        true
    }
    fn refresh_qr(&self, remote_noise: &str, v: &View) -> Result<QueuedQr, String> {
        self.acct.refresh_pending_qr(remote_noise, v)
    }
    fn pending_status(&self, remote_noise: &str) -> Option<Option<PendingStatus>> {
        // No acct_save here: the approvals hold it before the mesh store's lock.
        Some(self.acct.admission.pending.status(
            remote_noise,
            self.acct.shared.acct_gen.load(Ordering::SeqCst),
            self.acct.core.now_ms(),
        ))
    }
    fn denied_until(&self, raw: &Value, remote_noise: &str) -> i64 {
        match assertion::parse_assertion(raw) {
            Ok(a) if a.claims.noise_pub == remote_noise => self
                .acct
                .admission
                .pending
                .denied_until(&a.claims.sign_pub, self.acct.core.now_ms()),
            _ => 0,
        }
    }
    fn on_admit<'b>(&'b self, _admit: &'b Record) -> BoxFuture<'b, ()> {
        Box::pin(async move {
            self.acct.push_to(self.others()).await;
        })
    }
    fn refresh(&self) -> Option<BoxFuture<'_, ()>> {
        Some(Box::pin(async move {
            let _ = tokio::time::timeout(ACCOUNT_REFRESH_TIMEOUT, self.acct.push_to(self.others()))
                .await;
        }))
    }
}

impl Account {
    /// The daemon's answers for one session from the joiner whose Noise key is `joiner` (base64url).
    pub(crate) fn admission_for<'a>(
        self: &'a Arc<Self>,
        slot: Option<Arc<Slot>>,
        observed: &'a str,
        joiner: String,
    ) -> Admission<'a> {
        Admission {
            acct: self,
            store: self.mesh_store(),
            slot,
            observed,
            joiner,
        }
    }

    /// `checkAssertion`: a member's decision on an account joiner's assertion against view `v`.
    pub(crate) fn check_assertion(&self, raw: &Value, v: &View) -> Result<Claim, String> {
        if self.is_account_deleting() {
            return Err("account deletion is in progress".into());
        }
        let Some(b) = binding(v) else {
            return Err("this mesh is not bound to a Google account".into());
        };
        let a = assertion::parse_assertion(raw).map_err(|_| "malformed assertion".to_owned())?;
        let now = self.core.now_ms();
        assertion::check(&a, &b, now)?;
        let c = &a.claims;
        if v.revoked.contains_key(&c.sign_pub) {
            return Err("this key was revoked".into());
        }
        if self.admission.pending.is_denied(&c.sign_pub, now) {
            return Err(DENIED.into());
        }
        Ok(Claim {
            sign_pub: c.sign_pub.clone(),
            noise_pub: c.noise_pub.clone(),
            email: c.email.clone(),
            sub: c.sub.clone(),
            account_id: c.account_id.clone(),
            hash: a.hash(),
            kid: b.kid,
            issuer: b.login_url,
        })
    }

    /// The request a queued card and claim make (without the QR fields).
    pub(crate) fn pending_of(&self, card: &Card, c: &Claim, at: i64) -> Result<Pending, String> {
        let noise = decode_key(&card.c.noise_pub)?;
        let fp = fingerprint(&noise);
        let mut p = Pending::default();
        p.id = fp.get(..9).unwrap_or(&fp).to_owned();
        p.fingerprint = fp;
        p.name = card.c.name.clone();
        p.node_id = card.c.node_id.clone();
        p.sign_pub = card.c.sign_pub.clone();
        p.email = c.email.clone();
        p.sub = c.sub.clone();
        p.account_id = c.account_id.clone();
        p.kid = c.kid.clone();
        p.issuer = c.issuer.clone();
        p.assertion = c.hash.clone();
        p.at = at;
        p.card = Some(card.clone());
        Ok(p)
    }

    /// `queueRequest`: keeps an account join while the mesh is locked; its id.
    pub(crate) fn queue_request(&self, card: &Card, c: &Claim) -> Result<String, String> {
        let now = self.core.now_ms();
        let p = self.pending_of(card, c, now)?;
        self.admission.pending.add(p.clone(), now)?;
        self.log_queued(&p);
        self.refresh_ls_extras();
        Ok(p.id.clone())
    }

    pub(crate) fn log_queued(&self, p: &Pending) {
        self.core.log(&format!(
            "queued {} ({}, {}); approve with: goat2-pen approve '{}'",
            p.name,
            account_name(&p.email),
            p.fingerprint,
            p.fingerprint
        ));
    }

    /// `serveAccount`: one confirmed `account` session from an account joiner, bounded by the mesh session timeout.
    pub(crate) async fn serve_account(
        self: &Arc<Self>,
        sec: Arc<Secure>,
        slot: Option<Arc<Slot>>,
        observed: &str,
    ) {
        let joining = || self.hooks.membership().is_some_and(|m| m.joining_out());
        // Counted before the second look, so an outgoing join that starts meanwhile waits for this session.
        if joining() {
            sec.close(close_code::NOT_ADMITTED).await;
            return;
        }
        let _counted = Counted::new(&self.shared.admissions);
        if joining() {
            sec.close(close_code::NOT_ADMITTED).await;
            return;
        }
        let deadline = Instant::now() + MESH_SESSION_TIMEOUT;
        let a = self.admission_for(slot, observed, sec.remote_b64());
        match serve_account(sec.as_ref(), sec.remote_static(), &a, deadline).await {
            Err(e) => self.core.log(&format!("account join: {e}")),
            Ok(res) => {
                if let Some(m) = res.admitted {
                    let account = account_name(&m.email);
                    self.core.log(&format!(
                        "admitted {} ({}) via {account}",
                        m.name, m.node_id
                    ));
                    sec.close(close_code::NORMAL).await;
                }
            }
        }
    }
}

/// Names an account in the log by its email, which it may not share (Sign in with Apple; Go `accountName`).
fn account_name(email: &str) -> String {
    if email.is_empty() {
        return "an account without an email".into();
    }
    format!("Google {email}")
}
