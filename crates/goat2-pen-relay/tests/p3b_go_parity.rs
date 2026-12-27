//! Lane P3-B against the Go relay: each scenario runs step by step on the tunnel paths (over `p3b_support::ModelRoom`),
//! and after every step what the uplink and each tunnel socket received must be what they received from a real Go
//! `goat2-pen relay serve --plain --enable-v2-tunnel`, recorded in `go_recorded/p3b_go_parity.json`. Go was driven over
//! WebSockets, and no socket got more from it at a scenario's end. Each socket's events are compared in order, except that
//! a run of CLOSE frames toward the uplink is compared as a set, because Go walks a tunnel's streams in map order when it
//! closes them.
#![cfg(unix)]

mod p3b_support;
mod recorded;

use goat2_pen_proto::wire::MuxFrame;
use goat2_pen_relay::room::RoomConfig;
use goat2_pen_relay::tunnel::TunnelConfig;
use p3b_support::{Ev, ModelRoom};

/// One step, as both rooms take it.
#[derive(Clone, Debug)]
enum Step {
    /// A new tunnel socket (they are numbered in order).
    Tunnel,
    /// A binary message from tunnel `i`.
    Frame(usize, Vec<u8>),
    /// The node's DATA or CLOSE for a room SID.
    NodeData(u32, Vec<u8>),
    NodeClose(u32, u16),
    /// Tunnel `i` closes with a code, or its connection drops (`None`).
    TunnelGone(usize, Option<u16>),
    /// The uplink's connection drops.
    DropUplink,
}

fn open(t: usize, sid: u32) -> Step {
    Step::Frame(t, MuxFrame::open(sid).encode())
}

fn data(t: usize, sid: u32, b: &[u8]) -> Step {
    Step::Frame(t, MuxFrame::data(sid, b.to_vec()).encode())
}

fn close(t: usize, sid: u32, code: u16) -> Step {
    Step::Frame(t, MuxFrame::close(sid, code).encode())
}

/// Go walks a tunnel's streams in map order when it closes them, so each run of consecutive CLOSE frames toward the
/// uplink is compared as a set; every other event keeps its order.
fn close_runs_sorted(mut v: Vec<Ev>) -> Vec<Ev> {
    let mut i = 0;
    while i < v.len() {
        let mut j = i;
        while j < v.len() && matches!(v[j], Ev::Close(..)) {
            j += 1;
        }
        v[i..j].sort();
        i = j.max(i + 1);
    }
    v
}

/// An event as the recording writes it: a long payload as its length and digest.
fn told(ev: &Ev) -> String {
    match ev {
        Ev::Open(sid) => format!("open {sid}"),
        Ev::Data(sid, b) if b.len() > 64 => {
            format!("data {sid} {} bytes {}", b.len(), recorded::sha256(b))
        }
        Ev::Data(sid, b) => format!("data {sid} {:?}", String::from_utf8_lossy(b)),
        Ev::Close(sid, code) => format!("close {sid} {code}"),
        Ev::Closed(code) => format!("closed {code}"),
    }
}

/// Run `steps` on the model, comparing what every socket got after every step with what Go's sockets got.
fn differential(name: &str, steps: Vec<Step>) {
    let given = serde_json::json!(recorded::sha256(format!("{steps:?}").as_bytes()));
    let go = recorded::go_answer("p3b_go_parity", name, &given);
    let go: Vec<Vec<String>> = serde_json::from_value(go).unwrap();
    assert_eq!(go.len(), steps.len(), "{name}: steps");
    let mut up_gone = false;
    // The buckets do not refill: Go ran each scenario's opens in one burst.
    let mut rm = ModelRoom::new(
        TunnelConfig {
            enable_v2: true,
            ..TunnelConfig::default()
        },
        RoomConfig::default(),
    );
    let mut gone: Vec<bool> = Vec::new();
    let mut compared = 0usize;
    for (i, (step, want)) in steps.iter().zip(go).enumerate() {
        let mut skip_tunnel = None;
        match step.clone() {
            Step::Tunnel => {
                rm.add_tunnel(ModelRoom::sock("127.0.0.1", false));
                gone.push(false);
            }
            Step::Frame(t, b) => rm.frame(t, &b),
            Step::NodeData(sid, b) => rm.node_data(sid, &b),
            Step::NodeClose(sid, code) => rm.node_close(sid, code),
            Step::TunnelGone(t, code) => {
                rm.tunnel_gone(t, code.unwrap_or(1006));
                gone[t] = true;
                // What the closing side gets back is the WebSocket library's echo (P3-A's transport).
                skip_tunnel = Some(t);
            }
            Step::DropUplink => {
                rm.drop_uplink();
                up_gone = true;
            }
        }
        let mut got = Vec::new();
        let up = close_runs_sorted(rm.take_uplink());
        if !up_gone {
            got.extend(up.iter().map(|e| format!("uplink: {}", told(e))));
        }
        for (t, gone) in gone.iter_mut().enumerate() {
            let tunnel = rm.take_tunnel(t);
            if skip_tunnel == Some(t) || *gone {
                continue;
            }
            got.extend(tunnel.iter().map(|e| format!("tunnel {t}: {}", told(e))));
            *gone = tunnel.iter().any(|e| matches!(e, Ev::Closed(_)));
        }
        assert_eq!(got, want, "{name}: step {i} {step:?} (Rust left, Go right)");
        compared += got.len();
    }
    assert!(compared > 0, "{name}: compared nothing");
}

/// SID mapping both ways, client and node closes with their code rules, frames for unknown or closed SIDs, the
/// tunnel closing with a code and dropping, the uplink dropping, and a tunnel to an offline node.
#[test]
fn p3b_go_parity_lifecycle_and_close_codes() {
    let mut s = vec![Step::Tunnel];
    for sid in [10, 20, 30] {
        s.push(open(0, sid));
    }
    for (sid, rsid) in [(10u32, 1u32), (20, 2), (30, 3)] {
        s.push(Step::NodeData(rsid, format!("hello-{sid}").into_bytes()));
    }
    s.extend([
        data(0, 10, b"from-10"),
        data(0, 20, b"from-20"),
        data(0, 10, &[b'z'; 50_000]),
        Step::NodeData(3, vec![b'y'; 50_000]),
        close(0, 10, 4000),
        Step::NodeClose(2, 4001),
        data(0, 30, b"still-alive"),
        data(0, 99, b"nobody"),
        close(0, 99, 4000),
        Step::NodeData(1, b"closed".to_vec()),
        Step::NodeClose(1, 4000),
    ]);
    // Client closes: 999 and 5000 reach the uplink as 1000, 1001 and 1006 as they are.
    for (sid, code) in [(40, 999), (41, 1001), (42, 1006), (43, 5000), (44, 3000)] {
        s.push(open(0, sid));
        s.push(close(0, sid, code));
    }
    // Node closes reach the tunnel as sendable codes: 1001 and 2999 as 1000.
    s.extend([
        open(0, 50),
        Step::NodeClose(9, 1001),
        open(0, 51),
        Step::NodeClose(10, 2999),
        open(0, 52),
        Step::NodeClose(11, 4999),
        Step::TunnelGone(0, Some(4000)),
        Step::Tunnel,
        open(1, 100),
        open(1, 200),
        Step::NodeData(12, b"answered".to_vec()),
        Step::TunnelGone(1, None),
        Step::Tunnel,
        open(2, 1),
        open(2, 2),
        Step::DropUplink,
        Step::Tunnel,
    ]);
    differential("lifecycle", s);
}

/// Every frame `onTunnelFrame` refuses closes the tunnel 4402 and tells the uplink about each stream.
#[test]
fn p3b_go_parity_protocol_errors() {
    let bad: [&[u8]; 9] = [
        &[1, 1, 0, 0, 0],
        &[1, 0, 0, 0, 0],
        &[1, 2],
        &[1, 9, 0, 0, 0, 0xaa],
        &[3, 1, 0, 0, 0, 1],
        &[3, 1, 0, 0, 0, 1, 2, 3],
        &[4, 1, 0, 0, 0],
        &[7, 1, 0, 0, 0],
        &[9, 1, 0, 0, 0],
    ];
    let mut s = Vec::new();
    for (t, b) in bad.iter().enumerate() {
        s.extend([Step::Tunnel, open(t, 1), open(t, 2)]);
        s.push(Step::Frame(t, b.to_vec()));
    }
    differential("protocol errors", s);
}

/// The per-node pending cap across two tunnels from one source: past 128 pending streams the oldest goes 4429. Another
/// tunnel's stream costs the opener nothing; its own cost a token of its rejected-open bucket (burst 16), and the
/// seventeenth own eviction at once closes it 4429 with every stream it still had.
#[test]
fn p3b_go_parity_pending_evictions_and_the_reject_bucket() {
    let mut s = vec![Step::Tunnel, Step::Tunnel];
    for sid in 1..=100 {
        s.push(open(0, sid));
    }
    for sid in 1..=28 {
        s.push(open(1, sid));
    }
    // 128 pending: tunnel 1 evicts tunnel 0's oldest twice and pays nothing.
    s.push(open(1, 29));
    s.push(open(1, 30));
    // Tunnel 0 now evicts its own oldest each time: sixteen pass, the seventeenth closes it.
    for sid in 101..=117 {
        s.push(open(0, sid));
    }
    s.push(Step::TunnelGone(1, Some(1000)));
    differential("pending evictions", s);
}
