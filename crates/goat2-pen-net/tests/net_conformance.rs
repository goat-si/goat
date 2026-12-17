//! P1-D conformance: `pen/conformance-vectors/04-pathrace-selection.json` through the plan, `pen/protocol/vectors/
//! stream.json` through the splice, and the Go-written `pen/conformance-vectors/host/net-*.json` (constants, the
//! traffic window, the direct listener's private peers).

mod common;

use goat2_pen_net::clock::ManualClock;
use goat2_pen_net::conn::{BoxConn, CONFIRMED_QUEUE_LIMIT, LinkError, pipe};
use goat2_pen_net::direct::private_peer;
use goat2_pen_net::limits::{self, Value};
use goat2_pen_net::pathrace::plan::{
    HeadStarts, PathKind, RaceEvent, RaceOutcome, evaluate, plan_candidates, schedule,
};
use goat2_pen_net::splice::{TYPE_CREDIT, TYPE_DATA, TYPE_FIN, splice};
use goat2_pen_net::traffic::Window;
use serde::Deserialize;
use std::time::{Duration, UNIX_EPOCH};

fn read<T: for<'de> Deserialize<'de>>(rel: &str) -> T {
    let path = common::repo_root().join(rel);
    let raw =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("parse {rel}: {e}"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PathraceFile {
    direct_head_start_ms: u64,
    primary_head_start_ms: u64,
    fallback_head_start_ms: u64,
    max_relay_winners: usize,
    dedup_cases: Vec<DedupCase>,
    schedule_cases: Vec<ScheduleCase>,
    transition_cases: Vec<TransitionCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DedupCase {
    name: String,
    direct_in: Vec<String>,
    relays_in: Vec<String>,
    fallback_in: Vec<String>,
    expected_out: Vec<DedupOut>,
}

#[derive(Deserialize)]
struct DedupOut {
    url: String,
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleCase {
    name: String,
    relay_won_last: bool,
    has_direct: bool,
    relay_count: usize,
    has_fallback: bool,
    direct_start_ms: u64,
    primary_relay_start_ms: u64,
    secondary_relay_start_ms: u64,
    fallback_start_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransitionCase {
    name: String,
    initial_relay_won_last: bool,
    events: Vec<TransitionEvent>,
    expected_outcome: String,
    expected_relay_won_last: bool,
    aborts_race_immediately: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransitionEvent {
    kind: String,
    #[serde(default)]
    path_kind: String,
    #[serde(default)]
    code: u16,
    #[serde(default)]
    reason: String,
}

#[test]
fn vector_04_pathrace_selection_through_the_plan() {
    let f: PathraceFile = read("pen/conformance-vectors/04-pathrace-selection.json");
    let h = HeadStarts::default();
    assert_eq!(h.direct, Duration::from_millis(f.direct_head_start_ms));
    assert_eq!(h.primary, Duration::from_millis(f.primary_head_start_ms));
    assert_eq!(h.fallback, Duration::from_millis(f.fallback_head_start_ms));
    assert_eq!(limits::MAX_RELAY_WINNERS, f.max_relay_winners);
    for c in &f.dedup_cases {
        let got: Vec<(String, &str)> = plan_candidates(&c.direct_in, &c.relays_in, &c.fallback_in)
            .into_iter()
            .map(|p| (p.url, p.kind.as_str()))
            .collect();
        let want: Vec<(String, &str)> = c
            .expected_out
            .iter()
            .map(|o| (o.url.clone(), o.kind.as_str()))
            .collect();
        assert_eq!(got, want, "{}", c.name);
    }
    for c in &f.schedule_cases {
        let s = schedule(
            &h,
            c.relay_won_last,
            c.has_direct,
            c.relay_count,
            c.has_fallback,
        );
        let ms = |d: Duration| u64::try_from(d.as_millis()).expect("ms");
        assert_eq!(
            (
                ms(s.direct),
                ms(s.primary_relay),
                ms(s.secondary_relay),
                ms(s.fallback)
            ),
            (
                c.direct_start_ms,
                c.primary_relay_start_ms,
                c.secondary_relay_start_ms,
                c.fallback_start_ms
            ),
            "{}",
            c.name
        );
    }
    for c in &f.transition_cases {
        let kind = |k: &str| match k {
            "direct" => PathKind::Direct,
            "secondary_relay" => PathKind::SecondaryRelay,
            "fallback" => PathKind::Fallback,
            _ => PathKind::PrimaryRelay,
        };
        let events: Vec<RaceEvent> = c
            .events
            .iter()
            .map(|e| match e.kind.as_str() {
                "direct_win" => RaceEvent::DirectWin,
                "relay_win" => RaceEvent::RelayWin,
                "direct_close" => RaceEvent::DirectClose(e.code),
                "relay_close" => RaceEvent::RelayClose(e.code),
                "explained_refusal" => {
                    RaceEvent::ExplainedRefusal(kind(&e.path_kind), e.reason.clone())
                }
                "bad_msg2" => RaceEvent::BadMessage2,
                "direct_confirm_fail" => RaceEvent::DirectConfirmFail,
                "cancel_before_confirm" => RaceEvent::CancelBeforeConfirm,
                "cancel_after_confirm" => RaceEvent::CancelAfterConfirm,
                "forget_node" => RaceEvent::ForgetNode,
                "forget_all" => RaceEvent::ForgetAll,
                other => panic!("unknown event {other}"),
            })
            .collect();
        let (outcome, won, aborted) = evaluate(c.initial_relay_won_last, &events);
        let outcome = match outcome {
            RaceOutcome::Continue => "continue",
            RaceOutcome::Direct => "direct",
            RaceOutcome::Relay => "relay",
            RaceOutcome::Refused => "refused",
            RaceOutcome::RetryRelayOnly => "retry_relay_only",
            RaceOutcome::Canceled => "canceled",
        };
        assert_eq!(
            (outcome, won, aborted),
            (
                c.expected_outcome.as_str(),
                c.expected_relay_won_last,
                c.aborts_race_immediately
            ),
            "{}",
            c.name
        );
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConstantsFile {
    constants: Vec<Constant>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Constant {
    name: String,
    duration_ns: Option<u64>,
    count: Option<u64>,
}

#[test]
fn every_exported_go_constant_is_in_the_table_with_go_s_value() {
    let f: ConstantsFile = read("pen/conformance-vectors/host/net-constants.json");
    assert!(
        f.constants.len() >= 40,
        "the Go vector lists the exported constants"
    );
    for c in &f.constants {
        let row = limits::lookup(&c.name)
            .unwrap_or_else(|| panic!("{} has no row in the constants table", c.name));
        let want = match (c.duration_ns, c.count) {
            (Some(ns), None) => Value::Duration(Duration::from_nanos(ns)),
            (None, Some(n)) => Value::Count(n),
            _ => panic!("{}: one of durationNs or count", c.name),
        };
        assert_eq!(row.value, want, "{} ({})", c.name, row.go);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrafficFile {
    start_unix: u64,
    steps: Vec<TrafficStep>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrafficStep {
    #[serde(default)]
    advance_ns: i64,
    add: Option<TrafficAdd>,
    #[serde(default)]
    err: String,
    #[serde(default)]
    read: bool,
    #[serde(default)]
    totals: Vec<TrafficTotal>,
    #[serde(default)]
    len: usize,
}

#[derive(Deserialize)]
struct TrafficAdd {
    member: String,
    relay: String,
    #[serde(rename = "in")]
    r#in: u64,
    out: u64,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
struct TrafficTotal {
    member: String,
    relay: String,
    #[serde(rename = "In")]
    r#in: u64,
    out: u64,
}

#[test]
fn the_traffic_window_answers_go_s_script_exactly() {
    let f: TrafficFile = read("pen/conformance-vectors/host/net-traffic.json");
    let clock = ManualClock::with_wall(UNIX_EPOCH + Duration::from_secs(f.start_unix));
    let w = Window::new(clock.clone());
    for (i, s) in f.steps.iter().enumerate() {
        if s.advance_ns > 0 {
            clock.advance_wall(Duration::from_nanos(s.advance_ns.unsigned_abs()));
        } else if s.advance_ns < 0 {
            clock.rewind_wall(Duration::from_nanos(s.advance_ns.unsigned_abs()));
        }
        if let Some(a) = &s.add {
            let r = w.add(&a.member, &a.relay, a.r#in, a.out);
            assert_eq!(r.is_err(), s.err == "full", "step {i}");
        }
        if s.read {
            let got: Vec<TrafficTotal> = w
                .totals()
                .into_iter()
                .map(|t| TrafficTotal {
                    member: t.member,
                    relay: t.relay,
                    r#in: t.r#in,
                    out: t.out,
                })
                .collect();
            assert_eq!(got, s.totals, "step {i}");
            assert_eq!(w.len(), s.len, "step {i}");
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectFile {
    private_peers: Vec<PrivatePeer>,
}

#[derive(Deserialize)]
struct PrivatePeer {
    addr: String,
    private: bool,
}

#[test]
fn private_peers_are_go_s() {
    let f: DirectFile = read("pen/conformance-vectors/host/net-direct.json");
    for p in &f.private_peers {
        assert_eq!(private_peer(&p.addr), p.private, "{}", p.addr);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamFile {
    max_data: usize,
    window: usize,
    credit_every: usize,
    records: Vec<StreamRecord>,
    reject: Vec<StreamReject>,
}

#[derive(Deserialize)]
struct StreamRecord {
    meaning: String,
    hex: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamReject {
    why: String,
    records: Vec<String>,
    #[serde(default)]
    fill: usize,
    #[serde(default)]
    fill_size: usize,
    code: u16,
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

#[tokio::test]
async fn stream_json_records_and_rejects_through_the_splice() {
    let f: StreamFile = read("pen/protocol/vectors/stream.json");
    assert_eq!(
        (f.max_data, f.window, f.credit_every),
        (
            limits::STREAM_MAX_DATA,
            limits::STREAM_WINDOW,
            limits::STREAM_CREDIT_EVERY
        )
    );
    let types: Vec<u8> = f.records.iter().map(|r| unhex(&r.hex)[0]).collect();
    assert_eq!(
        types,
        [TYPE_DATA, TYPE_DATA, TYPE_FIN, TYPE_CREDIT],
        "{:?}",
        f.records.iter().map(|r| &r.meaning).collect::<Vec<_>>()
    );
    for case in &f.reject {
        let (a, b) = pipe();
        a.set_queue_limit(CONFIRMED_QUEUE_LIMIT);
        // The receiver has sent nothing (its input never ends) and consumes nothing (its output never drains).
        let (input, _keep_input) = tokio::io::duplex(1);
        let (output, _keep_output) = tokio::io::duplex(1);
        let a2 = a.clone();
        let task = tokio::spawn(async move { splice(&a2, input, output, true).await });
        for _ in 0..case.fill {
            let mut rec = vec![TYPE_DATA];
            rec.resize(1 + case.fill_size, 0);
            if b.send(&rec).await.is_err() {
                break;
            }
        }
        for r in &case.records {
            if b.send(&unhex(r)).await.is_err() {
                break;
            }
        }
        let err = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("splice ends")
            .expect("join")
            .expect_err(&case.why);
        assert_eq!(err.err.code(), case.code, "{}", case.why);
        assert_eq!(
            drain_to_close(&b).await,
            LinkError::closed(case.code),
            "{}: the peer sees the code",
            case.why
        );
    }
}

async fn drain_to_close(c: &BoxConn) -> LinkError {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), c.recv())
            .await
            .expect("close within 10 s")
        {
            Ok(_) => {}
            Err(e) => return e,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eight_mib_each_way_arrive_intact_through_two_splices_and_both_end_cleanly() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const TOTAL: usize = 8 << 20;
    let (a, b) = pipe();
    a.set_queue_limit(CONFIRMED_QUEUE_LIMIT);
    b.set_queue_limit(CONFIRMED_QUEUE_LIMIT);
    let data: Vec<u8> = (0..TOTAL).map(|i| (i % 253) as u8).collect();
    // Each side: an app socket (duplex) spliced onto one end of the link.
    let (app_a, net_a) = tokio::io::duplex(64 << 10);
    let (app_b, net_b) = tokio::io::duplex(64 << 10);
    let (ra, wa) = tokio::io::split(net_a);
    let (rb, wb) = tokio::io::split(net_b);
    let (a2, b2) = (a.clone(), b.clone());
    let sa = tokio::spawn(async move { splice(&a2, ra, wa, true).await });
    let sb = tokio::spawn(async move { splice(&b2, rb, wb, true).await });
    let run = |mut app: tokio::io::DuplexStream, data: Vec<u8>| async move {
        let (mut r, mut w) = tokio::io::split(&mut app);
        let send = async {
            w.write_all(&data).await.expect("write");
            w.shutdown().await.expect("shutdown");
        };
        let mut got = Vec::new();
        let recv = async { r.read_to_end(&mut got).await.expect("read") };
        tokio::join!(send, recv);
        got
    };
    let (got_b, got_a) = tokio::join!(run(app_a, data.clone()), run(app_b, data.clone()));
    assert!(
        got_a == data && got_b == data,
        "8 MiB each way arrive intact"
    );
    assert_eq!(sa.await.expect("join"), Ok(()));
    assert_eq!(sb.await.expect("join"), Ok(()));
}
