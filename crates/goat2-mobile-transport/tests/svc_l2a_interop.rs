//! L2-A services against the real Go servers: a `goat2-pen` relay and daemon built from `pen/`, the fake login
//! service `pen/internal/logintest/cmd/logintest`, and a loopback goat2 program on the daemon's control socket.
//!
//! - a service invite pairing end to end (202, long poll, 200) and the room key over the framed listed stream;
//! - a lost 200 recovered by a listed probe, and a probe that needs the delivery and the inner upgrade;
//! - device login, account admission with the SAS check, approval, then the room key;
//! - two phones sharing sealed presence through a relay account room, a late joiner's replay as one snapshot;
//! - push registration and removal through a relay with APNs configured.
//!
//! Every child runs in the test's own root with a scrubbed environment and is reaped on drop; readiness (a listening
//! line, a control socket, an uplink) is proved before any scenario deadline. A TRACE logger captures every `log`
//! record of the test binary, and the credentials used here must never appear in it.

#![cfg(unix)]

#[path = "../../goat2-client-ffi/tests/pen_go_support/mod.rs"]
mod pen_go_support;
mod svc_l2a_support;

use goat2_mobile_transport::pen::client::{CachedHints, PenDialOptions, dial_session};
use goat2_mobile_transport::pen::failback::SystemClock;
use goat2_mobile_transport::pen::identity::{PenIdentity, decode_key_32, encode_b64url};
use goat2_mobile_transport::pen::noise::PqMode;
use goat2_mobile_transport::pen::pathrace::RelayWinnerCache;
use goat2_mobile_transport::pen::session::PenSession;
use goat2_mobile_transport::pen::wire::ChannelTag;
use goat2_mobile_transport::svc::login::{
    AccountAdmitRequest, DevicePoll, LoginPolicy, admit_account_phone, poll_device_token,
    start_device_login,
};
use goat2_mobile_transport::svc::pairing::{
    CheckingOutcome, ListedProbe, PairExchange, PairHooks, PairProbe, PairRequestBody, ProbeResult,
    ServicePair, confirm_by_probe, run_pair_exchange,
};
use goat2_mobile_transport::svc::push::{PushError, register_push_device, unregister_push_device};
use goat2_mobile_transport::svc::room::{
    AccountRoomListener, AccountRoomSub, RelayCredentialPolicy, RoomTimings,
    fetch_account_room_key, room_tag,
};
use pen_go_support::{Node, READY_TIMEOUT, Root};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use svc_l2a_support::*;
use tokio::sync::Notify;
use zeroize::Zeroizing;

// ---- TRACE capture ----

struct Capture;
static LOGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        LOGS.lock()
            .unwrap()
            .push(format!("{} {} {}", r.level(), r.target(), r.args()));
    }
    fn flush(&self) {}
}

fn capture_logs() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Capture).expect("logger");
        log::set_max_level(log::LevelFilter::Trace);
    });
}

fn logs_mention(needle: &str) -> bool {
    LOGS.lock().unwrap().iter().any(|l| l.contains(needle))
}

// ---- The phone ----

fn dial_opts(node: &Node, relay: &str) -> PenDialOptions {
    PenDialOptions {
        channel: ChannelTag::Release,
        node_id: node.node_id.clone(),
        remote_noise_pub: decode_key_32(&node.noise_pub_b64).unwrap(),
        relays: vec![relay.to_owned()],
        direct: vec![],
        service: "goat2".into(),
        ws_path: "/ws".into(),
        pq_mode: PqMode::Prefer,
        offer_rekey: true,
        ask_refusal: true,
        timeout: Duration::from_secs(15),
        allow_loopback_direct: false,
        enforce_relay_allowlist: false,
        fallback_relays: vec![],
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// A pairing record that always owns its attempt.
struct Owner {
    code: Option<String>,
}

impl PairHooks for Owner {
    async fn mark_post_202(&mut self) -> bool {
        true
    }
    fn show_code(&mut self, code: &str) {
        self.code = Some(code.to_owned());
    }
    async fn still_owner(&mut self) -> bool {
        true
    }
    fn canceled(&self) -> bool {
        false
    }
}

fn listed_probe(node: &Node, relay: &str, phone: &Arc<PenIdentity>) -> ListedProbe {
    ListedProbe {
        opts: dial_opts(node, relay),
        identity: Arc::clone(phone),
        winners: Arc::new(RelayWinnerCache::new()),
        cached: CachedHints::default(),
        service: "goat2".into(),
        ws_path: "/ws".into(),
    }
}

#[test]
fn a_phone_pairs_through_a_real_service_invite_and_fetches_the_room_key_framed() {
    let w = world();
    let program = Program::start(PairMode::Approve);
    program.register(&w.node);
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).unwrap();
    program.with_ctl(|c| c.invite(&w.node, &secret));
    let phone = Arc::new(PenIdentity::generate().unwrap());
    let rt = runtime();
    rt.block_on(async {
        let (cancel, flag, winners) = (
            Notify::new(),
            AtomicBool::new(false),
            RelayWinnerCache::new(),
        );
        let opts = dial_opts(&w.node, &w.relay.url());
        let pair = ServicePair::open(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            "goat2",
            Zeroizing::new(secret),
        )
        .await
        .expect("service pairing session");
        let mut owner = Owner { code: None };
        let out = run_pair_exchange(
            &pair,
            &PairRequestBody::new("Test Phone", "iOS", "9.9.9", None),
            &mut owner,
        )
        .await;
        assert_eq!(
            out,
            PairExchange::Paired {
                device_id: "dev-1".into(),
                environment_id: "env-1".into(),
                label: "Studio".into()
            }
        );
        assert_eq!(owner.code.as_deref(), Some(pair.code()));
        assert_eq!(
            *program.pairing_sas.lock().unwrap(),
            vec![pair.sas_b64()],
            "both ends derived the same SAS"
        );
        assert_eq!(
            program.pair_bodies.lock().unwrap()[0],
            serde_json::json!({ "name": "Test Phone", "platform": "ios", "appVersion": "9.9.9" })
        );
        // Paired: the phone is now a listed client. The room key comes over the framed stream, in memory.
        let rk = fetch_account_room_key(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            "",
            Duration::ZERO,
        )
        .await
        .expect("room key");
        assert_eq!(rk.status, 200);
        assert_eq!(rk.account_id, "1001");
        assert_eq!(rk.relay_url, "");
        assert_eq!(rk.epoch, Some(1));
        assert_eq!(
            *rk.room_key_bytes().unwrap(),
            std::array::from_fn::<u8, 32, _>(|i| i as u8)
        );
        assert_eq!(
            *program.client_keys.lock().unwrap(),
            vec![phone.noise_pub_b64()]
        );
    });
}

#[test]
fn a_lost_pairing_200_is_recovered_by_a_listed_probe() {
    let w = world();
    let program = Program::start(PairMode::LoseThe200);
    program.register(&w.node);
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).unwrap();
    program.with_ctl(|c| c.invite(&w.node, &secret));
    let phone = Arc::new(PenIdentity::generate().unwrap());
    let rt = runtime();
    rt.block_on(async {
        let (cancel, flag, winners) = (
            Notify::new(),
            AtomicBool::new(false),
            RelayWinnerCache::new(),
        );
        let opts = dial_opts(&w.node, &w.relay.url());
        let pair = ServicePair::open(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            "goat2",
            Zeroizing::new(secret),
        )
        .await
        .expect("service pairing session");
        let out = run_pair_exchange(
            &pair,
            &PairRequestBody::new("Test Phone", "ios", "1", None),
            &mut Owner { code: None },
        )
        .await;
        assert_eq!(
            out,
            PairExchange::NeedsChecking,
            "the stream ended after the 202 without an answer"
        );
        let probe = listed_probe(&w.node, &w.relay.url(), &phone);
        let outcome = confirm_by_probe(&probe, &SystemClock::new(), &cancel, &flag).await;
        assert_eq!(
            outcome,
            CheckingOutcome::Issued { device_id: None },
            "the probe proved the pending key"
        );
    });
}

#[test]
fn a_probe_needs_the_delivery_and_the_inner_upgrade_not_only_noise() {
    let w = world();
    let program = Program::start(PairMode::Approve);
    program.register(&w.node);
    let listed = Arc::new(PenIdentity::generate().unwrap());
    let unlisted = Arc::new(PenIdentity::generate().unwrap());
    program.with_ctl(|c| c.list(&[listed.noise_pub_b64()]));
    let rt = runtime();
    rt.block_on(async {
        assert_eq!(
            listed_probe(&w.node, &w.relay.url(), &listed).probe().await,
            ProbeResult::Issued { device_id: None }
        );
        // The probe closed its socket normally (penPairing.ts closes it with 1000).
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        while program.close_codes.lock().unwrap().is_empty() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the probe never closed its socket"
            );
            tokio::task::yield_now().await;
        }
        assert_eq!(*program.close_codes.lock().unwrap(), vec![1000]);
        assert_eq!(
            listed_probe(&w.node, &w.relay.url(), &unlisted)
                .probe()
                .await,
            ProbeResult::NotIssued
        );
        // The program now refuses each delivery: the node confirms the Noise session and then closes it.
        program.refuse_clients.store(true, Ordering::Release);
        let (cancel, flag, winners) = (
            Notify::new(),
            AtomicBool::new(false),
            RelayWinnerCache::new(),
        );
        let session = PenSession::Listed {
            service: "goat2".into(),
            ask_refusal: true,
        };
        let confirmed = dial_session(
            &dial_opts(&w.node, &w.relay.url()),
            &session,
            &listed,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
        )
        .await;
        assert!(
            confirmed.is_ok(),
            "the Noise session alone confirms: {:?}",
            confirmed.err()
        );
        drop(confirmed);
        assert_eq!(
            listed_probe(&w.node, &w.relay.url(), &listed).probe().await,
            ProbeResult::NotIssued,
            "without the delivery and the inner upgrade the key is not proven"
        );
    });
}

#[test]
fn an_account_phone_is_admitted_after_a_device_login_and_then_reads_the_room_key() {
    let w = world();
    let login = Child::spawn({
        let mut c = Command::new(logintest_bin());
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .args([
                "--listen",
                "127.0.0.1:0",
                "--approve",
                "1001,me@example.com",
            ]);
        c
    });
    let login_url = login.line_after("url ");
    let program = Program::start(PairMode::Approve);
    program.register(&w.node);
    // Bind the running node's mesh to the account (pen/scripts/loginnode.sh).
    let out = pen_command(&w.root, "a")
        .args([
            "login",
            "--login-url",
            &login_url,
            "--relay",
            &w.relay.url(),
            "--name",
            "a",
            "--yes",
            "--no-service",
        ])
        .output()
        .expect("goat2-pen login");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("is bound to"),
        "login failed: {stdout} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let phone = Arc::new(PenIdentity::generate().unwrap());
    let rt = runtime();
    rt.block_on(async {
        let policy = LoginPolicy {
            allow_loopback_http: true,
        };
        let start = start_device_login(
            &phone,
            &login_url,
            "",
            "Test Phone",
            Duration::from_secs(10),
            policy,
        )
        .await
        .expect("device start");
        let mut signed = None;
        for _ in 0..20 {
            match poll_device_token(
                &phone,
                &login_url,
                &start.device_code,
                Duration::from_secs(10),
                policy,
                ChannelTag::Release,
            )
            .await
            .expect("device poll")
            {
                DevicePoll::SignedIn(s) => {
                    signed = Some(s);
                    break;
                }
                DevicePoll::Pending { .. } => {
                    // discipline-allow: test-fixed-sleep the device login's own poll interval (logintest answers at once)
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
        let signed = signed.expect("signed in");
        assert_eq!(signed.account_id, "1001");
        assert!(
            signed.members.iter().any(|m| m.node_id == w.node.node_id),
            "the account's mesh offers the node"
        );
        let (cancel, flag, winners) = (
            Notify::new(),
            AtomicBool::new(false),
            RelayWinnerCache::new(),
        );
        let opts = dial_opts(&w.node, &w.relay.url());
        let request = AccountAdmitRequest {
            assertion_json: signed.assertion_json.to_string(),
            device_name: "Test Phone".into(),
            platform: "ios".into(),
        };
        let queued = admit_account_phone(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            &request,
        )
        .await
        .expect("queued with a matching SAS code");
        assert_eq!(queued.node_id, w.node.node_id);
        assert_eq!(queued.code.len(), 6);
        let pending = ctl_call(&w.node, r#"{"op":"phone.account.pending"}"#);
        assert_eq!(
            pending["requests"][0]["code"],
            queued.code.as_str(),
            "the machine shows the same code"
        );
        let answer = ctl_call(
            &w.node,
            &format!(
                r#"{{"op":"phone.account.answer","id":"{}","accept":true}}"#,
                queued.request_id
            ),
        );
        assert_eq!(answer["state"], "approved", "{answer}");
        assert_eq!(answer["noisePub"], phone.noise_pub_b64().as_str());
        // GOAT lists an approved phone as an ordinary client.
        program.with_ctl(|c| c.list(&[phone.noise_pub_b64()]));
        let rk = fetch_account_room_key(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            "goat2",
            Duration::from_secs(10),
        )
        .await
        .expect("room key");
        assert_eq!(rk.status, 200);
        assert_eq!(rk.mesh_id, "mesh-x");
    });
}

// ---- The account room and push through a relay ----

#[derive(Default)]
struct Rec {
    events: Mutex<Vec<(String, String)>>,
    changed: Notify,
}

impl Rec {
    fn push(&self, kind: &str, v: String) {
        self.events.lock().unwrap().push((kind.to_owned(), v));
        self.changed.notify_waiters();
    }
    fn presences(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k == "presence")
            .map(|(_, v)| v.clone())
            .collect()
    }
    async fn until(&self, what: &str, f: impl Fn(&[(String, String)]) -> bool) {
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if f(&self.events.lock().unwrap()) {
                return;
            }
            if tokio::time::timeout_at(deadline, changed).await.is_err() {
                panic!(
                    "timed out waiting for {what}: {:?}",
                    self.events.lock().unwrap()
                );
            }
        }
    }
}

impl AccountRoomListener for Rec {
    fn on_presence(&self, s: String) {
        self.push("presence", s);
    }
    fn on_state(&self, s: String) {
        self.push("state", s);
    }
    fn on_error(&self, m: String) {
        self.push("error", m);
    }
}

fn connected(e: &[(String, String)]) -> bool {
    e.iter().any(|(k, v)| k == "state" && v == "connected")
}

fn sees(e: &[(String, String)], node: &str) -> bool {
    e.iter()
        .rev()
        .find(|(k, _)| k == "presence")
        .is_some_and(|(_, p)| p.contains(node))
}

const TEST_POLICY: RelayCredentialPolicy = RelayCredentialPolicy {
    channel: ChannelTag::Release,
    allow_loopback_http: true,
};

#[test]
fn phones_share_sealed_presence_through_a_real_relay_room_and_a_late_joiner_gets_one_snapshot() {
    capture_logs();
    let root = Root::new();
    let issuer = PenIdentity::generate().unwrap();
    let (_relay, url) = relay_with(
        &root,
        "room-relay",
        &[
            format!("--entitlement-key=k1={}", encode_b64url(issuer.sign_pub())),
            "--allow-anonymous-uplink".into(),
        ],
        &[],
    );
    let acct = "acct_room-1";
    let ent = mint_entitlement(&issuer, "k1", acct);
    let room_key: Vec<u8> = (0u8..32).collect();
    let rt = runtime();
    rt.block_on(async {
        let sub = |rec: &Arc<Rec>, ent: &str| {
            AccountRoomSub::subscribe(
                &tokio::runtime::Handle::current(),
                &PenIdentity::generate().unwrap(),
                acct,
                &room_key,
                &url,
                ent,
                Arc::clone(rec) as Arc<dyn AccountRoomListener>,
                &TEST_POLICY,
                RoomTimings::default(),
            )
            .expect("subscribe")
        };
        let (ra, rb, rc) = (
            Arc::new(Rec::default()),
            Arc::new(Rec::default()),
            Arc::new(Rec::default()),
        );
        let a = sub(&ra, &ent);
        let b = sub(&rb, &ent);
        ra.until("a connected", connected).await;
        rb.until("b connected", connected).await;
        let (xa, xb, xc) = ("a".repeat(26), "b".repeat(26), "c".repeat(26));
        a.publish_presence(&xa, "machine A", true, "")
            .await
            .expect("a publishes");
        b.publish_presence(&xb, "machine B", true, "")
            .await
            .expect("b publishes");
        // Barrier: each publisher saw the other, so the relay holds both frames before the third joins.
        rb.until("b sees a", |e| sees(e, &xa)).await;
        ra.until("a sees b", |e| sees(e, &xb)).await;
        let c = sub(&rc, &ent);
        rc.until("c's replay", |e| e.iter().any(|(k, _)| k == "presence"))
            .await;
        let first = rc.presences()[0].clone();
        assert!(
            first.contains(&xa) && first.contains(&xb),
            "the replay is one snapshot of both: {first}"
        );
        // A live frame after the replay is the second callback, never a third.
        a.publish_presence(&xc, "machine C", true, "")
            .await
            .expect("a publishes again");
        rc.until("c sees the live frame", |e| sees(e, &xc)).await;
        assert_eq!(rc.presences().len(), 2, "{:?}", rc.presences());
        // No entitlement: the relay refuses the room.
        let rd = Arc::new(Rec::default());
        let d = sub(&rd, "");
        rd.until("refused", |e| e.iter().any(|(k, _)| k == "error"))
            .await;
        assert!(!connected(&rd.events.lock().unwrap()));
        for s in [&a, &b, &c, &d] {
            s.stop();
        }
        c.stopped().await;
    });
    let entitlement_tail = ent.rsplit('.').next().unwrap().to_owned();
    assert!(
        !logs_mention(&ent) && !logs_mention(&entitlement_tail),
        "the entitlement reached a log record"
    );
    // The auth answer (signPub || signature || room tag) is written below tungstenite: its frame logging never sees
    // the room tag, in hex (frame Display) or as escaped bytes (frame Debug).
    let tag = room_tag(acct, &room_key);
    let tag_hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
    let escaped = format!("{:?}", hyper::body::Bytes::copy_from_slice(&tag[..12]));
    let escaped = escaped
        .trim_start_matches("b\"")
        .trim_end_matches('"')
        .to_owned();
    assert!(
        !logs_mention(&tag_hex[..24]) && !logs_mention(&escaped),
        "the room tag reached a log record"
    );
    assert!(
        logs_mention("tungstenite"),
        "the capture saw the WebSocket's TRACE records (the check is not vacuous)"
    );
}

#[test]
fn push_registration_round_trips_through_a_real_relay() {
    capture_logs();
    let root = Root::new();
    let issuer = PenIdentity::generate().unwrap();
    let apns_dir = root.path().join("apns");
    std::fs::create_dir_all(&apns_dir).unwrap();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(key.serialize_der());
    let pem_body: Vec<&str> = b64
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        pem_body.join("\n")
    );
    let key_path = apns_dir.join("key.p8");
    std::fs::write(&key_path, pem).unwrap();
    let env = vec![
        (
            "PEN_APNS_KEY_PATH".to_owned(),
            key_path.display().to_string(),
        ),
        ("PEN_APNS_KEY_ID".to_owned(), "KEYID12345".to_owned()),
        ("PEN_APNS_TEAM_ID".to_owned(), "TEAMID1234".to_owned()),
        ("PEN_APNS_TOPIC".to_owned(), "si.goat.test".to_owned()),
        (
            "PEN_PUSH_STORE_PATH".to_owned(),
            apns_dir.join("push-store.json").display().to_string(),
        ),
    ];
    let (_relay, url) = relay_with(
        &root,
        "push-relay",
        &[
            format!("--entitlement-key=k1={}", encode_b64url(issuer.sign_pub())),
            "--allow-anonymous-uplink".into(),
        ],
        &env,
    );
    let acct = "acct_push-1";
    let ent = mint_entitlement(&issuer, "k1", acct);
    let token = "0011223344556677889900aabbccddeeff00112233445566778899aabbccddee";
    let phone = PenIdentity::generate().unwrap();
    let rt = runtime();
    rt.block_on(async {
        let t = Duration::from_secs(10);
        let reg = register_push_device(
            &phone,
            &url,
            acct,
            "phone-1",
            "ios",
            token,
            "",
            &ent,
            t,
            &TEST_POLICY,
        )
        .await
        .expect("register");
        assert!(
            reg.registered && (200..300).contains(&reg.status_code),
            "{reg:?}"
        );
        let forged = mint_entitlement(&PenIdentity::generate().unwrap(), "k1", acct);
        let err = register_push_device(
            &phone,
            &url,
            acct,
            "phone-1",
            "ios",
            token,
            "",
            &forged,
            t,
            &TEST_POLICY,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                err,
                PushError::Answered {
                    op: "register",
                    status: 403
                }
            ),
            "{err:?}"
        );
        let text = format!("{err} {err:?}");
        assert!(!text.contains(token) && !text.contains(&forged));
        let err = register_push_device(
            &phone,
            &url,
            acct,
            "phone-1",
            "ios",
            token,
            "",
            "",
            t,
            &TEST_POLICY,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                err,
                PushError::Answered {
                    op: "register",
                    status: 401
                }
            ),
            "{err:?}"
        );
        unregister_push_device(&phone, &url, acct, "phone-1", &ent, t, &TEST_POLICY)
            .await
            .expect("unregister");
        unregister_push_device(&phone, &url, acct, "phone-1", &ent, t, &TEST_POLICY)
            .await
            .expect("a second removal is idempotent");
    });
    assert!(
        !logs_mention(&ent) && !logs_mention(token),
        "a push credential reached a log record"
    );
}
