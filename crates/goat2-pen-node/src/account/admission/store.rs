//! The mesh store the kind 0x04 protocol reads and signs through (Go's `*mesh.Store` as `mesh/account.go` uses it),
//! and the line I/O of a confirmed session.
//!
//! [`AccountStore`] has two implementations: [`CoreStore`], the node's single mesh writer (every signature goes
//! through [`Core::commit_mesh`], so the D7a transition check judges it and an account admit on a bound mesh fails the
//! node closed until the integrator lifts D7a), and [`SetStore`], a record set in memory (Go's `NewStore(nil, ...)`),
//! which the protocol's tests and the scratch copy of a check use.
//!
//! Owner: lane P2-G (account), part `admission`. Ports `pen/internal/mesh/store.go:521-664` (`Records`, `View`,
//! `AppendAsMember`, `DoAsMember`) for these callers, and `pen/internal/mesh/lines.go` (`Lines`) over
//! [`goat2_pen_proto::mesh::lines`] on a [`Link`], as P2-B's private adapter does.

use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;

use goat2_pen_net::conn::Link;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::lines::{CloseWith, LineReader, Msg, encode_line, records_lines};
use goat2_pen_proto::mesh::record::{Record, RecordFields};
use goat2_pen_proto::mesh::set::ERR_NOT_MEMBER;
#[cfg(test)]
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::wire::ChannelTag;
use tokio::time::Instant;

use crate::membership::SessionError;
use crate::runtime::{CommitError, Core};

/// Why a store refused to act for this node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StoreError {
    /// `ErrNotMember`: this node is not a member of the view (it admits and queues for nobody).
    NotMember,
    /// The caller's function refused (its error, as it is).
    Refused(String),
    /// The signature or its save failed.
    Failed(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::NotMember => f.write_str(ERR_NOT_MEMBER),
            StoreError::Refused(e) | StoreError::Failed(e) => f.write_str(e),
        }
    }
}

/// The store a member admits through (see the module docs).
pub(crate) trait AccountStore: Send + Sync {
    /// The release channel of the set (card and record signatures).
    fn channel(&self) -> ChannelTag;
    /// `Store.MeshID`.
    fn mesh_id(&self) -> String;
    /// `Store.View`.
    fn view(&self) -> Arc<View>;
    /// `Store.Records` (canonical order).
    fn records(&self) -> Vec<Record>;
    /// `Store.hashes`.
    fn hashes(&self) -> Vec<String>;
    /// `Store.missingFrom`.
    fn missing_from(&self, have: &[String]) -> Vec<Record>;
    /// Whether the set is of the shared epoch (what a hello announces).
    fn shares(&self) -> bool;
    /// `DoAsMember`: runs `f` on the current view under the store's lock if `id` is a member of it.
    fn do_as_member(
        &self,
        id: &PenIdentity,
        f: &mut dyn FnMut(&View) -> Result<(), String>,
    ) -> Result<(), StoreError>;
    /// `AppendAsMember`: under the store's lock, refuses unless `id` is a member, runs `before` on the view (its error
    /// stops it as [`StoreError::Refused`]), then signs and stores `id`'s next record of `typ`.
    fn append_as_member(
        &self,
        id: &PenIdentity,
        typ: &str,
        at: i64,
        f: &RecordFields,
        before: &mut dyn FnMut(&View) -> Result<(), String>,
    ) -> Result<Record, StoreError>;
}

/// `IsMember` (`pen/internal/mesh/join.go:156-161`).
pub(crate) fn is_member(s: &dyn AccountStore, id: &PenIdentity) -> bool {
    s.view().members.contains_key(&id.sign_pub_b64())
}

/// The node's mesh, through the core's single writer.
pub(crate) struct CoreStore(pub Arc<Core>);

/// The sentinel of a commit abandoned because this node is not a member, or because `before` refused.
const NOT_MEMBER: &str = "\u{0}not a member";
const REFUSED: &str = "\u{0}refused";

impl AccountStore for CoreStore {
    fn channel(&self) -> ChannelTag {
        self.0.channel()
    }
    fn mesh_id(&self) -> String {
        self.0
            .mesh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set
            .mesh_id
            .clone()
    }
    fn view(&self) -> Arc<View> {
        self.0.view()
    }
    fn records(&self) -> Vec<Record> {
        self.0
            .mesh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set
            .records()
    }
    fn hashes(&self) -> Vec<String> {
        self.0
            .mesh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set
            .hashes()
    }
    fn missing_from(&self, have: &[String]) -> Vec<Record> {
        self.0
            .mesh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set
            .missing_from(have)
    }
    fn shares(&self) -> bool {
        self.0
            .mesh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set
            .shares
    }
    fn do_as_member(
        &self,
        id: &PenIdentity,
        f: &mut dyn FnMut(&View) -> Result<(), String>,
    ) -> Result<(), StoreError> {
        // The writer's lock is held while `f` runs, as Go holds the store's: no commit lands between the check and `f`.
        // The published view is the set's while the writer is held (a commit swaps it before it lets go).
        let _w = self.0.mesh.lock().unwrap_or_else(|e| e.into_inner());
        let v = self.0.view();
        if !v.members.contains_key(&id.sign_pub_b64()) {
            return Err(StoreError::NotMember);
        }
        f(&v).map_err(StoreError::Refused)
    }
    fn append_as_member(
        &self,
        id: &PenIdentity,
        typ: &str,
        at: i64,
        f: &RecordFields,
        before: &mut dyn FnMut(&View) -> Result<(), String>,
    ) -> Result<Record, StoreError> {
        let mut refused = None;
        let res = self.0.commit_mesh(|mf| {
            if !mf.set.is_member(id) {
                return Err(NOT_MEMBER.to_owned());
            }
            if let Err(e) = before(mf.set.view()) {
                refused = Some(e);
                return Err(REFUSED.to_owned());
            }
            mf.set.append(id, typ, at, f).map_err(|e| {
                if e.0 == ERR_NOT_MEMBER {
                    NOT_MEMBER.to_owned()
                } else {
                    e.0
                }
            })
        });
        match res {
            Ok(c) => match c.save_error {
                // Go's Append returns the save's error; the record stays in memory and the save is retried.
                Some(e) => Err(StoreError::Failed(e)),
                None => Ok(c.value),
            },
            Err(CommitError::Rejected(r)) if r == NOT_MEMBER => Err(StoreError::NotMember),
            Err(CommitError::Rejected(r)) if r == REFUSED => {
                Err(StoreError::Refused(refused.unwrap_or_default()))
            }
            Err(e) => Err(StoreError::Failed(e.to_string())),
        }
    }
}

/// A record set in memory (Go's `NewStore(nil, meshID)`): no file, one lock. The protocol's tests admit through it.
#[cfg(test)]
pub(crate) struct SetStore(pub Mutex<RecordSet>);

#[cfg(test)]
impl SetStore {
    pub(crate) fn new(set: RecordSet) -> Self {
        SetStore(Mutex::new(set))
    }

    fn set(&self) -> std::sync::MutexGuard<'_, RecordSet> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
impl AccountStore for SetStore {
    fn channel(&self) -> ChannelTag {
        self.set().channel
    }
    fn mesh_id(&self) -> String {
        self.set().mesh_id.clone()
    }
    fn view(&self) -> Arc<View> {
        Arc::new(self.set().view().clone())
    }
    fn records(&self) -> Vec<Record> {
        self.set().records()
    }
    fn hashes(&self) -> Vec<String> {
        self.set().hashes()
    }
    fn missing_from(&self, have: &[String]) -> Vec<Record> {
        self.set().missing_from(have)
    }
    fn shares(&self) -> bool {
        self.set().shares
    }
    fn do_as_member(
        &self,
        id: &PenIdentity,
        f: &mut dyn FnMut(&View) -> Result<(), String>,
    ) -> Result<(), StoreError> {
        let mut s = self.set();
        if !s.is_member(id) {
            return Err(StoreError::NotMember);
        }
        f(s.view()).map_err(StoreError::Refused)
    }
    fn append_as_member(
        &self,
        id: &PenIdentity,
        typ: &str,
        at: i64,
        f: &RecordFields,
        before: &mut dyn FnMut(&View) -> Result<(), String>,
    ) -> Result<Record, StoreError> {
        let mut s = self.set();
        if !s.is_member(id) {
            return Err(StoreError::NotMember);
        }
        before(s.view()).map_err(StoreError::Refused)?;
        s.append(id, typ, at, f).map_err(|e| {
            if e.0 == ERR_NOT_MEMBER {
                StoreError::NotMember
            } else {
                StoreError::Failed(e.0)
            }
        })
    }
}

/// Go's `mesh.Lines` on one link, every read bounded by the session's deadline (its `ctx`).
pub(crate) struct Lines<'a> {
    pub link: &'a dyn Link,
    reader: LineReader,
    pub deadline: Instant,
}

/// The text of a session that ran out of its time (Go's `context.DeadlineExceeded`).
pub(crate) const DEADLINE: &str = "context deadline exceeded";

impl<'a> Lines<'a> {
    pub(crate) fn new(link: &'a dyn Link, deadline: Instant) -> Self {
        Lines {
            link,
            reader: LineReader::default(),
            deadline,
        }
    }

    /// Closes the link with `code` and returns the matching error (Go's `&relay.CloseError{Code}`).
    pub(crate) async fn close(&self, code: u16) -> SessionError {
        self.link.close(code).await;
        SessionError::closed(code)
    }

    /// `Write`: one line, split into records of at most 65519 bytes.
    pub(crate) async fn write(&self, m: &Msg) -> Result<(), SessionError> {
        let parts = encode_line(m).map_err(|e| SessionError::other(e.0))?;
        for p in parts {
            self.link.send(&p).await?;
        }
        Ok(())
    }

    /// `writeRecords`: records lines of at most 64 records each.
    pub(crate) async fn write_records(&self, recs: &[Record]) -> Result<(), SessionError> {
        for m in records_lines(recs) {
            self.write(&m).await?;
        }
        Ok(())
    }

    /// `Read` until `until`: a bad line closes the link 4400; `None` when `until` passed first.
    pub(crate) async fn read_until(&mut self, until: Instant) -> Option<Result<Msg, SessionError>> {
        loop {
            match self.reader.next_line() {
                Ok(Some(m)) => return Some(Ok(m)),
                Ok(None) => {}
                Err(CloseWith(code)) => return Some(Err(self.close(code).await)),
            }
            let p = match tokio::time::timeout_at(until, self.link.recv()).await {
                Err(_) => return None,
                Ok(Err(e)) => return Some(Err(e.into())),
                Ok(Ok(p)) => p,
            };
            self.reader.push(&p);
        }
    }

    /// `Read` within the session's deadline.
    pub(crate) async fn read(&mut self) -> Result<Msg, SessionError> {
        let d = self.deadline;
        self.read_until(d)
            .await
            .unwrap_or_else(|| Err(SessionError::other(DEADLINE)))
    }
}
