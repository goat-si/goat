//! Mesh and join lines (`pen/internal/mesh/lines.go`): LF-terminated JSON over the secure record channel, with Go's
//! limits. Sans-IO: [`encode_line`] gives the records to send, [`LineReader`] takes received records and yields lines.

use super::record::{Card, MeshError, Record, fail};
use crate::strictjson::{self, Fields, Value};
use crate::wire::close_code;

/// One mesh line's cap.
pub const MAX_LINE: usize = 256 << 10;
/// Records per records line.
pub const LINE_RECORDS: usize = 64;
const MAX_HAVE: usize = 4096;
const MAX_RECORD: usize = 65519;

/// Any mesh or join line (Go's `Msg`). Every member is `omitempty`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Msg {
    pub t: String,
    pub pen: String,
    pub have: Option<Vec<String>>,
    /// Go's `[]*Record`: a `null` element is `None`.
    pub records: Option<Vec<Option<Record>>>,
    pub mesh: String,
    pub inviter: String,
    pub nonce: String,
    pub card: Option<Card>,
    pub reason: String,
    pub sign_pub: String,
    pub not_member: bool,
    /// The raw assertion (Go's `json.RawMessage`: an explicit `null` is kept), re-encoded compactly on write.
    pub assertion: Option<Value>,
    pub id: String,
    pub member: String,
    pub qr_request_id: String,
    pub qr_challenge: String,
    pub qr_expires_at: i64,
    pub qr_approver_node_id: String,
    pub qr_verify_code: String,
    pub device_os: String,
    /// `pending-status`'s answer; `denied_until_ms` also goes with a denied machine's refusal.
    pub status: String,
    pub denied_until_ms: i64,
    pub qr_stale: bool,
}

const NAMES: &[&str] = &[
    "t",
    "pen",
    "have",
    "records",
    "mesh",
    "inviter",
    "nonce",
    "card",
    "reason",
    "signPub",
    "notMember",
    "assertion",
    "id",
    "member",
    "qrRequestId",
    "qrChallenge",
    "qrExpiresAt",
    "qrApproverNodeId",
    "qrVerifyCode",
    "deviceOs",
    "status",
    "deniedUntilMs",
    "qrStale",
];

fn put(m: &mut Vec<(String, Value)>, k: &str, v: &str) {
    if !v.is_empty() {
        m.push((k.into(), Value::str(v)));
    }
}

impl Msg {
    /// `json.Marshal(Msg)`'s members.
    pub fn to_value(&self) -> Value {
        let mut m = vec![("t".into(), Value::str(&self.t))];
        put(&mut m, "pen", &self.pen);
        if let Some(h) = self.have.as_deref().filter(|h| !h.is_empty()) {
            m.push(("have".into(), Value::strings(Some(h))));
        }
        if let Some(rs) = self.records.as_deref().filter(|r| !r.is_empty()) {
            m.push((
                "records".into(),
                Value::Array(
                    rs.iter()
                        .map(|r| r.as_ref().map_or(Value::Null, Record::to_value))
                        .collect(),
                ),
            ));
        }
        put(&mut m, "mesh", &self.mesh);
        put(&mut m, "inviter", &self.inviter);
        put(&mut m, "nonce", &self.nonce);
        if let Some(c) = &self.card {
            m.push(("card".into(), c.to_value()));
        }
        put(&mut m, "reason", &self.reason);
        put(&mut m, "signPub", &self.sign_pub);
        if self.not_member {
            m.push(("notMember".into(), Value::Bool(true)));
        }
        if let Some(a) = &self.assertion {
            m.push(("assertion".into(), a.clone()));
        }
        put(&mut m, "id", &self.id);
        put(&mut m, "member", &self.member);
        put(&mut m, "qrRequestId", &self.qr_request_id);
        put(&mut m, "qrChallenge", &self.qr_challenge);
        if self.qr_expires_at != 0 {
            m.push(("qrExpiresAt".into(), Value::int(self.qr_expires_at)));
        }
        put(&mut m, "qrApproverNodeId", &self.qr_approver_node_id);
        put(&mut m, "qrVerifyCode", &self.qr_verify_code);
        put(&mut m, "deviceOs", &self.device_os);
        put(&mut m, "status", &self.status);
        if self.denied_until_ms != 0 {
            m.push(("deniedUntilMs".into(), Value::int(self.denied_until_ms)));
        }
        if self.qr_stale {
            m.push(("qrStale".into(), Value::Bool(true)));
        }
        Value::Object(m)
    }

    /// Go's `json.Unmarshal` of a line into `Msg`.
    pub fn from_bytes(line: &[u8]) -> Result<Self, MeshError> {
        let v = strictjson::parse(line)?;
        let f = Fields::of(&v, NAMES)?;
        let mut card = None;
        for c in f.each("card") {
            card = match c {
                Value::Null => None,
                c => Some(Card::from_value(c)?),
            };
        }
        let records = f.list("records", |r| match r {
            Value::Null => Ok(None),
            r => Record::from_value(r)
                .map(Some)
                .map_err(|e| strictjson::Error(e.0)),
        })?;
        Ok(Msg {
            t: f.string("t")?,
            pen: f.string("pen")?,
            have: f.strings("have")?,
            records,
            mesh: f.string("mesh")?,
            inviter: f.string("inviter")?,
            nonce: f.string("nonce")?,
            card,
            reason: f.string("reason")?,
            sign_pub: f.string("signPub")?,
            not_member: f.bool("notMember")?,
            // A RawMessage takes the member as it is, null included (four bytes Go still writes and checks).
            assertion: f.each("assertion").last().map(|v| (*v).clone()),
            id: f.string("id")?,
            member: f.string("member")?,
            qr_request_id: f.string("qrRequestId")?,
            qr_challenge: f.string("qrChallenge")?,
            qr_expires_at: f.i64("qrExpiresAt")?,
            qr_approver_node_id: f.string("qrApproverNodeId")?,
            qr_verify_code: f.string("qrVerifyCode")?,
            device_os: f.string("deviceOs")?,
            status: f.string("status")?,
            denied_until_ms: f.i64("deniedUntilMs")?,
            qr_stale: f.bool("qrStale")?,
        })
    }
}

/// `Lines.Write`: the secure records that carry `m` as one line (each at most 65519 bytes).
pub fn encode_line(m: &Msg) -> Result<Vec<Vec<u8>>, MeshError> {
    let mut b = strictjson::encode(&m.to_value());
    b.push(b'\n');
    if b.len() > MAX_LINE {
        return fail("mesh: line over 256 KiB");
    }
    Ok(b.chunks(MAX_RECORD).map(<[u8]>::to_vec).collect())
}

/// `writeRecords`: records lines of at most 64 records each.
pub fn records_lines(recs: &[Record]) -> Vec<Msg> {
    recs.chunks(LINE_RECORDS)
        .map(|c| Msg {
            t: "records".into(),
            records: Some(c.iter().cloned().map(Some).collect()),
            ..Msg::default()
        })
        .collect()
}

/// `Lines.Read`'s buffer: an oversized or malformed line is a protocol error that closes the link 4400.
#[derive(Debug, Default)]
pub struct LineReader {
    buf: Vec<u8>,
}

/// Close the link with this code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloseWith(pub u16);

impl LineReader {
    /// Adds a received record.
    pub fn push(&mut self, p: &[u8]) {
        self.buf.extend_from_slice(p);
    }

    /// The next whole line, `Ok(None)` when more bytes are needed, or the close code for a bad line.
    pub fn next_line(&mut self) -> Result<Option<Msg>, CloseWith> {
        if let Some(i) = self.buf.iter().position(|&c| c == b'\n') {
            if i + 1 > MAX_LINE {
                return Err(CloseWith(close_code::CRYPTO));
            }
            let line: Vec<u8> = self.buf.drain(..=i).take(i).collect();
            let m = Msg::from_bytes(&line).map_err(|_| CloseWith(close_code::CRYPTO))?;
            let too_many = m.have.as_ref().is_some_and(|h| h.len() > MAX_HAVE)
                || m.records.as_ref().is_some_and(|r| r.len() > LINE_RECORDS);
            if m.t.is_empty() || too_many {
                return Err(CloseWith(close_code::CRYPTO));
            }
            return Ok(Some(m));
        }
        if self.buf.len() > MAX_LINE {
            return Err(CloseWith(close_code::CRYPTO));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_keep_go_shapes_and_limits() {
        // An explicit null assertion stays: Go's RawMessage holds "null" and writes it back.
        let m = Msg::from_bytes(br#"{"t":"assertion","assertion":null}"#).expect("line");
        assert_eq!(m.assertion, Some(Value::Null));
        assert_eq!(
            strictjson::encode(&m.to_value()),
            br#"{"t":"assertion","assertion":null}"#
        );
        let m = Msg::from_bytes(br#"{"t":"hello"}"#).expect("line");
        assert_eq!(m.assertion, None);
        // A line without t, or over the record cap, closes the link 4400.
        let mut r = LineReader::default();
        r.push(b"{\"pen\":\"1.1\"}\n");
        assert_eq!(r.next_line(), Err(CloseWith(close_code::CRYPTO)));
        let mut r = LineReader::default();
        let hello = Msg {
            t: "hello".into(),
            pen: "1.1".into(),
            ..Msg::default()
        };
        for part in encode_line(&hello).expect("encode") {
            r.push(&part);
        }
        assert_eq!(r.next_line().expect("line"), Some(hello));
        assert_eq!(r.next_line().expect("empty"), None);
    }
}
