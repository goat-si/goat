//! A mesh sync into a record set that is not this node's mesh (Go's `mesh.SyncInitiate` on a detached `*mesh.Store`,
//! mesh/sync.go:105-155), the account check before it (`mesh.CheckWith`, mesh/check.go:108-114) and
//! `mesh.CheckJoined` (mesh/join.go:334-344). A joining node syncs the records an account member served it with the
//! other members before it adopts them; the live mesh is never touched here.
//!
//! The lines are Go's `mesh.Lines` over a confirmed session (the proto crate's framing; lane P2-B's adapter of the
//! same name is private to it).
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::Mutex;

use goat2_pen_net::conn::Link;
use goat2_pen_proto::mesh::lines::{CloseWith, LineReader, Msg, encode_line, records_lines};
use goat2_pen_proto::mesh::record::Record;
use goat2_pen_proto::mesh::set::{RecordSet, from_join};
use goat2_pen_proto::mesh::sync::{announce, own, refuse_epoch, take};
use goat2_pen_proto::strictjson;
use goat2_pen_proto::wire::{ChannelTag, close_code};
use tokio::time::Instant;

use crate::membership::SessionError;

/// Go's `context.DeadlineExceeded` text.
const DEADLINE: &str = "context deadline exceeded";

/// `mesh.Lines` over one link.
pub(crate) struct Lines<'a> {
    link: &'a dyn Link,
    reader: LineReader,
    deadline: Instant,
}

impl<'a> Lines<'a> {
    pub(crate) fn new(link: &'a dyn Link, deadline: Instant) -> Self {
        Lines {
            link,
            reader: LineReader::default(),
            deadline,
        }
    }

    pub(crate) async fn close(&self, code: u16) -> SessionError {
        self.link.close(code).await;
        SessionError::closed(code)
    }

    /// `Write`.
    pub(crate) async fn write(&self, m: &Msg) -> Result<(), SessionError> {
        let parts = encode_line(m).map_err(|e| SessionError::other(e.0))?;
        for p in parts {
            tokio::time::timeout_at(self.deadline, self.link.send(&p))
                .await
                .map_err(|_| SessionError::other(DEADLINE))??;
        }
        Ok(())
    }

    /// `writeRecords`.
    pub(crate) async fn write_records(&self, recs: &[Record]) -> Result<(), SessionError> {
        for m in records_lines(recs) {
            self.write(&m).await?;
        }
        Ok(())
    }

    /// `Read`: a bad line closes the link 4400; past the deadline, Go's context error.
    pub(crate) async fn read(&mut self) -> Result<Msg, SessionError> {
        loop {
            match self.reader.next_line() {
                Ok(Some(m)) => return Ok(m),
                Ok(None) => {}
                Err(CloseWith(code)) => return Err(self.close(code).await),
            }
            let p = tokio::time::timeout_at(self.deadline, self.link.recv())
                .await
                .map_err(|_| SessionError::other(DEADLINE))??;
            self.reader.push(&p);
        }
    }
}

fn lock(s: &Mutex<RecordSet>) -> std::sync::MutexGuard<'_, RecordSet> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// `mesh.SyncInitiate(ctx, l, s, nil, nil)` into the detached set `s` (shared by concurrent syncs, as Go's store is;
/// its lock is never held across an await).
pub(crate) async fn sync_initiate(
    link: &dyn Link,
    s: &Mutex<RecordSet>,
    deadline: Instant,
) -> Result<(), SessionError> {
    let mut c = Lines::new(link, deadline);
    let hello = {
        let set = lock(s);
        Msg {
            t: "hello".into(),
            pen: announce(&set, own(&set)),
            have: Some(set.hashes()),
            ..Msg::default()
        }
    };
    c.write(&hello).await?;
    let mut sent_done = false;
    let mut received = 0usize;
    loop {
        let m = c.read().await?;
        match m.t.as_str() {
            "hello" => {
                if sent_done {
                    return Err(c.close(close_code::CRYPTO).await);
                }
                let missing = {
                    let set = lock(s);
                    refuse_epoch(&set, &m)
                        .map(|()| set.missing_from(m.have.as_deref().unwrap_or(&[])))
                };
                let missing = match missing {
                    Ok(x) => x,
                    Err(CloseWith(code)) => return Err(c.close(code).await),
                };
                c.write_records(&missing).await?;
                c.write(&Msg {
                    t: "done".into(),
                    ..Msg::default()
                })
                .await?;
                sent_done = true;
            }
            "records" => {
                let took = take(&mut lock(s), &m, &mut received, |_| true);
                if let Err(CloseWith(code)) = took {
                    return Err(c.close(code).await);
                }
            }
            "done" => {
                if !sent_done {
                    return Err(c.close(close_code::CRYPTO).await);
                }
                return Ok(());
            }
            _ => {}
        }
    }
}

/// `mesh.CheckWith`: asks the member whether the records `s` holds make this node a member there (the `check` line
/// with the raw assertion, then a sync).
pub(crate) async fn check_with(
    link: &dyn Link,
    s: &Mutex<RecordSet>,
    assertion: &[u8],
    deadline: Instant,
) -> Result<(), SessionError> {
    let raw = strictjson::parse(assertion).map_err(|e| SessionError::other(e.to_string()))?;
    let c = Lines::new(link, deadline);
    c.write(&Msg {
        t: "check".into(),
        assertion: Some(raw),
        ..Msg::default()
    })
    .await?;
    sync_initiate(link, s, deadline).await
}

/// `mesh.CheckJoined`: the joined set, verified, with its founding record for `mesh_id` and `self_key` a member.
pub(crate) fn check_joined(
    channel: ChannelTag,
    self_key: &str,
    mesh_id: &str,
    recs: &[Record],
) -> Result<RecordSet, String> {
    let mut set = from_join(channel, mesh_id, recs).map_err(|e| e.0)?;
    set.self_key = self_key.to_owned();
    set.invalidate();
    if !set.view().members.contains_key(self_key) {
        return Err("join: the mesh view does not make this node a member".into());
    }
    Ok(set)
}
