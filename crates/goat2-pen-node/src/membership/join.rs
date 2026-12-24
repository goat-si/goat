//! Joining by token and serving a join: the joiner's session (Go's `mesh.Join` and `CheckJoined`), the inviter's
//! (`mesh.ServeJoin` and `serveJoin`, the entry the sessions lane calls for an admitted kind 0x03 `join` stream), the
//! `join` and `adopt` ops' work and the replacement both end in (`replaceMesh`).
//!
//! A served join burns the invite and signs the admit in one commit of the single writer, after checking that this
//! node is still a member (Go holds the store's lock across the check, the burn and the signature). A join, an adopt
//! or the account lane's code and account joins replace the mesh through [`Core::replace_mesh`]: the D7a check judges
//! the new set first unless the daemon honours account state (an account binding or a lock then fails the node closed
//! and commits nothing), and only a saved replacement takes effect, so a failed save leaves the old mesh, its view and
//! its sessions as they were. A replacement that took effect runs the account lane's fence
//! ([`super::AccountHooks::replace_mesh`]). The admission lock keeps a served join and a replacement apart; an
//! outgoing join refuses served joins while it runs (the joining-out flag) and first waits for account admissions.
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/mesh/join.go:136-344`, `pen/internal/daemon/ops.go:189-352`
//! (`join`, `adopt`, `replaceMesh`), `push.go:273-323` (`Join`, `joinError`), `accept.go:310-381` (`serveJoin`,
//! `tellWaiter`) and the join case of `accept.go:45-80` (`admit`: the PSK of a live invite).

use std::sync::Arc;

use goat2_pen_net::conn::Link;
use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::identity::{fill_random, valid_node_id, valid_node_name};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::mesh::record::{Card, NONCE_BYTES, Record, RecordFields, TYPE_ADMIT};
use goat2_pen_proto::mesh::set::{ERR_NOT_MEMBER, MAX_RECORDS, from_join};
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_proto::noise::join_psk;
use goat2_pen_proto::tokens::invite::InviteToken;
use goat2_pen_proto::wire::close_code;
use goat2_pen_store::mesh_file::{JOINED_FILE, MeshFile};
use goat2_pen_store::offers::OFFERS_FILE;
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::account::TakenJoin;
use super::book::InviteBook;
use super::lines::{Lines, MeshLink, SessionError};
use super::node::{JoinOutcome, MESH_SESSION_TIMEOUT, Membership};
use crate::runtime::{Live, LiveKey};

/// Go's `NotMemberReason`.
pub const NOT_MEMBER_REASON: &str = "this machine is not a member of the mesh";

/// How a join failed: the inviter's refusal, or the session's error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinError {
    Refused {
        reason: String,
        not_member: bool,
        /// When a member's denial of this machine ends (Unix ms), 0 when the member did not say.
        denied_until_ms: i64,
    },
    /// `*mesh.MismatchError`: an answer that breaks the join protocol or names another mesh. Asking again cannot help.
    Mismatch(String),
    Session(SessionError),
}

impl From<SessionError> for JoinError {
    fn from(e: SessionError) -> Self {
        JoinError::Session(e)
    }
}

/// `joinError`: the text a failed join prints.
pub fn join_error(e: &JoinError) -> String {
    match e {
        JoinError::Refused { not_member: true, .. } => "the inviting machine is no longer a member of its mesh, so it cannot add this one; the invite was not used. Ask a current member for a new invite".into(),
        JoinError::Refused { reason, .. } => format!("join refused: {reason}"),
        JoinError::Mismatch(why) => format!("account join: {why}"),
        JoinError::Session(s) => match s.code {
            close_code::OFFLINE => "the inviting node is offline (4404)".into(),
            close_code::NOT_ADMITTED => "the invite is unknown, expired or already used (4401)".into(),
            close_code::CRYPTO => "handshake failed; the token does not match the inviting node (4400)".into(),
            _ => s.msg.clone(),
        },
    }
}

fn nonce() -> Result<String, String> {
    let mut b = [0u8; NONCE_BYTES];
    fill_random(&mut b).map_err(|e| e.to_string())?;
    Ok(b64::encode(&b))
}

/// `mesh.Join`: the joiner's side after a confirmed kind 0x03 session; the mesh id and the records sent. `stop` is
/// asked right before the card goes out (the card is what lets the inviter sign the admit, `mesh/join.go:215-219`):
/// its answer, when it has one, ends the join with that text and no card is sent.
pub(crate) async fn join_session(
    link: &dyn Link,
    id: &goat2_pen_proto::identity::PenIdentity,
    ch: goat2_pen_proto::wire::ChannelTag,
    name: &str,
    deadline: Instant,
    stop: &(dyn Fn() -> Option<String> + Sync),
) -> Result<(String, Vec<Record>), JoinError> {
    let mut c = Lines::new(link, deadline);
    let m = c.read().await?;
    if m.t == "refused" {
        return Err(JoinError::Refused {
            reason: m.reason,
            not_member: m.not_member,
            denied_until_ms: 0,
        });
    }
    if m.t != "offer" || m.mesh.is_empty() || !valid_node_id(&m.inviter) {
        link.close(close_code::CRYPTO).await;
        return Err(SessionError::other("join: expected an offer").into());
    }
    let card = Card::make(id, ch, &m.mesh, &m.inviter, &m.nonce, name)
        .map_err(|e| SessionError::other(e.0))?;
    // D7a: a node that failed closed meanwhile sends no card, so the inviter burns nothing; nor does a node whose
    // account deletion began since the join started (its replacement would be refused after the inviter admitted it)
    if let Some(why) = stop() {
        link.close(close_code::NORMAL).await;
        return Err(SessionError::other(why).into());
    }
    c.write(&Msg {
        t: "card".into(),
        card: Some(card),
        ..Msg::default()
    })
    .await?;
    let mesh_id = m.mesh;
    let mut recs = Vec::new();
    let mut got = 0usize;
    loop {
        let m = c.read().await?;
        match m.t.as_str() {
            "refused" => {
                return Err(JoinError::Refused {
                    reason: m.reason,
                    not_member: m.not_member,
                    denied_until_ms: 0,
                });
            }
            "records" => {
                // Go counts every element of the line, null ones included
                got += m.records.as_ref().map_or(0, Vec::len);
                recs.extend(m.records.into_iter().flatten().flatten());
                if got > MAX_RECORDS {
                    link.close(close_code::CRYPTO).await;
                    return Err(SessionError::other("join: more than 4096 records").into());
                }
            }
            "done" => {
                if m.mesh != mesh_id {
                    link.close(close_code::CRYPTO).await;
                    return Err(SessionError::other("join: done names another mesh").into());
                }
                return Ok((mesh_id, recs));
            }
            _ => {}
        }
    }
}

/// `CheckJoined`: the joined set, verified, with its founding record matching `mesh_id` and this node a member.
pub(crate) fn check_joined(
    m: &Membership,
    mesh_id: &str,
    recs: &[Record],
) -> Result<MeshFile, String> {
    let mut set = from_join(m.core.channel(), mesh_id, recs).map_err(|e| e.0)?;
    set.self_key = m.self_key().to_owned();
    if !set.view().members.contains_key(m.self_key()) {
        return Err("join: the mesh view does not make this node a member".into());
    }
    Ok(MeshFile::new(set))
}

/// The sentinel of a commit abandoned because this node is not a member.
const NOT_MEMBER: &str = "\u{0}not a member";

/// A handle registered with the admission gate, released when dropped.
struct Registered<'a>(&'a crate::runtime::Core, LiveKey);

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.0.release(self.1);
    }
}
/// The sentinel of a commit abandoned because the burn failed.
const BURN: &str = "\u{0}burn";

/// A served join's failure; `burned` is set once the invite was used, with the member when the view admitted one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeError {
    pub msg: String,
    pub burned: Option<Option<Member>>,
}

impl Membership {
    /// The join PSK of live invite `invite` for a joiner whose Noise key is `remote`, the responder's admission of a
    /// kind 0x03 `join` stream (`accept.go:67-74`); none refuses it (4401). Never while this node joins out.
    pub fn join_psk(&self, invite: &str, remote: &[u8; 32]) -> Option<Zeroizing<[u8; 32]>> {
        if self.joining_out() {
            return None;
        }
        let mut inv = self.book().lookup(invite, self.core.now_ms())?;
        if inv
            .subject
            .as_ref()
            .is_some_and(|s| !s.admits_noise(remote))
        {
            return None;
        }
        let noise = b64::decode_key(&self.core.keys().noise_pub)?;
        let secret = Zeroizing::new(inv.secret.take()?);
        Some(join_psk(
            self.core.channel(),
            &secret,
            &self.core.keys().node_id,
            &noise,
        ))
    }

    async fn refuse(c: &Lines<'_>, reason: &str, not_member: bool) -> String {
        let _ = c
            .write(&Msg {
                t: "refused".into(),
                reason: reason.into(),
                not_member,
                ..Msg::default()
            })
            .await;
        c.close(close_code::NOT_ADMITTED).await;
        format!("join refused: {reason}")
    }

    /// `serveJoin`: the inviter's side of an admitted `join` stream for invite `invite` from the joiner whose Noise
    /// key is `remote`. The waiter of the invite hears the outcome; the link is closed. Refused (4401) while an account
    /// deletion runs (`accept.go:311-314`) or this node joins out, checked before and again after the wait for the
    /// admission lock, and once more in the commit that would burn the invite.
    pub async fn serve_join(self: &Arc<Self>, link: &dyn Link, remote: &[u8; 32], invite: &str) {
        let refused = |m: &Membership| m.account_deleting() || m.joining_out();
        if refused(self) {
            link.close(close_code::NOT_ADMITTED).await;
            return;
        }
        let _admit = self.admit.lock().await;
        if refused(self) {
            link.close(close_code::NOT_ADMITTED).await;
            return;
        }
        match self.serve_join_locked(link, remote, invite).await {
            Ok(member) => {
                self.core
                    .log(&format!("admitted {} ({})", member.name, member.node_id));
                self.tell_waiter(
                    invite,
                    JoinOutcome {
                        member: Some(member),
                        delivered: true,
                    },
                );
                link.close(close_code::NORMAL).await;
            }
            Err(e) => {
                self.core.log(&format!("join: {}", e.msg));
                if let Some(member) = e.burned {
                    self.tell_waiter(
                        invite,
                        JoinOutcome {
                            member,
                            delivered: false,
                        },
                    );
                }
            }
        }
    }

    /// `mesh.ServeJoin` under the admission lock.
    async fn serve_join_locked(
        self: &Arc<Self>,
        link: &dyn Link,
        remote: &[u8; 32],
        invite: &str,
    ) -> Result<Member, ServeError> {
        let plain = |msg: String| ServeError { msg, burned: None };
        let mut c = Lines::new(link, Instant::now() + MESH_SESSION_TIMEOUT);
        let me = self.core.keys().node_id.clone();
        let offer_nonce = nonce().map_err(plain)?;
        let mesh_id = self.core.view().mesh_id.clone();
        c.write(&Msg {
            t: "offer".into(),
            mesh: mesh_id.clone(),
            inviter: me.clone(),
            nonce: offer_nonce.clone(),
            ..Msg::default()
        })
        .await
        .map_err(|e| plain(e.msg))?;
        let m = c.read().await.map_err(|e| plain(e.msg))?;
        let Some(mut card) = m.card.filter(|_| m.t == "card") else {
            return Err(plain(Self::refuse(&c, "expected a card", false).await));
        };
        if let Err(e) = card.verify(self.core.channel()) {
            return Err(plain(Self::refuse(&c, &e.0, false).await));
        }
        let cb = card.c.clone();
        if cb.mesh != mesh_id || cb.inviter != me || cb.nonce != offer_nonce {
            return Err(plain(
                Self::refuse(&c, "card does not answer this offer", false).await,
            ));
        }
        if b64::decode_key(&cb.noise_pub).as_ref() != Some(remote) {
            return Err(plain(
                Self::refuse(&c, "card noisePub is not the session key", false).await,
            ));
        }
        let book: Arc<InviteBook> = self.book();
        if let Some(inv) = book.lookup(invite, self.core.now_ms())
            && inv.subject.as_ref().is_some_and(|s| !s.admits(&cb))
        {
            return Err(plain(
                Self::refuse(&c, "card does not match this invite", false).await,
            ));
        }
        let v = self.core.view();
        if v.revoked.contains_key(&cb.sign_pub) {
            return Err(plain(Self::refuse(&c, "this key was revoked", false).await));
        }
        if v.members.values().any(|x| {
            x.sign_pub == cb.sign_pub || x.noise_pub == cb.noise_pub || x.node_id == cb.node_id
        }) {
            return Err(plain(Self::refuse(&c, "already a member", false).await));
        }
        let now = self.core.now_ms();
        let mut burned = false;
        let fields = RecordFields {
            card: Some(card),
            ..RecordFields::default()
        };
        let core = Arc::clone(&self.core);
        let res = self.core.commit_mesh(|mf| {
            if !mf.set.is_member(&self.id) {
                return Err(NOT_MEMBER.to_owned());
            }
            // a deletion that began while the card was read burns nothing and admits nobody
            if self.account_deleting() {
                return Err(BURN.to_owned());
            }
            book.burn(invite, now, &cb, || core.now_ms())
                .map_err(|_| BURN.to_owned())?;
            burned = true;
            mf.set
                .append(&self.id, TYPE_ADMIT, now, &fields)
                .map_err(|e| {
                    if e.0 == ERR_NOT_MEMBER {
                        NOT_MEMBER.to_owned()
                    } else {
                        e.0
                    }
                })
        });
        let after_burn = |msg: String| ServeError {
            msg,
            burned: Some(self.core.view().members.get(&cb.sign_pub).cloned()),
        };
        let admitted = match res {
            Ok(r) if r.save_error.is_none() => true,
            Ok(_) => false,
            Err(crate::runtime::CommitError::Rejected(r)) if r == NOT_MEMBER => {
                let msg = Self::refuse(&c, NOT_MEMBER_REASON, true).await;
                return Err(if burned { after_burn(msg) } else { plain(msg) });
            }
            Err(crate::runtime::CommitError::Rejected(r)) if r == BURN => {
                link.close(close_code::NOT_ADMITTED).await;
                return Err(plain(SessionError::closed(close_code::NOT_ADMITTED).msg));
            }
            Err(_) => false,
        };
        if !admitted {
            let msg = Self::refuse(&c, "could not sign the admit", false).await;
            return Err(if burned { after_burn(msg) } else { plain(msg) });
        }
        let Some(member) = self.core.view().members.get(&cb.sign_pub).cloned() else {
            return Err(after_burn(
                Self::refuse(&c, "admit had no effect", false).await,
            ));
        };
        // the other members hear of the joiner before its join returns
        let others: Vec<Member> = self
            .core
            .view()
            .sorted_members()
            .into_iter()
            .filter(|x| x.noise_pub != cb.noise_pub)
            .collect();
        self.push_to(others).await;
        let records: Vec<Record> = self
            .core
            .mesh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set
            .records();
        c.write_records(&records)
            .await
            .map_err(|e| after_burn(e.msg))?;
        c.write(&Msg {
            t: "done".into(),
            mesh: mesh_id,
            ..Msg::default()
        })
        .await
        .map_err(|e| after_burn(e.msg))?;
        Ok(member)
    }

    /// The `join` op: replaces a solo mesh with the one `token` invites to (`ops.go:189-232`). Refused with
    /// [`super::ACCOUNT_DELETING`] while an account deletion runs (`ops.go:191-193`), checked first and again after the
    /// wait for account admissions and after the wait for the admission lock, and by the replacement's fence against
    /// the deletion count read first, so nothing is replaced once one began (even when it ended meanwhile).
    ///
    /// It ends an account join that waits on this node and finishes its sign-in when that is for the joined mesh's
    /// account; whether the person still has to sign in here.
    pub(crate) async fn join(self: &Arc<Self>, token: &str, name: &str) -> Result<bool, String> {
        let taken = self.join_invite(token, name).await?;
        // The locks and the outgoing-join mark are gone here: what follows talks to the login service.
        match self.account_hooks() {
            Some(h) => Ok(h.finish_invite_join(taken).await),
            None => Ok(false),
        }
    }

    /// [`Membership::join`] up to the adopted mesh; the sign-in the account join held.
    async fn join_invite(
        self: &Arc<Self>,
        token: &str,
        name: &str,
    ) -> Result<Option<TakenJoin>, String> {
        let since = self.deletion_epoch();
        self.not_deleting()?;
        let tok = InviteToken::parse(self.core.channel(), token).map_err(|e| e.to_string())?;
        let v = self.core.view();
        if v.members.len() > 1 {
            return Err(already_in_mesh(v.members.len()));
        }
        let name = if name.is_empty() {
            v.members
                .get(self.self_key())
                .map(|m| m.name.clone())
                .unwrap_or_default()
        } else {
            name.to_owned()
        };
        if !valid_node_name(&name) {
            return Err(format!("invalid name {}", go_quote(name.as_bytes())));
        }
        // The join op runs under the daemon's run context in Go (control.go:393-394): only the daemon's stop cancels
        // its wait for account admissions.
        let _end = self.begin_outgoing_join(None).await?;
        self.not_deleting()?;
        // D7a: the node may have failed closed while the join waited for admissions under way
        self.not_failed_closed()?;
        let now = self.core.view();
        if now.members.len() > 1 || now.mesh_id != v.mesh_id {
            return Err(already_in_mesh(now.members.len()));
        }
        let start = now.mesh_id.clone();
        let dialer = self.dialer().ok_or_else(|| super::NO_DIALER.to_owned())?;
        let link: MeshLink = dialer
            .open_join(&self.core, &self.id, &tok, &name)
            .await
            .map_err(|e| join_error(&JoinError::Session(e.into())))?;
        // The join's link registers with the admission gate, so the D7a fail-closed state (or the daemon's stop)
        // closes it at once, cutting a read or a card send already under way; it never closes for a view change.
        let closer = Arc::clone(&link);
        let admitted = self.core.admit(Live {
            keep: Box::new(|_| true),
            close: Box::new(move |_| {
                tokio::spawn(async move { closer.close(close_code::NORMAL).await });
            }),
        });
        let key = match admitted {
            Ok(k) => k,
            Err(e) => {
                link.close(close_code::NORMAL).await;
                return Err(e.to_string());
            }
        };
        let _registered = Registered(&self.core, key);
        let deadline = Instant::now() + MESH_SESSION_TIMEOUT;
        let core = Arc::clone(&self.core);
        let me = Arc::clone(self);
        let gate = move || {
            core.fail_closed()
                .map(|r| format!("this node failed closed: {r}"))
                .or_else(|| {
                    me.deleting_since(since)
                        .then(|| super::ACCOUNT_DELETING.to_owned())
                })
        };
        let joined = join_session(
            link.as_ref(),
            &self.id,
            self.core.channel(),
            &name,
            deadline,
            &gate,
        )
        .await;
        let (mesh_id, recs) = joined.map_err(|e| join_error(&e))?;
        link.close(close_code::NORMAL).await;
        let joined = check_joined(self, &mesh_id, &recs)?;
        let _admit = self.admit.lock().await;
        self.not_deleting()?;
        let cur = self.core.view();
        if cur.mesh_id != start || cur.members.len() > 1 {
            return Err(
                "this node's mesh changed while it was joining; the invite's mesh was not adopted"
                    .into(),
            );
        }
        let hooks = self.account_hooks();
        let mut taken = None;
        let take = || taken = hooks.as_ref().and_then(|h| h.take_account_join());
        self.replace_with(joined, Some(tok.relays.clone()), &name, since, take)?;
        Ok(taken)
    }

    /// The `adopt` op: replaces a solo mesh with the set `goat2-pen login` joined (`joined.json`). Refused with
    /// [`super::ACCOUNT_DELETING`] while an account deletion runs (`ops.go:239-241`), checked first and again after the
    /// wait for the admission lock, and by the replacement's fence against the deletion count read first.
    pub(crate) async fn adopt(self: &Arc<Self>) -> Result<(), String> {
        const JOINING: &str = "this node is joining another mesh; adopt after that ends";
        let since = self.deletion_epoch();
        self.not_deleting()?;
        if self.joining_out() {
            return Err(JOINING.into());
        }
        let mut store = MeshFile::load_file(self.core.home(), JOINED_FILE)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "no joined mesh to adopt".to_owned())?;
        store.set.self_key = self.self_key().to_owned();
        let Some(me) = store.set.view().members.get(self.self_key()).cloned() else {
            return Err("the joined mesh does not make this node a member".into());
        };
        let check = |m: &Membership| {
            m.not_deleting()?;
            let cur = m.core.view();
            if cur.mesh_id != store.set.mesh_id && cur.members.len() > 1 {
                return Err(already_in_mesh(cur.members.len()));
            }
            if m.joining_out() {
                return Err(JOINING.to_owned());
            }
            Ok(())
        };
        check(self)?;
        let _admit = self.admit.lock().await;
        check(self)?;
        self.replace(store, None, &me.name, since)?;
        let _ = self.core.home().remove(JOINED_FILE);
        let m = Arc::clone(self);
        tokio::spawn(async move {
            m.push_all().await;
        });
        Ok(())
    }

    /// `replaceMesh` (the caller holds the admission lock): inside the account lane's fence (`acctSave`, which refuses
    /// a replacement an account deletion overtook since `since`, the deletion count the caller read when it started:
    /// [`super::AccountHooks::replace_mesh`]) the old invite book is retired, offers.json removed and the new set
    /// saved and published; then the new book is loaded and the relays (when given) and the name go to config.json.
    pub(crate) fn replace(
        &self,
        store: MeshFile,
        relays: Option<Vec<String>>,
        name: &str,
        since: u64,
    ) -> Result<(), String> {
        let hooks = self.account_hooks();
        self.replace_with(store, relays, name, since, || {
            if let Some(h) = &hooks {
                h.mesh_swapping();
            }
        })
    }

    /// [`Membership::replace`] with `on_swap` run inside the account fence, right before the saved mesh is published.
    fn replace_with(
        &self,
        store: MeshFile,
        relays: Option<Vec<String>>,
        name: &str,
        since: u64,
        on_swap: impl FnOnce(),
    ) -> Result<(), String> {
        // The old mesh's invites go before the new mesh is saved, so no restart can find them beside it. The old book
        // is fenced first (it writes nothing more, and a placeholder that holds none serves the lookups); if the
        // invites cannot be removed nothing is replaced, and if the replacement fails they are written back. All of it
        // runs inside the account fence: a refused replacement never touches the book, and an account deletion (which
        // begins under the same lock and only then sweeps the book) never sweeps the placeholder of a replacement
        // that then writes the old invites back.
        let home = self.core.home().clone();
        let at = home.clone();
        let commit: Box<dyn FnOnce() -> Result<(), String> + '_> = Box::new(move || {
            let old = self.swap_book(InviteBook::retired(&at));
            old.retire();
            let restore = |why: String| {
                if let Err(e) = old.reopen(self.core.now_ms()) {
                    self.core.log(&format!(
                        "offers.json: the old mesh's invites were not written back: {e}"
                    ));
                }
                self.set_book(Arc::clone(&old));
                why
            };
            if let Err(e) = at.remove(OFFERS_FILE) {
                return Err(restore(format!(
                    "{} could not be removed ({e}); the new mesh was not adopted",
                    at.path(OFFERS_FILE).display()
                )));
            }
            self.core
                .replace_mesh_with(
                    move |m| {
                        *m = store;
                        m.adopt();
                        Ok(())
                    },
                    on_swap,
                )
                .map(|_| ())
                .map_err(|e| restore(e.to_string()))
        });
        // ops.go:300-332: the account fence holds acctSave across the publication of the new mesh
        match self.account_hooks() {
            Some(h) => h.replace_mesh(since, commit),
            None => commit(),
        }?;
        self.swap_book(InviteBook::load(&home)?);
        let changed = relays
            .as_ref()
            .is_some_and(|r| *r != self.core.config().relay_list());
        self.core.update_config(|c| {
            if let Some(r) = relays.as_deref().filter(|_| changed) {
                c.set_relays(r);
            }
            c.name = name.to_owned();
        });
        if changed {
            self.relay_hooks().forget_learned(&self.core);
        }
        self.save_config()?;
        if changed {
            self.core.start_uplinks();
        }
        Ok(())
    }
}

/// The refusal of a join or an adopt on a node already in a bigger mesh.
pub fn already_in_mesh(n: usize) -> String {
    format!("this node is already in a mesh with {n} members; goat2-pen leave first")
}
