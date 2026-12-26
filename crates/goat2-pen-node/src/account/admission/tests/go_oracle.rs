//! The pending and forget books run the same scripted operations as the Go daemon at
//! `pen/` revision `2b747c0bf5`. The recorded inputs, answers and persisted files are compared
//! with Rust, including byte-for-byte file comparisons.

use std::cell::RefCell;
use std::rc::Rc;

use base64::Engine as _;
use goat2_pen_proto::control::answers::{DeniedView, PendingView};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::dirs::Home;
use goat2_pen_store::forgets::PendingForget;
use goat2_pen_store::pending::{PENDING_FILE, Pending};
use serde_json::{Value as J, json};

use super::super::assertion::{JoinApproval, device_pub_key_hash, mesh_join_approve_v1};
use super::super::forgets::ForgetBook;
use super::super::pending::{
    DenySubject, PendingBook, match_pending, pending_json_line, sanitize_device_os,
    sanitize_ip_region,
};
use super::fixture::*;

fn b64std(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn pending_json(p: &Pending) -> J {
    serde_json::from_slice(&goat2_pen_proto::strictjson::encode(&p.to_value())).unwrap()
}

/// What the oracle's `deny` step says of the denied key.
fn subject(key: &str) -> DenySubject {
    DenySubject {
        id: key[..8].to_owned(),
        fingerprint: key[..40].to_owned(),
        name: "phone & co".into(),
        noise_pub: "noise".into(),
    }
}

/// One step of the script on this part's book.
type Step = Box<dyn Fn(&PendingBook) -> Result<(), String>>;

/// A request as the joiner's machine `n` queues it, with or without QR fields.
fn request(n: u8, at: i64, qr: bool) -> Pending {
    let id = ident(n);
    let mut card = goat2_pen_proto::mesh::record::Card::make(
        &id,
        ChannelTag::Release,
        "mesh",
        &ident(1).node_id(),
        &"A".repeat(22),
        &format!("node-{n}"),
    )
    .unwrap();
    card.verify(ChannelTag::Release).unwrap();
    let fp = id.fingerprint();
    let mut p = Pending::default();
    p.id = fp[..9].to_owned();
    p.fingerprint = fp.clone();
    p.name = format!("node-{n}");
    p.node_id = id.node_id();
    p.sign_pub = id.sign_pub_b64();
    p.email = if n.is_multiple_of(2) {
        "a&b<c>@example.com".into()
    } else {
        String::new()
    };
    p.sub = SUB.into();
    p.account_id = if n.is_multiple_of(3) {
        "acct-1".into()
    } else {
        String::new()
    };
    p.kid = "kid12345".into();
    p.issuer = LOGIN.into();
    p.assertion = "hash".into();
    p.at = at;
    p.card = Some(card);
    if qr {
        p.request_id = "req".into();
        p.qr_challenge = "chal".into();
        p.qr_expires_at = at + 90_000;
        p.verify_code = "123 456".into();
        p.device_os = "darwin".into();
        p.observed_remote_addr = "relay".into();
        p.host_fingerprint = fp;
        p.mesh_id = "mesh".into();
        p.approver_node_id = ident(1).node_id();
        p.acct_gen = 3;
    }
    p
}

#[test]
fn the_books_files_and_helpers_match_go() {
    let work = tempfile::Builder::new()
        .prefix("p2g-oracle-")
        .tempdir()
        .unwrap();
    let rs_out = work.path().join("rs");
    // the script
    let mut psteps = Vec::new();
    let mut rs_pending: Vec<Step> = Vec::new();
    for (n, at, qr) in [
        (2u8, 1000i64, false),
        (3, 900, true),
        (4, 1100, true),
        (5, 950, false),
        (2, 1200, true),
    ] {
        let p = request(n, at, qr);
        psteps.push(json!({"op": "add", "now": 2000, "p": pending_json(&p), "qr": qr}));
        rs_pending.push(Box::new(move |b| {
            b.add_with_qr(p.clone(), 2000, qr).map(drop)
        }));
    }
    for (op, key, deny, now) in [
        ("deny", ident(7).sign_pub_b64(), false, 2100i64),
        ("remove", ident(5).sign_pub_b64(), true, 2200),
        ("remove", ident(6).sign_pub_b64(), false, 2300),
        ("deny", ident(6).sign_pub_b64(), false, 2400),
    ] {
        psteps.push(json!({"op": op, "now": now, "key": key, "deny": deny}));
        rs_pending.push(Box::new(move |b| {
            if op == "deny" {
                b.deny_key(&key, subject(&key), now)
            } else {
                let mut target = Pending::default();
                target.sign_pub = key.clone();
                b.remove(&target, deny, now)
            }
        }));
    }
    // strikes at 0, 15 minutes, 2 hours later and a day later, an undeny, and the list after each
    let views: Rc<RefCell<Vec<Vec<DeniedView>>>> = Rc::default();
    let mut at = 3000i64;
    for (op, key, after) in [
        ("deny", 8u8, 0i64),
        ("denied", 8, 0),
        ("deny", 8, 15 * 60 * 1000),
        ("denied", 8, 0),
        ("deny", 8, 2 * 60 * 60 * 1000),
        ("denied", 8, 0),
        ("deny", 8, 24 * 60 * 60 * 1000 - 1),
        ("deny", 9, 0),
        ("denied", 8, 0),
        ("undeny", 9, 0),
        ("undeny", 0, 0),
        ("denied", 8, 0),
        ("deny", 9, 24 * 60 * 60 * 1000),
        ("denied", 9, 0),
    ] {
        at += after;
        let key = match (op, key) {
            ("undeny", 9) => ident(9).sign_pub_b64()[..40].to_owned(),
            (_, 0) => "x\"".to_owned(),
            _ => ident(key).sign_pub_b64(),
        };
        psteps.push(json!({"op": op, "now": at, "key": key}));
        let views = Rc::clone(&views);
        rs_pending.push(Box::new(move |b| match op {
            "deny" => b.deny_key(&key, subject(&key), at),
            "undeny" => b.undeny(&key, at).map(drop),
            _ => {
                views.borrow_mut().push(b.denied_views(at));
                Ok(())
            }
        }));
    }
    psteps.push(json!({"op": "clearqr"}));
    rs_pending.push(Box::new(|b| b.clear_qr_challenges()));
    let f1 = PendingForget {
        node_id: ident(2).node_id(),
        login_url: LOGIN.into(),
    };
    let f2 = PendingForget {
        node_id: ident(3).node_id(),
        login_url: "https://other.example".into(),
    };
    let fj = |f: &PendingForget| json!({"nodeId": f.node_id, "loginUrl": f.login_url});
    let fsteps = vec![
        json!({"op": "add", "fs": [fj(&f1), fj(&f2), fj(&f1)]}),
        json!({"op": "refused", "f": fj(&f1), "on": true}),
        json!({"op": "refused", "f": fj(&f2), "on": true}),
        json!({"op": "done", "f": fj(&f2)}),
    ];
    let sanitize = [
        "",
        " 1.2.3.4:443 ",
        "[::1]:80",
        "[::1]",
        "direct",
        "https://relay.example",
        "wss://relay.example:443",
        "a\u{7}b\u{85}c",
        "host:1:2",
        "[a]b:1",
        &"é".repeat(40),
    ];
    let device = [
        "  iOS 17/Pro  ",
        "Darwin",
        "İstanbul-1.2_3",
        &"x".repeat(40),
    ];
    let fps = [
        "ABCD EF01 2345 6789 ABCD EF01 2345 6789 ABCD EF01",
        "ABCD EF01 9999 6789 ABCD EF01 2345 6789 ABCD EF02",
        "1234 5678 2345 6789 ABCD EF01 2345 6789 ABCD EF01",
    ];
    let args = [
        "abcdef01",
        " 1234 5678 ",
        "ABCDEF0123456789ABCDEF0123456789ABCDEF01",
        "zzzzzzzz",
        "abc",
        "a\"b",
        "ß234567",
    ];
    let (s, n, ph) = (ident(2), ident(3), ident(8));
    let t = json!({
        "MeshID": "mesh-1", "AccountID": "acct", "Approver": ident(1).node_id(), "RequestID": "req",
        "Challenge": "chal", "Expires": 1_800_000_090_000u64, "SignPub": b64std(s.sign_pub()),
        "NoisePub": b64std(n.noise_pub()), "HostFP": n.fingerprint(), "Code": "123 456",
        "Phone": "pppppppppppppppppppppppppp", "PhoneSign": b64std(ph.sign_pub()), "At": 1_800_000_000_123u64,
    });
    let job = json!({
        "Pending": psteps, "Forgets": fsteps, "ViewsAt": 3000, "Sanitize": sanitize, "Device": device,
        "Fingerprints": fps, "Args": args, "T": t,
    });
    let recorded: J = serde_json::from_str(include_str!(
        "../../../../tests/go_recorded/p2g_admission_books.json"
    ))
    .unwrap();
    assert_eq!(job, recorded["job"], "the Go recording used another script");
    let go = &recorded["results"];
    // Rust, the same script
    let home =
        Home::open_dir_with(ChannelTag::Release, &rs_out.join("pen"), Some(&rs_out)).unwrap();
    let book = PendingBook::load(&home).unwrap();
    let errs: Vec<String> = rs_pending
        .iter()
        .map(|f| f(&book).err().unwrap_or_default())
        .collect();
    assert_eq!(json!(errs), go["pendingErrs"]);
    assert_eq!(
        serde_json::to_value(&*views.borrow()).unwrap(),
        go["denied"]
    );
    assert_eq!(views.borrow().len(), 6);
    let fb = ForgetBook::load(&home).unwrap();
    fb.add(&[f1.clone(), f2.clone(), f1.clone()]).unwrap();
    fb.mark_refused(&f1, true).unwrap();
    fb.mark_refused(&f2, true).unwrap();
    fb.done(&f2).unwrap();
    for name in [PENDING_FILE, "forgets.json"] {
        let key = if name == PENDING_FILE {
            "pending"
        } else {
            "forgets"
        };
        let r = std::fs::read(rs_out.join("pen").join(name)).unwrap();
        assert_eq!(r, recorded[key].as_str().unwrap().as_bytes(), "{name}");
    }
    let refused: Vec<J> = fb.refused_list().iter().map(fj).collect();
    assert_eq!(J::Array(refused), go["refused"]);
    let views: Vec<PendingView> = book.views(3000);
    assert_eq!(serde_json::to_value(&views).unwrap(), go["views"]);
    assert_eq!(
        String::from_utf8(pending_json_line(&book.all(3000))).unwrap(),
        go["watch"].as_str().unwrap()
    );
    let san: Vec<String> = sanitize.iter().map(|x| sanitize_ip_region(x)).collect();
    assert_eq!(json!(san), go["sanitize"]);
    let dev: Vec<String> = device.iter().map(|x| sanitize_device_os(x)).collect();
    assert_eq!(json!(dev), go["device"]);
    let list: Vec<Pending> = fps
        .iter()
        .map(|f| {
            let mut p = Pending::default();
            p.fingerprint = (*f).into();
            p
        })
        .collect();
    let matched: Vec<String> = args
        .iter()
        .map(|a| match match_pending(&list, a) {
            Ok(p) => p.fingerprint.clone(),
            Err(e) => format!("error: {e}"),
        })
        .collect();
    assert_eq!(json!(matched), go["match"]);
    let tr = mesh_join_approve_v1(&JoinApproval {
        mesh_id: "mesh-1",
        account_id: "acct",
        approver_node_id: &ident(1).node_id(),
        request_id: "req",
        join_challenge: "chal",
        qr_expires_at_ms: 1_800_000_090_000,
        new_device_sign_pub: s.sign_pub(),
        new_device_noise_pub: n.noise_pub(),
        host_fingerprint: &n.fingerprint(),
        verify_code: "123 456",
        approver_phone_id: "pppppppppppppppppppppppppp",
        approver_sign_pub: ph.sign_pub(),
        approved_at_ms: 1_800_000_000_123,
    })
    .unwrap();
    let hex: String = tr.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(go["transcriptErr"], "");
    assert_eq!(hex, go["transcript"].as_str().unwrap());
    assert_eq!(
        device_pub_key_hash(s.sign_pub(), n.noise_pub()),
        go["hash"].as_str().unwrap()
    );
}
