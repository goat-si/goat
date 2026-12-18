//! The responder handshake over one link (Go `session.Respond`): message 1 within the handshake deadline, the
//! admission decision, message 2, then the key confirmation, all through `goat2_pen_proto::responder`.
//!
//! Every end closes the link exactly where Go's `respond` does: a check or a confirmation record that fails closes 4400,
//! a refusal closes with its code (an explained refusal sends its message 2 first), and the deadline closes 4408. The
//! deadline bounds every receive and send of the handshake. A link that fails or that the peer closes is returned as
//! is, without a close of our own (Go returns the error); a link the gate cut ends with the cut's code.
//!
//! Message 1's payload is decoded by `goat2_pen_proto`'s `SessionPayload` (exact member names), Go's by
//! `encoding/json` (case-insensitive, last member wins); both decode `assertion` and `tempWebGrant` alike (X-2).
//! P1-A-D3 lists the payloads where the two differ. Every one of them that this decoder accepts carries bytes the parsed
//! payload does not account for, so admission learns whether message 1's payload is exactly as long as the parsed
//! payload written back the way the phone writes it ([`canonical`]); a non-canonical payload is never admitted (4400,
//! where Go closes the cases it cannot decode).
//!
//! A payload carrying a `tempWebGrant` cannot be proved by its length (X-2 decision 8), so its line is read again as Go
//! reads it ([`go_reading`]): message 1's plaintext line (`responder::line::payload_line`) decoded with Go's rules
//! (`strictjson`: names matched exactly, else case-insensitively, the last member wins, `null` keeps a plain member and
//! clears the grant or the assertion, a repeated grant object decodes into the one before it, and a type error in any
//! occurrence fails the line even when a later one clears or replaces it). When Go's payload is the
//! parsed one, admission goes on as for a canonical payload and the desk decides (P2-H). When Go refuses the line
//! (`decodeLine` fails or `V` is not 1), or reads values the parsed payload does not hold (a case-variant member), the
//! link closes 4400 before admission, where Go's `decodeLine` closes; in the second case Go would go on to admission
//! with its own values, which this node cannot follow because its session carries the parsed payload (P1-A-D3).
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/session/session.go:449-603`.

use std::sync::Arc;

use goat2_pen_net::conn::{BoxConn, LinkError};
use goat2_pen_net::limits::MAX_QUEUED;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::login::{Assertion, TempWebGrantV1};
use goat2_pen_proto::noise::{MLKEM768_CT_LEN, SessionPayload, encode_payload_line};
use goat2_pen_proto::responder::line::payload_line;
use goat2_pen_proto::responder::{
    Admit, Close, CloseReason, Confirm, HANDSHAKE_TIMEOUT, Message1, ResponderPolicy,
    read_message1, timeout_close,
};
use goat2_pen_proto::strictjson::{self, Fields, Value};
use goat2_pen_proto::wire::close_code;
use tokio::time::{Instant, timeout_at};

use super::secure::{Cut, Secure};

/// Message 1's bytes around its payload line: kind, ephemeral key, encrypted static key and the payload's tag.
const MESSAGE1_OVERHEAD: usize = 1 + 32 + 48 + 16;

/// How a handshake ended without a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// This node closed the link with `code`.
    Closed { code: u16, reason: CloseReason },
    /// The link failed, the peer closed it, or the gate cut it.
    Link(LinkError),
}

impl Ended {
    /// The close code (0 for a link failure without one).
    pub fn code(&self) -> u16 {
        match self {
            Self::Closed { code, .. } => *code,
            Self::Link(e) => e.code(),
        }
    }
}

/// Whether a payload line of `line_len` bytes is exactly the parsed `payload` written back, as `serde_json` (the
/// phone) writes it. `serde_json` writes every member at its shortest (no space, the shortest escapes, integers as
/// digits), so a line of that exact length holds the parsed members and nothing else: any member the decoder dropped
/// (a case-variant member), a repeated member or a longer spelling adds bytes. Member order is not
/// checked: a reordered payload of the same members decodes alike in Go and here. A payload Go wrote with its HTML
/// escapes (`<`, `>`, `&` in a name) is longer and refused too; no name P2-D admits can hold those characters.
///
/// A payload carrying a `tempWebGrant` is never canonical: the grant's reader gives a missing member its zero value,
/// which is written back and can make up for the bytes of a dropped member, so the length no longer proves the
/// payload; [`respond`] reads such a line as Go does instead ([`go_reading`]). An `assertion` is written back from
/// exactly what it read (`body` and `sig` are required), so it keeps the proof.
pub fn canonical(payload: &SessionPayload, line_len: usize) -> bool {
    payload.temp_web_grant.is_none()
        && encode_payload_line(payload).is_ok_and(|line| line.len() == line_len)
}

/// How Go reads message 1's line, next to the payload this node parsed from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoReading {
    /// Go's payload holds the parsed values: admission decides on them.
    Same,
    /// Go's `decodeLine` fails or `V` is not 1 (`session.go:503-505`): 4400 before admission.
    Refused,
    /// Go reads other values (a case-variant member) and would admit on them: refused 4400 here (P1-A-D3).
    Differs,
}

/// `session.Payload`'s members (`session.go:53-74`).
const PAYLOAD_FIELDS: &[&str] = &[
    "v",
    "stream",
    "port",
    "invite",
    "name",
    "refusal",
    "assertion",
    "tempWebGrant",
    "pq",
    "rekey",
];

/// `login.TempWebGrantV1`'s members (`qr_transcript.go:143-163`).
const GRANT_FIELDS: &[&str] = &[
    "v",
    "grantId",
    "accountId",
    "meshId",
    "targetNodeId",
    "sessionId",
    "nonce",
    "origin",
    "webSignPub",
    "webNoisePub",
    "scope",
    "issuedAtMs",
    "expiresAtMs",
    "idleTimeoutMs",
    "approverPhoneId",
    "approverSignPub",
    "browserLabel",
    "ipRegion",
    "sig",
];

/// The members of `session.Payload` that Go's `respond` and admission use, as Go decoded them. `Rekey` is decoded (a
/// value of the wrong type fails the line) but not kept: the responder takes the interval from the line itself
/// (`rekeyOf`, exact name, as `read_message1` does).
struct GoPayload {
    stream: String,
    port: i64,
    invite: String,
    name: String,
    refusal: i64,
    pq: String,
    assertion: Option<Assertion>,
    grant: Option<TempWebGrantV1>,
}

fn bad(e: impl std::fmt::Display) -> strictjson::Error {
    strictjson::Error(e.to_string())
}

/// Go's `decodeLine` into `session.Payload` and its `V != 1` check (`session.go:89-97`, `503`).
fn go_payload(line: &[u8]) -> Result<GoPayload, strictjson::Error> {
    let body = line
        .strip_suffix(b"\n")
        .filter(|b| !b.contains(&b'\n'))
        .ok_or_else(|| bad("payload is not one JSON line"))?;
    let root = strictjson::parse(body)?;
    let f = Fields::of(&root, PAYLOAD_FIELDS)?;
    if f.i64("v")? != 1 {
        return Err(bad("v is not 1"));
    }
    f.i64("rekey")?;
    // A pointer member: `null` clears it; an assertion is read by its own `UnmarshalJSON` (strict, `login.go:288-304`),
    // which X-2 ported as `Assertion`'s reader; a repeated grant decodes into the grant before it. `encoding/json`
    // remembers the first type error of a grant member and goes on (`decodeState.saveError`), so `decodeLine` fails
    // (`session.go:89-97`) even when a later `null` clears that grant: each grant object is checked on its own first.
    let mut assertion = None;
    for a in f.each("assertion") {
        assertion = match a {
            Value::Null => None,
            v => Some(serde_json::from_slice::<Assertion>(&strictjson::encode(v)).map_err(bad)?),
        };
    }
    let mut grant: Option<Vec<(String, Value)>> = None;
    for g in f.each("tempWebGrant") {
        match g {
            Value::Null => grant = None,
            Value::Object(m) => {
                go_grant(g)?;
                grant.get_or_insert_with(Vec::new).extend(m.iter().cloned());
            }
            _ => return Err(bad("cannot unmarshal into the grant")),
        }
    }
    let grant = grant.map(|m| go_grant(&Value::Object(m))).transpose()?;
    Ok(GoPayload {
        stream: f.string("stream")?,
        port: f.i64("port")?,
        invite: f.string("invite")?,
        name: f.string("name")?,
        refusal: f.i64("refusal")?,
        pq: f.string("pq")?,
        assertion,
        grant,
    })
}

/// Go's plain `encoding/json` into `login.TempWebGrantV1`.
fn go_grant(v: &Value) -> Result<TempWebGrantV1, strictjson::Error> {
    let f = Fields::of(v, GRANT_FIELDS)?;
    Ok(TempWebGrantV1 {
        v: f.i64("v")?,
        grant_id: f.string("grantId")?,
        account_id: f.string("accountId")?,
        mesh_id: f.string("meshId")?,
        target_node_id: f.string("targetNodeId")?,
        session_id: f.string("sessionId")?,
        nonce: f.string("nonce")?,
        origin: f.string("origin")?,
        web_sign_pub: f.string("webSignPub")?,
        web_noise_pub: f.string("webNoisePub")?,
        scope: f.string("scope")?,
        issued_at_ms: f.u64("issuedAtMs")?,
        expires_at_ms: f.u64("expiresAtMs")?,
        idle_timeout_ms: f.u64("idleTimeoutMs")?,
        approver_phone_id: f.string("approverPhoneId")?,
        approver_sign_pub: f.string("approverSignPub")?,
        browser_label: f.string("browserLabel")?,
        ip_region: f.string("ipRegion")?,
        sig: f.string("sig")?,
    })
}

/// How Go reads `line`, message 1's plaintext payload line, against `parsed`, this node's decoding of it. An absent
/// optional member is Go's zero value.
pub(crate) fn go_reading(line: &[u8], parsed: &SessionPayload) -> GoReading {
    let Ok(go) = go_payload(line) else {
        return GoReading::Refused;
    };
    let same = go.stream == parsed.stream
        && go.port == parsed.port.map_or(0, i64::from)
        && go.invite == parsed.invite.as_deref().unwrap_or_default()
        && go.name == parsed.name.as_deref().unwrap_or_default()
        && go.refusal == parsed.refusal.map_or(0, i64::from)
        && go.pq == parsed.pq.as_deref().unwrap_or_default()
        && go.assertion == parsed.assertion
        && go.grant == parsed.temp_web_grant;
    if same {
        GoReading::Same
    } else {
        GoReading::Differs
    }
}

/// Whether message 1 (`msg1`, its `payload` parsed) may reach admission: by its length ([`canonical`]), or, for a
/// payload with a grant, when Go reads its line alike ([`go_reading`]); `Err` is the 4400 close before admission.
fn admissible(
    policy: &ResponderPolicy,
    id: &PenIdentity,
    msg1: &[u8],
    payload: &SessionPayload,
) -> Result<bool, Close> {
    if payload.temp_web_grant.is_none() {
        return Ok(msg1
            .len()
            .checked_sub(MESSAGE1_OVERHEAD)
            .is_some_and(|n| canonical(payload, n)));
    }
    let line = payload_line(policy, id, msg1)?;
    match go_reading(&line, payload) {
        GoReading::Same => Ok(true),
        GoReading::Refused | GoReading::Differs => Err(Close {
            code: close_code::CRYPTO,
            reason: CloseReason::Crypto,
            message2: None,
        }),
    }
}

async fn fail(conn: &BoxConn, cut: &Cut, c: Close) -> Ended {
    if !cut.cut_local(c.code) {
        return Ended::Link(LinkError::closed(cut.code().unwrap_or(c.code)));
    }
    if let Some(m2) = &c.message2 {
        // Best effort, as Go's explained refusal: the close below is what counts.
        let _ = timeout_at(Instant::now() + HANDSHAKE_TIMEOUT, conn.send(m2)).await;
    }
    conn.close(c.code).await;
    Ended::Closed {
        code: c.code,
        reason: c.reason,
    }
}

fn cut_err(cut: &Cut) -> Ended {
    Ended::Link(cut.code().map_or(LinkError::LocalClosed, LinkError::closed))
}

/// The next message before `deadline`; a deadline that passes closes 4408.
async fn next(conn: &BoxConn, cut: &Cut, deadline: Instant) -> Result<Vec<u8>, Ended> {
    tokio::select! {
        biased;
        () = cut.cut_done() => Err(cut_err(cut)),
        r = timeout_at(deadline, conn.recv()) => match r {
            Ok(Ok(m)) => Ok(m),
            Ok(Err(e)) => Err(Ended::Link(e)),
            Err(_) => Err(fail(conn, cut, timeout_close()).await),
        },
    }
}

/// Runs the responder side on `cut`'s link; `admit` decides after message 1 (Go's `AdmitFunc`) and learns whether its
/// payload is [`canonical`]. A payload with a grant reaches `admit` only when Go reads its line alike, and then as
/// canonical.
pub(crate) async fn respond(
    cut: &Arc<Cut>,
    conn: &BoxConn,
    policy: &ResponderPolicy,
    id: &PenIdentity,
    admit: impl FnOnce(&Message1, bool) -> Admit,
) -> Result<Secure, Ended> {
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let raw = next(conn, cut, deadline).await?;
    let m1 = match read_message1(policy, id, &raw) {
        Ok(m) => m,
        Err(c) => return Err(fail(conn, cut, c).await),
    };
    let exact = match admissible(policy, id, &raw, m1.payload()) {
        Ok(exact) => exact,
        Err(c) => return Err(fail(conn, cut, c).await),
    };
    let decision = admit(&m1, exact);
    let answer = match m1.answer(id, decision) {
        Ok(a) => a,
        Err(c) => return Err(fail(conn, cut, c).await),
    };
    tokio::select! {
        biased;
        () = cut.cut_done() => return Err(cut_err(cut)),
        r = timeout_at(deadline, conn.send(&answer.message2)) => match r {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(Ended::Link(e)),
            Err(_) => return Err(fail(conn, cut, timeout_close()).await),
        },
    }
    let mut confirming = answer.confirming;
    // The plaintext of each confirmation record, as Go's Recv counts it: the KEM ciphertext of a hybrid session, then
    // the empty confirmation.
    let mut counted = Vec::with_capacity(2);
    loop {
        let record = next(conn, cut, deadline).await?;
        match confirming.on_record(&record) {
            Confirm::More(c) => {
                counted.push(MLKEM768_CT_LEN);
                confirming = *c;
            }
            Confirm::Established(e) => {
                // A link cut while the confirmation was in flight never becomes a session.
                if cut.code().is_some() {
                    return Err(cut_err(cut));
                }
                counted.push(0);
                if e.raise_queue {
                    conn.set_queue_limit(MAX_QUEUED);
                }
                return Ok(Secure::new(
                    Arc::clone(cut),
                    e.session,
                    e.payload,
                    false,
                    &counted,
                ));
            }
            Confirm::Close(c) => return Err(fail(conn, cut, c).await),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_counts_every_byte_go_or_the_phone_would_write() {
        let mut p = SessionPayload::tcp(22);
        let line = encode_payload_line(&p).unwrap();
        assert!(canonical(&p, line.len()));
        // one more member (V, assertion, a duplicate) or a space: longer than the parsed payload
        assert!(!canonical(&p, line.len() + 6));
        assert!(!canonical(&p, line.len() + 1));
        // the review's case: an unused name of two '<' (Go would write 10 more bytes) and a case-variant V=12345
        // (10 bytes the decoder drops) must not pass for the escaped spelling
        p.stream = "service".into();
        p.port = None;
        p.name = Some("<<".into());
        let line = encode_payload_line(&p).unwrap();
        assert!(canonical(&p, line.len()));
        assert!(!canonical(&p, line.len() + 10));
    }

    /// X-2 review: a grant missing a member is written back with that member's default, which can make up for the bytes
    /// of a member the decoder drops. Here the grant lacks `"v":0,` (6 bytes) and the payload carries a case-variant
    /// `,"V":2` (6 bytes) that Go reads last and refuses (`session.go:503-504`): the lengths match, so length alone would
    /// admit a member's TCP session Go closes 4400.
    #[test]
    fn a_sparse_grant_cannot_hide_a_dropped_member() {
        let mut full = SessionPayload::tcp(22);
        full.temp_web_grant = Some(Default::default());
        let written = String::from_utf8(encode_payload_line(&full).unwrap()).unwrap();
        let sparse = written
            .replacen(r#"{"v":0,"#, "{", 1)
            .replacen("}}\n", r#"},"V":2}"#, 1);
        assert_eq!(sparse.len() + 1, written.len(), "{sparse}");
        let parsed: SessionPayload = serde_json::from_str(&sparse).unwrap();
        assert_eq!(parsed, full);
        assert!(!canonical(&parsed, sparse.len() + 1));
        // The length never proves a grant; the line read as Go reads it does: Go refuses `V` 2, takes the full line.
        assert!(!canonical(&full, written.len()));
        assert_eq!(
            go_reading(format!("{sparse}\n").as_bytes(), &parsed),
            GoReading::Refused
        );
        assert_eq!(go_reading(&written.into_bytes(), &full), GoReading::Same);
    }

    /// A grant payload of the X-2 shape: `{"v":1,"stream":"service","name":"goat2","tempWebGrant":<g><tail>}`.
    fn grant_line(g: &str, tail: &str) -> String {
        format!(r#"{{"v":1,"stream":"service","name":"goat2","tempWebGrant":{g}{tail}}}"#) + "\n"
    }

    const GRANT: &str = r#"{"v":1,"grantId":"g1","accountId":"acc1","meshId":"m1","targetNodeId":"n1","sessionId":"s1","nonce":"nn","origin":"https://web.example","webSignPub":"A","webNoisePub":"B","scope":"read","issuedAtMs":1,"expiresAtMs":2,"idleTimeoutMs":3,"approverPhoneId":"p1","approverSignPub":"C","sig":"S"}"#;

    /// Each line with Go's verdict, from Go's own `decodeLine` and `rekeyOf` (`tests/p2h3_grants.rs` runs Go on the same
    /// shapes live): duplicates and case variants Go takes, `ſ` folding to `s`, `null` clearing the grant, the
    /// repeated grant object merged, and the two lines Go refuses. `None`: this node's decoder refuses the line before
    /// admission (a repeated member, P1-A-D3), where Go reads the last one.
    #[test]
    fn grant_lines_are_read_as_go_reads_them() {
        let open = &GRANT[..GRANT.len() - 1];
        let cases = [
            ("plain", grant_line(GRANT, ""), Some(GoReading::Same)),
            (
                "repeated member, the signed value last",
                grant_line(
                    &GRANT.replacen(r#"{"v":1,"#, r#"{"idleTimeoutMs":9,"v":1,"#, 1),
                    "",
                ),
                Some(GoReading::Same),
            ),
            (
                "repeated member, another value last (both read 9)",
                grant_line(&format!(r#"{open},"idleTimeoutMs":9}}"#), ""),
                Some(GoReading::Same),
            ),
            (
                "sparse grant and V 2",
                grant_line(&GRANT.replacen(r#"{"v":1,"#, "{", 1), r#","V":2"#),
                Some(GoReading::Refused),
            ),
            (
                "case variant with another value",
                grant_line(&format!(r#"{open},"GrantId":"zz"}}"#), ""),
                Some(GoReading::Differs),
            ),
            (
                "case variant with the same value",
                grant_line(&format!(r#"{open},"GRANTID":"g1"}}"#), ""),
                Some(GoReading::Same),
            ),
            (
                "case variant of the wrong type",
                grant_line(&format!(r#"{open},"Nonce":5}}"#), ""),
                Some(GoReading::Refused),
            ),
            (
                "case variant null grant",
                grant_line(GRANT, r#","TempWebGrant":null"#),
                Some(GoReading::Differs),
            ),
            (
                "case variant stream",
                grant_line(GRANT, r#","Stream":"tcp""#),
                Some(GoReading::Differs),
            ),
            (
                "case variant grant string",
                grant_line(GRANT, r#","TEMPWEBGRANT":"x""#),
                Some(GoReading::Refused),
            ),
            (
                "case variant grant of the wrong type, a case variant null, then the grant",
                grant_line(GRANT, "").replacen(
                    r#""tempWebGrant":"#,
                    r#""TempWebGrant":{"nonce":5},"TEMPWEBGRANT":null,"tempWebGrant":"#,
                    1,
                ),
                Some(GoReading::Refused),
            ),
            (
                "case variant grant of the right type, a case variant null, then the grant",
                grant_line(GRANT, "").replacen(
                    r#""tempWebGrant":"#,
                    r#""TempWebGrant":{"nonce":"x"},"TEMPWEBGRANT":null,"tempWebGrant":"#,
                    1,
                ),
                Some(GoReading::Same),
            ),
            (
                "long s",
                grant_line(&format!(r#"{open},"\u017fig":"T"}}"#), ""),
                Some(GoReading::Differs),
            ),
            (
                "repeated stream",
                grant_line(GRANT, "").replacen(
                    r#""stream":"service","#,
                    r#""stream":"service","stream":"service","#,
                    1,
                ),
                None,
            ),
            (
                "repeated grant",
                grant_line(GRANT, r#","tempWebGrant":{"nonce":"other"}"#),
                None,
            ),
        ];
        for (name, line, want) in cases {
            let parsed = serde_json::from_str::<SessionPayload>(line.trim_end()).ok();
            assert_eq!(
                parsed.as_ref().map(|p| go_reading(line.as_bytes(), p)),
                want,
                "{name}: {line}"
            );
        }
    }

    /// X-2's Go vectors (`session-payload-credentials.json`, Go's `json.Unmarshal` into `session.Payload` and
    /// `json.Marshal` of the result) as the oracle: every decode case this node parses with a grant is read `Same`
    /// exactly when Go accepts it and Go's own output parses back to the same payload, `Refused` when Go refuses it, and
    /// `Differs` otherwise.
    #[test]
    fn the_go_vectors_agree() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../goat2-pen-proto/tests/vectors/session-payload-credentials.json"
        );
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut checked = 0;
        for c in doc["cases"].as_array().unwrap() {
            let Some(input) = c["input"].as_str() else {
                continue;
            };
            let body = input.trim_end_matches('\n');
            let Ok(parsed) = serde_json::from_str::<SessionPayload>(body) else {
                continue;
            };
            if parsed.temp_web_grant.is_none() {
                continue;
            }
            let want = match c["out"].as_str() {
                None => GoReading::Refused,
                Some(out) => match serde_json::from_str::<SessionPayload>(out.trim_end()) {
                    Ok(go) if go == parsed => GoReading::Same,
                    _ => GoReading::Differs,
                },
            };
            assert_eq!(c["ok"].as_bool(), Some(want != GoReading::Refused), "{c}");
            assert_eq!(
                go_reading(format!("{body}\n").as_bytes(), &parsed),
                want,
                "{c}"
            );
            checked += 1;
        }
        assert_eq!(checked, 19, "every grant case this node parses");
    }
}
