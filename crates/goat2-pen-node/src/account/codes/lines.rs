//! Mesh lines over a code join's confirmed session (Go's `mesh.Lines`: the framing and line rules are the proto
//! crate's, this file adds the I/O), the background reader both sides of a code join use (`codeRead`), and the
//! joiner's half of the join once `go` came (`mesh.Join`, `CheckJoined`). P2-B's own `Lines` and `join_session` are
//! private to its folder, so these are their ports for this part, over the same proto functions.
//!
//! Ports `pen/internal/mesh/lines.go:60-115` (`Lines.Write`, `Lines.Read`, `errLine`), `pen/internal/daemon/codejoin.go:290-313`
//! (`codeMessage`, `codeRead`) and `pen/internal/mesh/join.go:286-344` (`Join`, `RefusedError`, `CheckJoined`).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;

use goat2_pen_net::conn::{Link, LinkError};
use goat2_pen_proto::identity::{PenIdentity, valid_node_id};
use goat2_pen_proto::mesh::lines::{CloseWith, LineReader, Msg, encode_line};
use goat2_pen_proto::mesh::record::{Card, Record};
use goat2_pen_proto::mesh::set::{MAX_RECORDS, from_join};
use goat2_pen_proto::wire::{ChannelTag, close_code};
use goat2_pen_store::mesh_file::MeshFile;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Lines over one link; reads have no deadline of their own (the caller's `select!` bounds them, and a receive
/// dropped mid-way loses nothing).
pub(crate) struct Lines {
    link: Arc<dyn Link>,
    reader: LineReader,
}

impl Lines {
    pub(crate) fn new(link: Arc<dyn Link>) -> Self {
        Lines {
            link,
            reader: LineReader::default(),
        }
    }

    /// `Write`: one line, split into records of at most 65519 bytes.
    pub(crate) async fn write(&self, m: &Msg) -> Result<(), String> {
        let parts = encode_line(m).map_err(|e| e.0)?;
        for p in parts {
            self.link.send(&p).await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// `Read`: the next line; a line that breaks the rules closes the link with its code (`errLine`).
    pub(crate) async fn read(&mut self) -> Result<Msg, String> {
        loop {
            match self.reader.next_line() {
                Ok(Some(m)) => return Ok(m),
                Ok(None) => {}
                Err(CloseWith(code)) => {
                    self.link.close(code).await;
                    return Err(LinkError::closed(code).to_string());
                }
            }
            let p = self.link.recv().await.map_err(|e| e.to_string())?;
            self.reader.push(&p);
        }
    }

    pub(crate) fn link(&self) -> &Arc<dyn Link> {
        &self.link
    }
}

/// One message (or the read's error) from [`code_read`].
pub(crate) type CodeMessage = Result<Msg, String>;

/// `codeRead`: reads lines in the background into a queue of one, until an error or a `go` (both delivered). The
/// task is aborted to stop it (Go cancels its context); what it already queued stays readable.
pub(crate) fn code_read(link: Arc<dyn Link>) -> (mpsc::Receiver<CodeMessage>, JoinHandle<()>) {
    let (tx, rx) = mpsc::channel(1);
    let task = tokio::spawn(async move {
        let mut lines = Lines::new(link);
        loop {
            let m = lines.read().await;
            let last = m.as_ref().map_or(true, |m| m.t == "go");
            if tx.send(m).await.is_err() || last {
                return;
            }
        }
    });
    (rx, task)
}

/// `RefusedError`'s text (`join.go:283`).
pub(crate) fn refused(reason: &str) -> String {
    format!("join refused: {reason}")
}

/// `mesh.Join`: the joiner's side once the session carries the join; the mesh id and the records sent.
pub(crate) async fn join(
    lines: &mut Lines,
    id: &PenIdentity,
    ch: ChannelTag,
    name: &str,
    failed_closed: &(dyn Fn() -> Option<String> + Sync),
) -> Result<(String, Vec<Record>), String> {
    let m = lines.read().await?;
    if m.t == "refused" {
        return Err(refused(&m.reason));
    }
    if m.t != "offer" || m.mesh.is_empty() || !valid_node_id(&m.inviter) {
        lines.link().close(close_code::CRYPTO).await;
        return Err("join: expected an offer".into());
    }
    let card = Card::make(id, ch, &m.mesh, &m.inviter, &m.nonce, name).map_err(|e| e.0)?;
    // D7a: a node that failed closed meanwhile sends no card, so the other machine signs nothing
    if let Some(r) = failed_closed() {
        lines.link().close(close_code::NORMAL).await;
        return Err(format!("this node failed closed: {r}"));
    }
    lines
        .write(&Msg {
            t: "card".into(),
            card: Some(card),
            ..Msg::default()
        })
        .await?;
    let mesh_id = m.mesh;
    let mut recs = Vec::new();
    let mut got = 0usize;
    loop {
        let m = lines.read().await?;
        match m.t.as_str() {
            "refused" => return Err(refused(&m.reason)),
            "records" => {
                // Go counts every element of the line, null ones included
                got += m.records.as_ref().map_or(0, Vec::len);
                recs.extend(m.records.into_iter().flatten().flatten());
                if got > MAX_RECORDS {
                    lines.link().close(close_code::CRYPTO).await;
                    return Err("join: more than 4096 records".into());
                }
            }
            "done" => {
                if m.mesh != mesh_id {
                    lines.link().close(close_code::CRYPTO).await;
                    return Err("join: done names another mesh".into());
                }
                return Ok((mesh_id, recs));
            }
            _ => {}
        }
    }
}

/// `CheckJoined`: the joined set, verified, with its founding record matching `mesh_id` and `self_key` a member.
pub(crate) fn check_joined(
    ch: ChannelTag,
    self_key: &str,
    mesh_id: &str,
    recs: &[Record],
) -> Result<MeshFile, String> {
    let mut set = from_join(ch, mesh_id, recs).map_err(|e| e.0)?;
    set.self_key = self_key.to_owned();
    if !set.view().members.contains_key(self_key) {
        return Err("join: the mesh view does not make this node a member".into());
    }
    Ok(MeshFile::new(set))
}

