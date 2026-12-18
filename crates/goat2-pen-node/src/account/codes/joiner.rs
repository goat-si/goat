//! The joining machine's side of a code join (`join.code`): the checks, the outgoing-join guard, the way to the
//! other machine (direct, MagicDNS or its rendezvous), the `join-code` session and its code, then the person's confirm
//! or cancel on this control connection against the other machine's wait, refusal or `go`, and after `go` the join
//! itself, adopted only while this node's mesh is still its own one-member mesh.
//!
//! Ports `pen/internal/daemon/codejoin.go:463-543` (`controlJoinCode`), `:627-730` (`codeJoinWait`) and
//! `outgoing.go:16-34` (`beginOutgoingJoin`'s wait for account admissions).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{Link, close_code};
use goat2_pen_net::pathrace::runtime::Pending as _;
use goat2_pen_proto::control::codejoin::{follow_up_error, follow_up_op};
use goat2_pen_proto::control::reply::code_line;
use goat2_pen_proto::control::{REQUEST_LINE_CAP, Request, error_line};
use goat2_pen_proto::identity::valid_node_name;
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::noise::{SessionPayload, pair_code, pair_sas};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _};
use tokio::time::Instant;

use super::lines::{Lines, check_joined, code_read, join};
use super::open::code_join_open;
use super::serve::WAIT_EVERY;
use super::validate;
use super::{bound::ERR_ACCOUNT_DELETING, seams};
use crate::account::Account;
use crate::control::status::ls_line;
use crate::control::{ConnReader, ConnWriter, OpCall};
use crate::membership::Membership;
use crate::runtime::{Core, Live, LiveKey};
use crate::sessions::Secure;
use crate::sessions::race::{Initiator, Target};

/// The refusal of a second outgoing join (`codejoin.go:480-482`).
pub(crate) const ERR_JOINING: &str = "another code join or invite join is running on this node";

/// `beginOutgoingJoin`: P2-B's guard (ended when the returned guard drops, Go's `clear`) with its wait for account
/// admissions under way. P2-B runs that wait itself once the lane's drain is set on it
/// ([`Membership::set_admission_drain`], as the wiring does); on a membership without it the wait is the lane's own
/// call of [`Account::drain_account_admissions`] here, so the barrier holds either way and never waits twice. The code
/// join runs under the daemon's run context in Go: only the daemon's stop cancels the wait.
async fn begin_outgoing_join<'a>(
    acct: &Account,
    m: &'a Membership,
) -> Result<impl Drop + 'a, String> {
    let end = m.begin_outgoing_join(None).await.map_err(|e| {
        if e == "another join is running on this node" {
            ERR_JOINING.to_owned()
        } else {
            e
        }
    })?;
    if !m.drains_account_admissions() {
        acct.drain_account_admissions(None)
            .await
            .map_err(|_| crate::membership::ERR_CONTEXT_CANCELED.to_owned())?;
    }
    Ok(end)
}

/// `controlJoinCode`.
pub(crate) async fn serve(acct: Arc<Account>, call: OpCall) {
    let OpCall {
        request,
        line,
        conn,
        ..
    } = call;
    let mut parts = conn.into_parts();
    let (reader, writer) = (&mut parts.reader, &mut parts.writer);
    let out = match acct.hooks().membership().cloned() {
        None => Err(seams::not_connected()),
        Some(m) => {
            let budget = REQUEST_LINE_CAP.saturating_sub(line.len());
            join_code(&acct, &m, &request, reader, budget, writer).await
        }
    };
    if let Err(e) = out {
        let _ = writer.write(&error_line(&e)).await;
    }
}

/// Releases a place at the admission gate.
struct Release<'a>(&'a Core, LiveKey);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.release(self.1);
    }
}

/// What the wait needs besides the connection.
struct Joining<'a> {
    acct: &'a Arc<Account>,
    m: &'a Arc<Membership>,
    sec: Arc<Secure>,
    link: Arc<dyn Link>,
    node: String,
    path: &'static str,
    name: String,
    start_mesh: String,
    /// The account deletion count read when the join started (`Account::deletion_epoch`), handed to the replacement's
    /// fence: a deletion that began after the entry check (Go checks only there, `codejoin.go:464`) refuses the
    /// replacement, also when the join was confirmed before it and `go` comes after it (`codejoin.go:689-706`).
    since: u64,
}

impl Joining<'_> {
    /// `stillAlone`: the mesh this join replaces is still this node's one-member mesh without an account.
    fn still_alone(&self) -> bool {
        let now = self.acct.core.view();
        now.mesh_id == self.start_mesh && now.members.len() <= 1 && now.account.is_none()
    }
}

/// The join; every error is the final line, written after the guard is cleared.
async fn join_code(
    acct: &Arc<Account>,
    m: &Arc<Membership>,
    req: &Request,
    reader: &mut ConnReader,
    budget: usize,
    writer: &mut ConnWriter,
) -> Result<(), String> {
    let since = acct.deletion_epoch();
    if acct.is_account_deleting() {
        return Err(ERR_ACCOUNT_DELETING.into());
    }
    let core = &acct.core;
    if core.view().members.len() > 1 {
        return Err("this node is already in a mesh with other members".into());
    }
    if core.view().account.is_some() {
        // Code join is the path without an account; an account-bound node joins by signing in.
        return Err(
            "this node's mesh is bound to an account; sign in on the other machine instead".into(),
        );
    }
    let guard = begin_outgoing_join(acct, m).await?;
    let v = core.view();
    if v.members.len() > 1 {
        return Err("this node is already in a mesh with other members".into());
    }
    let name = if req.name.is_empty() {
        v.members
            .get(&core.keys().sign_pub)
            .map(|x| x.name.clone())
            .unwrap_or_default()
    } else {
        req.name.clone()
    };
    if !valid_node_name(&name) {
        return Err("invalid name".into());
    }
    let target = validate::address(&req.address, acct.opts.codes.allow_loopback_code_join)
        .map_err(str::to_owned)?;
    let rdv: &str = &req.rendezvous;
    if !rdv.is_empty() && !validate::rendezvous_label(rdv) {
        return Err("invalid rendezvous".into());
    }
    let opened = code_join_open(acct, &target, rdv).await?;
    let initiator = Initiator {
        channel: core.channel(),
        identity: Arc::clone(&acct.codes.identity),
        pq: core.settings().pq_mode,
        cancel: Cancel::new(),
    };
    let payload = SessionPayload {
        v: 1,
        stream: "join-code".into(),
        port: None,
        invite: None,
        name: Some(name.clone()),
        refusal: None,
        assertion: None,
        temp_web_grant: None,
        pq: None,
        rekey: None,
    };
    let peer = Target {
        node_id: opened.node.clone(),
        noise_pub: opened.noise,
    };
    let conn = Arc::clone(&opened.conn);
    let sec = match initiator.start(opened.conn, &peer, payload).await {
        Ok(p) => p.confirm().await,
        Err(e) => Err(e),
    };
    let sec = match sec {
        Ok(s) => Arc::new(s),
        Err(e) => {
            conn.close(close_code::NORMAL).await;
            return Err(e.to_string());
        }
    };
    // The session registers with the admission gate: the fail-closed state or the stop closes it at once.
    let closer = Arc::clone(&sec);
    let live = core.admit(Live {
        keep: Box::new(|_| true),
        close: Box::new(move |_| {
            tokio::spawn(async move { closer.close(close_code::NORMAL).await });
        }),
    });
    let key = match live {
        Ok(k) => k,
        Err(e) => {
            sec.close(close_code::NORMAL).await;
            return Err(e.to_string());
        }
    };
    let _release = Release(core, key);
    let j = Joining {
        acct,
        m,
        link: Arc::clone(&sec) as Arc<dyn Link>,
        sec: Arc::clone(&sec),
        node: opened.node,
        path: opened.path,
        name,
        start_mesh: v.mesh_id.clone(),
        since,
    };
    let r = code_join_wait(&j, reader, budget, writer, guard).await;
    sec.close(close_code::NORMAL).await;
    r
}

/// The follow-up line on the control connection: its op, "cancel" when the connection ends first or the line would
/// pass the request's 64 KiB (Go reads it through the request's `LimitedReader`). `line` keeps what a read cut
/// short by another event already took, so the next call goes on from there.
async fn follow_up(reader: &mut ConnReader, budget: usize, line: &mut Vec<u8>) -> String {
    let room = u64::try_from(budget.saturating_sub(line.len())).unwrap_or(0);
    let r = (&mut *reader.inner())
        .take(room)
        .read_until(b'\n', line)
        .await;
    match r {
        Ok(_) if line.ends_with(b"\n") => follow_up_op(Some(line)),
        _ => follow_up_op(None),
    }
}

/// After the confirm, any byte (or the hangup) cancels.
async fn hangup(reader: &mut ConnReader) -> String {
    let mut b = [0u8; 1];
    let _ = reader.inner().read(&mut b).await;
    "cancel".into()
}

/// `codeJoinWait`: `guard` is the outgoing-join state, cleared before the final line.
async fn code_join_wait<G>(
    j: &Joining<'_>,
    reader: &mut ConnReader,
    budget: usize,
    writer: &mut ConnWriter,
    guard: G,
) -> Result<(), String> {
    let core = &j.acct.core;
    let lines = Lines::new(Arc::clone(&j.link));
    lines
        .write(&Msg {
            t: "hello".into(),
            sign_pub: core.keys().sign_pub.clone(),
            ..Msg::default()
        })
        .await?;
    let code = pair_code(&pair_sas(j.sec.handshake_hash()));
    if writer
        .write(&code_line(&code, &j.node, j.path))
        .await
        .is_err()
    {
        return Ok(());
    }
    let (mut incoming, reading) = code_read(Arc::clone(&j.link));
    struct Abort(tokio::task::JoinHandle<()>);
    impl Drop for Abort {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _reading = Abort(reading);
    let mut ticker = tokio::time::interval_at(Instant::now() + WAIT_EVERY, WAIT_EVERY);
    let mut stop = core.stop_signal();
    let mut confirmed = false;
    let mut pending = Vec::new();
    loop {
        let answer = async {
            if confirmed {
                hangup(reader).await
            } else {
                follow_up(reader, budget, &mut pending).await
            }
        };
        tokio::select! {
            op = answer => {
                if confirmed {
                    return Err("cancelled: cancel".into());
                }
                if let Some(e) = follow_up_error(&op) {
                    return Err(e);
                }
                lines.write(&Msg { t: "confirm".into(), ..Msg::default() }).await?;
                confirmed = true;
            }
            msg = incoming.recv() => {
                let msg = msg.unwrap_or_else(|| Err("closed".into()))?;
                match msg.t.as_str() {
                    "wait" => {}
                    "refused" => return Err(format!("{}: request refused", msg.reason)),
                    "go" if !confirmed => return Err("unexpected go".into()),
                    "go" => {
                        adopt(j).await?;
                        drop(guard);
                        let _ = writer.write(&ls_line(core)).await;
                        return Ok(());
                    }
                    _ => return Err("unexpected code join message".into()),
                }
            }
            _ = ticker.tick() => {
                lines.write(&Msg { t: "wait".into(), ..Msg::default() }).await?;
            }
            _ = stop.stopped() => return Err("context canceled".into()),
        }
    }
}

/// After `go`: the join, checked, and the replacement of this node's one-member mesh (`codejoin.go:684-713`).
async fn adopt(j: &Joining<'_>) -> Result<(), String> {
    let core = &j.acct.core;
    // Since beginOutgoingJoin nothing commits into this node's mesh or replaces it; checked again before the card goes
    // out all the same (the card is what lets the other machine sign the admit).
    if !j.still_alone() {
        return Err(
            "this node's mesh gained members while it was joining; nothing was joined".into(),
        );
    }
    let mut lines = Lines::new(Arc::clone(&j.link));
    let gate = || {
        core.fail_closed()
            .map(|r| format!("this node failed closed: {r}"))
            .or_else(|| {
                (j.acct.is_account_deleting() || j.acct.deletion_epoch() != j.since)
                    .then(|| crate::membership::ACCOUNT_DELETING.to_owned())
            })
    };
    let (mesh_id, recs) = join(
        &mut lines,
        &j.acct.codes.identity,
        core.channel(),
        &j.name,
        &gate,
    )
    .await?;
    let store = check_joined(core.channel(), &core.keys().sign_pub, &mesh_id, &recs)?;
    if !j.still_alone() {
        return Err(
            "this node's mesh gained members while it was joining; it keeps its own mesh".into(),
        );
    }
    let _admit = j.m.admit.lock().await;
    seams::replace_mesh(j.acct, store, &j.name, j.since)
}
