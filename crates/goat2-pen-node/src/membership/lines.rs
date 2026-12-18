//! Mesh and join lines over a confirmed session: Go's `mesh.Lines` on a [`Link`], with the session's deadline on every
//! read. The framing and the line rules are the proto crate's ([`encode_line`], [`LineReader`]); this file adds the I/O.
//! A line that breaks the rules closes the link 4400, as Go's `errLine` does.
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/mesh/lines.go` (`Lines.Write`, `Lines.Read`, `writeRecords`).

use std::sync::Arc;

use goat2_pen_net::conn::{Link, LinkError};
use goat2_pen_proto::mesh::lines::{CloseWith, LineReader, Msg, encode_line, records_lines};
use goat2_pen_proto::mesh::record::Record;
use goat2_pen_proto::wire::close_code;
use tokio::time::Instant;

/// A confirmed session's link (Go's `mesh.Link`: a `*session.Secure` in production, an in-memory pipe in tests).
pub type MeshLink = Arc<dyn Link>;

/// How a mesh or join session ended without success: the close code (0 when none applies, Go's `relay.CodeOf`) and
/// the text Go's error would print.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{msg}")]
pub struct SessionError {
    pub code: u16,
    pub msg: String,
}

impl SessionError {
    /// A close with `code` (Go's `&relay.CloseError{Code}`).
    pub fn closed(code: u16) -> Self {
        SessionError {
            code,
            msg: LinkError::closed(code).to_string(),
        }
    }

    /// A failure with no close code.
    pub fn other(msg: impl Into<String>) -> Self {
        SessionError {
            code: 0,
            msg: msg.into(),
        }
    }
}

impl From<LinkError> for SessionError {
    fn from(e: LinkError) -> Self {
        SessionError {
            code: e.code(),
            msg: e.to_string(),
        }
    }
}

/// The text of a session that ran out of its time (Go's `context.DeadlineExceeded`).
pub const DEADLINE: &str = "context deadline exceeded";

/// Lines over one link.
pub struct Lines<'a> {
    link: &'a dyn Link,
    reader: LineReader,
    deadline: Instant,
}

impl<'a> Lines<'a> {
    pub fn new(link: &'a dyn Link, deadline: Instant) -> Self {
        Lines {
            link,
            reader: LineReader::default(),
            deadline,
        }
    }

    /// Closes the link with `code` and returns the matching error.
    pub async fn close(&self, code: u16) -> SessionError {
        self.link.close(code).await;
        SessionError::closed(code)
    }

    /// `Write`: one line, split into records of at most 65519 bytes.
    pub async fn write(&self, m: &Msg) -> Result<(), SessionError> {
        let parts = encode_line(m).map_err(|e| SessionError::other(e.0))?;
        for p in parts {
            self.link.send(&p).await?;
        }
        Ok(())
    }

    /// `writeRecords`: records lines of at most 64 records each.
    pub async fn write_records(&self, recs: &[Record]) -> Result<(), SessionError> {
        for m in records_lines(recs) {
            self.write(&m).await?;
        }
        Ok(())
    }

    /// `Read`: the next line; a bad one closes the link 4400; past the deadline, Go's context error.
    pub async fn read(&mut self) -> Result<Msg, SessionError> {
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

/// Go's `errLine` outcome for a protocol violation the session itself finds.
pub async fn protocol_error(lines: &Lines<'_>) -> SessionError {
    lines.close(close_code::CRYPTO).await
}
