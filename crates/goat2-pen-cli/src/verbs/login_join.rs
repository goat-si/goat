//! Join the account mesh directly with this home's identity.

use std::sync::Mutex;
use std::time::Instant;

use goat2_pen_node::account::client::{OfferedMember, OfferedMesh, SKEW_SECS};
use goat2_pen_node::account::{
    AccountOutcome, JOINED_FILE, JoinCtx, JoinFail, JoinReach, account_join_error, check_joined,
};
use goat2_pen_proto::identity::fingerprint;
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_store::mesh_file::{MESH_FILE, MeshFile};
use serde_json::json;

use super::super::revoke::{CallError, call, fingerprint_of};
use super::{Failure, LoginRun, confirm, no_members, now_ms, safe, shown_email};

impl LoginRun<'_> {
    fn join_ctx(&self) -> JoinCtx<'_> {
        JoinCtx::new(
            super::super::common::tag(self.setup.channel),
            self.setup.pq,
            &self.id,
            self.setup.dialer.as_ref(),
        )
    }

    /// Use the configured relays, login entitlement, cancellation signal and dial deadline.
    fn reach(&self, deadline: Option<Instant>) -> JoinReach {
        JoinReach::new(
            self.relays.clone(),
            self.relay_entitlement(),
            self.setup.cancel.clone(),
            deadline.map(tokio::time::Instant::from_std),
        )
    }

    fn exp_ms(&self) -> i64 {
        self.tok
            .assertion
            .as_ref()
            .map_or(0, |a| a.claims.exp.saturating_mul(1000))
    }

    async fn wait_retry(&self) -> Result<(), Failure> {
        tokio::select! {
            () = self.setup.cancel.cancelled() => Err("context canceled".into()),
            () = tokio::time::sleep(self.setup.timing.retry) => Ok(()),
        }
    }

    /// `join`: asks, joins the offered mesh through the first member to answer, syncs and starts the node.
    pub(super) async fn join(&mut self) -> Result<(), Failure> {
        let offer = self.tok.mesh.clone().unwrap_or_default();
        let members = offer.members.clone().unwrap_or_default();
        let _ = writeln!(
            self.out,
            "{} is registered with mesh {}:",
            shown_email(&self.tok.account.email),
            offer.mesh_id
        );
        for m in &members {
            let _ = writeln!(
                self.out,
                "  {:<20} {}",
                m.name,
                fingerprint_of(&m.noise_pub)
            );
        }
        if members.is_empty() {
            return Err(
                no_members(&offer.mesh_id, "lists no machines (every one logged out)").into(),
            );
        }
        let q = format!(
            "Join it as {}? Every machine in it gets full access to this one, and this one to them.",
            self.name
        );
        if !confirm(self.out, self.input, self.yes, &q) {
            return Err("nothing changed".into());
        }
        // asked again after the sign-in, which can take minutes, and before a member admits this machine
        (self.setup.may_start)(&self.home, self.start.no_service)?;
        let s = self.join_loop(&offer).await?;
        let me = self.id.sign_pub_b64();
        let s = Mutex::new(s);
        let reach = self.reach(None);
        let (taken, others, finished) = self
            .join_ctx()
            .finish_join(&reach, &s, &members, self.tok.assertion.as_ref())
            .await;
        finished.map_err(|e| e.to_string())?;
        if taken < 2 {
            let _ = writeln!(
                self.err,
                "pen: warning: only {taken} of {others} other members were reachable to sync with; this machine trusts what they told it"
            );
        }
        let s = s.into_inner().unwrap_or_else(|e| e.into_inner());
        let mesh_id = s.mesh_id.clone();
        let v = s.compute_view();
        self.install(s)?;
        // Approval can outlast the assertion even with 60 s skew. Keep membership and register on the next login.
        let mut expired = now_ms() >= self.exp_ms().saturating_add(SKEW_SECS * 1000);
        if !expired {
            match self.register(&mesh_id).await {
                Err(e) if Self::expired_answer(&e) => expired = true,
                Err(e) => return Err(e),
                Ok(()) => {}
            }
        }
        if expired {
            self.save_login(&mesh_id)?;
            let _ = writeln!(
                self.out,
                "the sign-in expired before the approval, so registration waits for the next goat2-pen login"
            );
        }
        let name = v
            .members
            .get(&me)
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let _ = writeln!(
            self.out,
            "member of mesh {mesh_id} as {name} ({} members), {} ms after sign-in",
            v.members.len(),
            self.signed_in.elapsed().as_millis()
        );
        Ok(())
    }

    /// Retry offline members every 5 s and wait up to 30 minutes for approval.
    async fn join_loop(&mut self, offer: &OfferedMesh) -> Result<RecordSet, Failure> {
        let members = offer.members.clone().unwrap_or_default();
        let mut said = false;
        loop {
            let reach = self.reach(None);
            let (out, by) = self
                .join_ctx()
                .account_join(&reach, &self.name, self.tok.assertion.as_ref(), &members)
                .await;
            match out {
                Err(JoinFail::NoMemberOnline) => {
                    if now_ms() > self.exp_ms() {
                        return Err(no_members(
                            &offer.mesh_id,
                            "had no machine online before the sign-in expired",
                        )
                        .into());
                    }
                    if !said {
                        let _ = writeln!(self.out, "no member online yet, retrying every 5 s");
                        said = true;
                    }
                }
                Err(JoinFail::Refused { reason, .. }) if reason == "already a member" => {
                    // A previous login may have received approval but missed the member list. Only sync remains.
                    let _ = writeln!(
                        self.out,
                        "this machine is already a member of mesh {}; fetching the member list",
                        offer.mesh_id
                    );
                    return self.sync_as_member(&by, offer).await;
                }
                Err(e) => return Err(account_join_error(&e).into()),
                Ok(o) if o.mesh_id != offer.mesh_id => {
                    return Err(format!(
                        "member {} offered mesh {}, but the account is registered with {}",
                        by.name, o.mesh_id, offer.mesh_id
                    )
                    .into());
                }
                Ok(o) if !o.queued_id.is_empty() => return self.wait_approval(&o, &by).await,
                Ok(o) => {
                    return check_joined(
                        super::super::common::tag(self.setup.channel),
                        &self.id.sign_pub_b64(),
                        &o.mesh_id,
                        &o.records,
                    )
                    .map_err(Failure::Msg);
                }
            }
            self.wait_retry().await?;
        }
    }

    async fn wait_approval(
        &mut self,
        out: &AccountOutcome,
        by: &OfferedMember,
    ) -> Result<RecordSet, Failure> {
        let fp = fingerprint(self.id.noise_pub());
        let _ = write!(
            self.out,
            "the mesh is locked: request {} is queued on {}\n  this machine's fingerprint: {fp}\n  on {} run: goat2-pen approve '{fp}'\n",
            out.queued_id, out.queued_by, out.queued_by
        );
        let _ = self.out.flush();
        let deadline = Instant::now() + self.setup.timing.patience;
        while Instant::now() < deadline {
            self.wait_retry().await?;
            match self.sync_from(by, &out.mesh_id, None).await {
                Ok(s) => return Ok(s),
                Err(JoinFail::NotApproved) => {}
                Err(e) => {
                    let _ = writeln!(self.err, "pen: {}: {e}; retrying", by.name);
                }
            }
        }
        Err("no member approved this machine within 30 minutes; run goat2-pen login again".into())
    }

    /// `syncFrom`: the mesh from member `m` once, within `memberSyncWait` (and `outer`, the caller's deadline).
    async fn sync_from(
        &self,
        m: &OfferedMember,
        mesh_id: &str,
        outer: Option<Instant>,
    ) -> Result<RecordSet, JoinFail> {
        let mut deadline = Instant::now() + self.setup.timing.member_sync_wait;
        if let Some(o) = outer {
            deadline = deadline.min(o);
        }
        let reach = self.reach(Some(deadline));
        self.join_ctx().sync_approved(&reach, m, mesh_id).await
    }

    /// Try the approving member first, then the others. Retry every 5 s for up to 30 minutes.
    async fn sync_as_member(
        &mut self,
        by: &OfferedMember,
        offer: &OfferedMesh,
    ) -> Result<RecordSet, Failure> {
        let mut order = vec![by.clone()];
        for m in offer.members.as_deref().unwrap_or(&[]) {
            if m.node_id != by.node_id {
                order.push(m.clone());
            }
        }
        let me = self.id.node_id();
        order.retain(|m| !m.node_id.is_empty() && m.node_id != me);
        if order.is_empty() {
            return Err(no_members(
                &offer.mesh_id,
                "lists no other machine to fetch the member list from",
            )
            .into());
        }
        let pdl = Instant::now() + self.setup.timing.patience;
        let mut last: Option<JoinFail> = None;
        loop {
            for m in &order {
                if self.setup.cancel.is_cancelled() {
                    return Err("context canceled".into());
                }
                if Instant::now() >= pdl {
                    break;
                }
                match self.sync_from(m, &offer.mesh_id, Some(pdl)).await {
                    Ok(s) => return Ok(s),
                    Err(e) => {
                        if e != JoinFail::NotApproved {
                            let _ = writeln!(self.err, "pen: {}: {e}; retrying", safe(&m.name));
                        }
                        last = Some(e);
                    }
                }
            }
            let left = pdl.saturating_duration_since(Instant::now());
            tokio::select! {
                () = self.setup.cancel.cancelled() => return Err("context canceled".into()),
                () = tokio::time::sleep(left) => {
                    let last = last.as_ref().map_or_else(|| "<nil>".to_owned(), ToString::to_string);
                    return Err(format!(
                        "this machine is a member of mesh {}, but no member served the member list within 30 minutes (last: {last}); run goat2-pen login again",
                        offer.mesh_id
                    )
                    .into());
                }
                () = tokio::time::sleep(self.setup.timing.retry) => {}
            }
        }
    }

    /// `install`: saves the joined set: a running daemon adopts it, otherwise it becomes mesh.json and the node starts.
    fn install(&mut self, s: RecordSet) -> Result<(), Failure> {
        match call(&self.home, &json!({"op": "status"}), None) {
            Ok(_) => {
                MeshFile::new(s)
                    .save_file(&self.home, JOINED_FILE, None)
                    .map_err(|e| e.to_string())?;
                call(&self.home, &json!({"op": "adopt"}), None)?;
                return Ok(());
            }
            Err(CallError::NotRunning) => {}
            Err(e) => return Err(e.into()),
        }
        let mut m = MeshFile::new(s);
        m.adopt();
        m.save_file(&self.home, MESH_FILE, None)
            .map_err(|e| e.to_string())?;
        let _ = self.home.remove("offers.json");
        self.start_daemon()
    }
}
