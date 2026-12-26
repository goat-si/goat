//! Whole sessions between this crate's initiator and Go's reference responder (`pen/internal/interoptest`, built at goat2
//! 2b747c0bf5, before `pen/` was retired), replayed from `go_recorded/responder_sessions.json`.
//!
//! The initiator ran with fixed keys, so every byte it sends is determined by what it received. The replay hands it Go's
//! recorded messages: it must send exactly the bytes Go accepted then, and read Go's answers as Go meant them: the hybrid
//! and the classical handshake, both channels, the rekey offer, the stream records of an inner WebSocket upgrade with a
//! text echo and a binary answer, the direct-address answer, the explained and plain refusals and the refused handshakes.

use goat2_mobile_transport::pen::identity::{PenIdentity, decode_b64url, encode_b64url};
use goat2_mobile_transport::pen::noise::{
    InitiatorHandshake, KIND_SESSION, NEGOTIATED_REKEY_INTERVAL, NoiseError, NoiseSession, PqMode,
    SessionPayload,
};
use goat2_mobile_transport::pen::stream::{PenStreamState, StreamRecord};
use goat2_mobile_transport::pen::wire::ChannelTag;
use serde_json::Value;

const EPHEMERAL: [u8; 32] = [0x66; 32];
const KEM_RANDOM: [u8; 32] = [0xcd; 32];
/// The masking key of every frame this client sends (RFC 6455 section 5.3).
const MASK: [u8; 4] = [1, 2, 3, 4];

fn client() -> PenIdentity {
    PenIdentity::from_seeds([0x33; 32], [0x44; 32]).unwrap()
}

/// One recorded message, in order: `>` to Go, `<` from Go, `x` Go's close code.
struct Tape<'a> {
    name: &'a str,
    events: std::slice::Iter<'a, Value>,
    live: Option<Live>,
}

/// PEN_GO_RECORD: the same steps against Go's `interoptest` binary, noted as they happen.
struct Live {
    ws: tokio_tungstenite::tungstenite::WebSocket<std::net::TcpStream>,
    noted: Vec<Value>,
}

impl Tape<'_> {
    fn event(&mut self) -> (&str, &str) {
        let e = self.events.next();
        let e = e.unwrap_or_else(|| panic!("{}: the recording ended", self.name));
        e.as_str().unwrap().split_at(1)
    }

    fn send(&mut self, bytes: &[u8]) {
        if let Some(l) = &mut self.live {
            use tokio_tungstenite::tungstenite::Message;
            l.ws.send(Message::binary(bytes.to_vec())).unwrap();
            l.noted.push(format!(">{}", encode_b64url(bytes)).into());
            return;
        }
        let name = self.name;
        let (to, recorded) = self.event();
        assert_eq!(to, ">", "{name}: Go expected a message");
        assert_eq!(encode_b64url(bytes), recorded, "{name}: what Go accepted");
    }

    /// Go's next message, or its close code.
    fn recv(&mut self) -> Result<Vec<u8>, u16> {
        if let Some(l) = &mut self.live {
            use tokio_tungstenite::tungstenite::Message;
            return match l.ws.read().unwrap() {
                Message::Binary(b) => {
                    l.noted.push(format!("<{}", encode_b64url(&b)).into());
                    Ok(b.to_vec())
                }
                Message::Close(Some(f)) => {
                    let code = u16::from(f.code);
                    l.noted.push(format!("x{code}").into());
                    Err(code)
                }
                m => panic!("{m:?}"),
            };
        }
        let name = self.name;
        match self.event() {
            ("<", b) => Ok(decode_b64url(b).unwrap()),
            ("x", code) => Err(code.parse().unwrap()),
            other => panic!("{name}: {other:?} is not from Go"),
        }
    }
}

/// Sends `plain` as DATA records.
fn send_data(t: &mut Tape<'_>, s: &mut NoiseSession, stream: &mut PenStreamState, plain: &[u8]) {
    stream.on_send_data(plain.len()).unwrap();
    let record = StreamRecord::Data(plain.to_vec()).encode().unwrap();
    t.send(&s.send.encrypt_record(&record).unwrap());
}

/// Reads Go's records until `n` bytes of the inner stream arrived; credits are applied on the way.
fn read_data(
    t: &mut Tape<'_>,
    s: &mut NoiseSession,
    stream: &mut PenStreamState,
    done: impl Fn(&[u8]) -> bool,
) -> Vec<u8> {
    let mut got = Vec::new();
    while !done(&got) {
        let record = t
            .recv()
            .unwrap_or_else(|c| panic!("{}: closed {c}", t.name));
        let plain = s.recv.decrypt_record(&record).unwrap();
        let taken = stream.on_recv_record(&plain).unwrap();
        got.extend(taken.data.unwrap_or_default());
    }
    got
}

/// A client's masked WebSocket frame with a short payload.
fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0x80 | opcode, 0x80 | u8::try_from(payload.len()).unwrap()];
    f.extend(MASK);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ MASK[i % 4]));
    f
}

/// The inner WebSocket as the phone uses it: the upgrade, a text echo, a binary answer and a clean close.
fn inner_websocket(t: &mut Tape<'_>, s: &mut NoiseSession) {
    let mut stream = PenStreamState::default();
    let upgrade = "GET /ws HTTP/1.1\r\nHost: node\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
                   Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    send_data(t, s, &mut stream, upgrade.as_bytes());
    let head = read_data(t, s, &mut stream, |b| b.ends_with(b"\r\n\r\n"));
    let head = String::from_utf8(head).unwrap();
    assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
    assert!(
        head.contains("Sec-Websocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"),
        "{head}"
    );
    let text = b"hello-from-rust-pen";
    let z1 = b"Z1compressed-payload";
    for (sent, answer) in [
        (frame(1, text), [&[0x81, 19][..], text].concat()),
        (
            frame(1, b"SEND_Z1:compressed-payload"),
            [&[0x82, 20][..], z1].concat(),
        ),
        (
            frame(2, &[0x5a, 0x31, 0xff]),
            vec![0x82, 3, 0x5a, 0x31, 0xff],
        ),
        (
            frame(1, b"CLOSE_CLEAN"),
            [&[0x88, 5, 0x03, 0xe8][..], b"bye"].concat(),
        ),
    ] {
        send_data(t, s, &mut stream, &sent);
        assert_eq!(
            read_data(t, s, &mut stream, |b| b.len() >= answer.len()),
            answer
        );
    }
}

struct Case {
    name: &'static str,
    channel: ChannelTag,
    pq: PqMode,
    rekey: bool,
    payload: SessionPayload,
    want: Want,
}

enum Want {
    InnerWebSocket {
        hybrid: bool,
    },
    DirectAddrs,
    /// Go closed 4401, after a message 2 naming the reason when there is one.
    Refused(Option<&'static str>),
    /// Go closed with this code before any admission.
    Closed(u16),
}

fn cases() -> Vec<Case> {
    use ChannelTag::{Dev, Release};
    let case = |name, channel, pq, rekey, payload, want| Case {
        name,
        channel,
        pq,
        rekey,
        payload,
        want,
    };
    let service = |name: &str| SessionPayload::service(name, true);
    let mut addrs = SessionPayload::service("goat2", true);
    addrs.stream = "addrs".into();
    let ws = |hybrid| Want::InnerWebSocket { hybrid };
    let (prefer, off, require) = (PqMode::Prefer, PqMode::Off, PqMode::Require);
    vec![
        case("hybrid", Release, prefer, true, service("echo"), ws(true)),
        case(
            "hybrid-no-rekey",
            Release,
            prefer,
            false,
            service("echo"),
            ws(true),
        ),
        case("classical", Release, off, true, service("echo"), ws(false)),
        case("dev-require", Dev, require, true, service("echo"), ws(true)),
        case("addrs", Release, prefer, true, addrs, Want::DirectAddrs),
        case(
            "unlisted",
            Release,
            prefer,
            true,
            service("refuse-unlisted"),
            Want::Refused(Some("unlisted")),
        ),
        case(
            "unregistered",
            Release,
            prefer,
            true,
            service("refuse-unregistered"),
            Want::Refused(Some("unregistered")),
        ),
        case(
            "unknown",
            Release,
            prefer,
            true,
            service("refuse-unknown"),
            Want::Refused(Some("policy_block")),
        ),
        case(
            "plain",
            Release,
            prefer,
            true,
            service("refuse-plain"),
            Want::Refused(None),
        ),
        case(
            "not-asked",
            Release,
            prefer,
            true,
            SessionPayload::service("refuse-unlisted", false),
            Want::Refused(None),
        ),
        case(
            "release-to-dev",
            Release,
            require,
            true,
            service("echo"),
            Want::Closed(4400),
        ),
        case(
            "classical-to-require",
            Dev,
            off,
            true,
            service("echo"),
            Want::Closed(4400),
        ),
    ]
}

#[test]
fn the_initiator_and_go_understand_each_other() {
    let recorded: Value =
        serde_json::from_str(include_str!("go_recorded/responder_sessions.json")).unwrap();
    let cases = cases();
    let go = std::env::var_os("PEN_GO_RECORD");
    let mut out = serde_json::Map::new();
    if go.is_none() {
        assert_eq!(recorded.as_object().unwrap().len(), cases.len());
    }
    for c in cases {
        let (mut child, mut live, mut fresh) = (None, None, Value::Null);
        if let Some(bin) = &go {
            use std::io::BufRead as _;
            let (ch, pq) = match c.name {
                "dev-require" | "release-to-dev" | "classical-to-require" => ("dev", "require"),
                _ => ("release", "prefer"),
            };
            let mut p = std::process::Command::new(bin)
                .args(["-channel", ch, "-pq", pq])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut line = String::new();
            std::io::BufReader::new(p.stdout.take().unwrap())
                .read_line(&mut line)
                .unwrap();
            let w: Vec<&str> = line.split_whitespace().collect();
            let tcp = std::net::TcpStream::connect(w[1]).unwrap();
            let url = format!("ws://{}/v1/client/{}", w[1], w[2]);
            let (ws, _) = tokio_tungstenite::tungstenite::client(url, tcp).unwrap();
            live = Some(Live {
                ws,
                noted: Vec::new(),
            });
            fresh =
                serde_json::json!({ "addr": w[1], "nodeId": w[2], "noisePub": w[3], "events": [] });
            child = Some(p);
        }
        let session = if go.is_some() {
            &fresh
        } else {
            &recorded[c.name]
        };
        let mut t = Tape {
            name: c.name,
            events: session["events"].as_array().unwrap().iter(),
            live,
        };
        let node_id = session["nodeId"].as_str().unwrap();
        let noise = decode_b64url(session["noisePub"].as_str().unwrap()).unwrap();
        let noise: [u8; 32] = noise.try_into().unwrap();
        let (hs, m1) = InitiatorHandshake::start_with_ephemeral(
            c.channel,
            KIND_SESSION,
            node_id,
            noise,
            &client(),
            None,
            &c.payload,
            c.pq,
            c.rekey,
            EPHEMERAL,
        )
        .unwrap();
        t.send(&m1);
        let answer = t.recv();
        if let Want::Closed(code) = c.want {
            assert_eq!(answer, Err(code), "{}", c.name);
        } else if let Want::Refused(None) = c.want {
            assert_eq!(answer, Err(4401), "{}", c.name);
        } else {
            let read = hs.read_message2_with_kem_random(&answer.unwrap(), KEM_RANDOM);
            match (c.want, read) {
                (Want::Refused(Some(want)), Err(NoiseError::ExplainedRefusal { reason })) => {
                    assert_eq!(reason, want, "{}", c.name);
                    assert_eq!(t.recv(), Err(4401), "{}", c.name);
                }
                (want, Ok(pending)) => {
                    let (records, mut s) = pending.confirm().unwrap();
                    records.iter().for_each(|r| t.send(r));
                    assert_eq!(
                        s.rekey_interval == NEGOTIATED_REKEY_INTERVAL,
                        c.rekey,
                        "{}",
                        c.name
                    );
                    match want {
                        Want::InnerWebSocket { hybrid } => {
                            assert_eq!(s.hybrid, hybrid, "{}", c.name);
                            inner_websocket(&mut t, &mut s);
                        }
                        Want::DirectAddrs => {
                            let line = s.recv.decrypt_record(&t.recv().unwrap()).unwrap();
                            let addrs = format!("{{\"v\":1,\"addrs\":[{}]}}\n", session["addr"]);
                            assert_eq!(String::from_utf8(line).unwrap(), addrs);
                            assert_eq!(t.recv(), Err(1000));
                        }
                        _ => panic!("{}: admitted", c.name),
                    }
                }
                (_, Err(e)) => panic!("{}: {e:?}", c.name),
            }
        }
        assert!(t.events.next().is_none(), "{}: more was recorded", c.name);
        if let Some(l) = t.live.take() {
            let mut session = fresh.clone();
            session["events"] = l.noted.into();
            out.insert(c.name.into(), session);
            let mut p = child.take().unwrap();
            p.kill().unwrap();
            p.wait().unwrap();
        }
    }
    if go.is_some() {
        let to = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/go_recorded/responder_sessions.json");
        std::fs::write(
            to,
            serde_json::to_string_pretty(&Value::Object(out)).unwrap() + "\n",
        )
        .unwrap();
    }
}
