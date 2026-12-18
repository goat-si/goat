//! A member's decisions on a record set in memory: approve and deny (with the binding checked again at the signature),
//! the QR inspect and approve (signature, single use, a wrong code burning the challenge), the account binding (D7a
//! still refuses an account record on the core), `forgetRevoked`, and the `pending` answer's encoding.

use std::sync::{Arc, OnceLock};

use goat2_pen_proto::control::Request;
use goat2_pen_proto::control::answers::PendingReply;
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::holder::HolderClient;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record::{RecordFields, TYPE_ACCOUNT};
use goat2_pen_proto::strictjson;
use goat2_pen_proto::wire::ChannelTag;
use tokio::time::Instant;

use super::super::approve::OLDER_PEN;
use super::super::assertion::{JoinApproval, device_pub_key_hash, mesh_join_approve_v1};
use super::super::join::{AccountOutcome, account_join};
use super::super::ops::pending_json;
use super::super::pending::DENIED;
use super::super::protocol::serve_account;
use super::super::store::{AccountStore as _, SetStore};
use super::fixture::*;

const REBIND: &str = "the mesh is no longer bound to the account, login service and key this request signed in with; on the new machine run goat2-pen login again";

async fn queue(fx: &Fx, n: u8) -> AccountOutcome {
    let b = ident(n);
    let (m, j) = link_pair();
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    let a = fx.acct.admission_for(None, "", b.noise_pub_b64());
    let raw = assertion(&ident(9), &b, SUB, fx.now());
    let name = format!("node-{n}");
    let (s, o) = tokio::join!(
        serve_account(&m, b.noise_pub(), &a, deadline),
        account_join(&j, &b, ChannelTag::Release, &name, &raw, deadline)
    );
    s.unwrap();
    let o = o.unwrap();
    assert!(!o.queued_id.is_empty());
    o
}

fn locked() -> Setup {
    Setup {
        unlocked: false,
        ..Setup::default()
    }
}

#[tokio::test]
async fn approve_admits_a_queued_request_and_deny_refuses_its_key() {
    let fx = Fx::new(locked());
    let b = ident(2);
    queue(&fx, 2).await;
    assert_eq!(fx.acct.core.ls_extras().pending, 1);
    let r = fx.acct.approve(&b.fingerprint()[..9]).await.unwrap();
    assert_eq!(
        (r.member.node_id.as_str(), r.member.email.as_str()),
        (b.node_id().as_str(), EMAIL)
    );
    assert_eq!(r.results, None);
    assert!(fx.store.view().members.contains_key(&b.sign_pub_b64()));
    assert!(fx.acct.admission.pending.all(fx.now()).is_empty());
    assert_eq!(fx.acct.core.ls_extras().pending, 0);
    // deny: the request goes and the key is refused for 24 hours
    let c = ident(3);
    queue(&fx, 3).await;
    let p = fx.acct.deny(&c.fingerprint()).unwrap();
    assert_eq!(p.sign_pub, c.sign_pub_b64());
    assert!(fx.acct.admission.pending.all(fx.now()).is_empty());
    assert!(fx.acct.pending_is_denied(&c.sign_pub_b64()));
    assert_eq!(
        fx.acct.deny("cccccccc").unwrap_err(),
        "no pending request matches \"cccccccc\""
    );
    let (m, j) = link_pair();
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    let a = fx.acct.admission_for(None, "", c.noise_pub_b64());
    let raw = assertion(&ident(9), &c, SUB, fx.now());
    let (_, o) = tokio::join!(
        serve_account(&m, c.noise_pub(), &a, deadline),
        account_join(&j, &c, ChannelTag::Release, "node-3", &raw, deadline)
    );
    assert!(
        matches!(o, Err(crate::membership::JoinError::Refused { reason, .. }) if reason == DENIED)
    );
}

#[tokio::test]
async fn approve_checks_the_binding_again_at_the_signature() {
    // the rebind lands between the first look and the signature (Go's beforeAccountAdmit hook)
    let slot: Arc<OnceLock<Arc<SetStore>>> = Arc::default();
    let s2 = Arc::clone(&slot);
    let opts = super::super::Options {
        before_account_admit: Some(Arc::new(move || {
            let st = s2.get().unwrap();
            st.0.lock()
                .unwrap()
                .append(
                    &ident(1),
                    TYPE_ACCOUNT,
                    T0 + 1,
                    &RecordFields {
                        bind: Some(binding_of(&ident(7), SUB)),
                        ..RecordFields::default()
                    },
                )
                .unwrap();
        })),
        ..super::super::Options::default()
    };
    let fx = Fx::new(Setup {
        opts,
        unlocked: false,
        ..Setup::default()
    });
    assert!(slot.set(Arc::clone(&fx.store)).is_ok());
    queue(&fx, 2).await;
    assert_eq!(
        fx.acct.approve(&ident(2).fingerprint()).await.unwrap_err(),
        REBIND
    );
    assert!(
        !fx.store
            .view()
            .members
            .contains_key(&ident(2).sign_pub_b64())
    );
    assert_eq!(fx.acct.admission.pending.all(fx.now()).len(), 1);
    // already rebound: refused before the hook
    assert_eq!(
        fx.acct.approve(&ident(2).fingerprint()).await.unwrap_err(),
        REBIND
    );
}

#[tokio::test]
async fn approve_refuses_an_older_request_and_a_non_member() {
    let fx = Fx::new(locked());
    let out = queue(&fx, 2).await;
    let mut p = fx.acct.admission.pending.all(fx.now()).remove(0);
    p.issuer.clear();
    fx.acct.admission.pending.add(p.clone(), fx.now()).unwrap();
    assert_eq!(
        fx.acct.approve(&out.queued_id).await.unwrap_err(),
        OLDER_PEN
    );
    // with a binding but this member gone
    let fx = Fx::new(locked());
    let out = queue(&fx, 3).await;
    fx.store
        .0
        .lock()
        .unwrap()
        .append(
            &ident(1),
            "revoke",
            T0,
            &RecordFields {
                subjects: Some(vec![ident(1).sign_pub_b64()]),
                ..RecordFields::default()
            },
        )
        .unwrap();
    let e = fx.acct.approve(&out.queued_id).await.unwrap_err();
    assert!(
        e.starts_with("this machine is not a member of the mesh, so its approval would not count"),
        "{e}"
    );
}

fn phone() -> PenIdentity {
    ident(8)
}

const PHONE_ID: &str = "pppppppppppppppppppppppppp";

fn approve_req(fx: &Fx, o: &AccountOutcome, joiner: &PenIdentity, code: &str, at: u64) -> Request {
    let v = fx.store.view();
    let t = mesh_join_approve_v1(&JoinApproval {
        mesh_id: &v.mesh_id,
        account_id: SUB,
        approver_node_id: &ident(1).node_id(),
        request_id: &o.qr_request_id,
        join_challenge: &o.qr_challenge,
        qr_expires_at_ms: o.qr_expires_at as u64,
        new_device_sign_pub: joiner.sign_pub(),
        new_device_noise_pub: joiner.noise_pub(),
        host_fingerprint: &joiner.fingerprint(),
        verify_code: code,
        approver_phone_id: PHONE_ID,
        approver_sign_pub: phone().sign_pub(),
        approved_at_ms: at,
    })
    .unwrap();
    let sig = phone().sign_ed25519(&t).unwrap();
    Request {
        op: "account.qr.approve".into(),
        request_id: o.qr_request_id.clone(),
        join_challenge: o.qr_challenge.as_str().into(),
        verify_code: code.into(),
        approver_phone_id: PHONE_ID.into(),
        approved_at_ms: at,
        signature: goat2_pen_proto::identity::encode_b64url(&sig).into(),
        ..Request::default()
    }
}

#[tokio::test]
async fn qr_inspect_and_approve_admit_once_and_a_wrong_code_burns_the_challenge() {
    let fx = Fx::new(locked());
    assert!(
        fx.acct
            .admission
            .test_phone
            .set(HolderClient {
                id: PHONE_ID.into(),
                noise_pub: phone().noise_pub_b64(),
                sign_pub: phone().sign_pub_b64(),
            })
            .is_ok()
    );
    let b = ident(2);
    let o = queue(&fx, 2).await;
    let hash = device_pub_key_hash(b.sign_pub(), b.noise_pub());
    let inspect = |h: &str| Request {
        op: "account.qr.inspect".into(),
        request_id: o.qr_request_id.clone(),
        join_challenge: o.qr_challenge.as_str().into(),
        new_device_pub_key_hash: h.into(),
        ..Request::default()
    };
    let r = fx.acct.inspect_account_qr(&inspect(&hash)).unwrap();
    assert_eq!(
        (
            r.account_id.as_str(),
            r.device_name.as_str(),
            r.email.as_str()
        ),
        (SUB, "node-2", EMAIL)
    );
    assert_eq!(
        (r.new_device_sign_pub, r.host_fingerprint),
        (b.sign_pub_b64(), b.fingerprint())
    );
    assert_eq!(
        (r.approver_node_id, r.qr_expires_at),
        (ident(1).node_id(), o.qr_expires_at)
    );
    assert_eq!(
        fx.acct.inspect_account_qr(&inspect("nope")).unwrap_err(),
        "qr_pubkey_hash_mismatch"
    );
    assert_eq!(
        fx.acct.inspect_account_qr(&Request::default()).unwrap_err(),
        "requestId, joinChallenge, and newDevicePubKeyHash are required"
    );
    let at = u64::try_from(fx.now()).unwrap();
    // field checks
    let mut bad = approve_req(&fx, &o, &b, &o.qr_verify_code, at);
    bad.signature = "short".into();
    assert_eq!(
        fx.acct.approve_account_qr(&bad).await.unwrap_err(),
        "invalid_signature: signature must be canonical base64url"
    );
    let late = approve_req(&fx, &o, &b, &o.qr_verify_code, at + 61_000);
    assert_eq!(
        fx.acct.approve_account_qr(&late).await.unwrap_err(),
        "qr_approval_timestamp_skew: approvedAtMs outside +/-60s window"
    );
    let mut unknown = approve_req(&fx, &o, &b, &o.qr_verify_code, at);
    unknown.approver_phone_id = "q".repeat(26);
    assert_eq!(
        fx.acct.approve_account_qr(&unknown).await.unwrap_err(),
        "approver_phone_not_listed"
    );
    // a wrong code burns the challenge for good
    let wrong = approve_req(&fx, &o, &b, "000 000", at);
    let e = fx.acct.approve_account_qr(&wrong).await.unwrap_err();
    assert_eq!(e, "challenge_burned: verification_code_mismatch");
    let right = approve_req(&fx, &o, &b, &o.qr_verify_code, at);
    assert_eq!(
        fx.acct.approve_account_qr(&right).await.unwrap_err(),
        "challenge_burned"
    );
    // a refreshed challenge, signed right, admits; its second use finds no request
    let v = fx.store.view();
    let q = fx.acct.refresh_pending_qr(&b.noise_pub_b64(), &v).unwrap();
    let o2 = AccountOutcome {
        qr_request_id: q.qr_request_id,
        qr_challenge: q.qr_challenge,
        qr_expires_at: q.qr_expires_at,
        ..AccountOutcome::default()
    };
    let bad_sig = {
        let mut r = approve_req(&fx, &o2, &b, &q.qr_verify_code, at);
        r.approved_at_ms = at + 1;
        r
    };
    assert_eq!(
        fx.acct.approve_account_qr(&bad_sig).await.unwrap_err(),
        "invalid_signature: ed25519 verification failed"
    );
    let good = approve_req(&fx, &o2, &b, &q.qr_verify_code, at);
    let r = fx.acct.approve_account_qr(&good).await.unwrap();
    assert_eq!(r.member.node_id, b.node_id());
    assert!(fx.store.view().members.contains_key(&b.sign_pub_b64()));
    assert_eq!(
        fx.acct.approve_account_qr(&good).await.unwrap_err(),
        "qr_challenge_not_found"
    );
}

#[tokio::test]
async fn binding_is_refused_by_d7a_on_the_core_and_the_same_binding_signs_nothing() {
    let fx = Fx::new(Setup::default());
    // the core holds the bound set: the same binding signs nothing and is this node's sign-in (local part)
    assert!(!fx.acct.signed_in());
    let same = fx
        .acct
        .bind_account(Some(binding_of(&ident(9), SUB)))
        .await
        .unwrap();
    assert_eq!(same, None);
    assert!(
        fx.acct.signed_in(),
        "the binding's account is the local one"
    );
    let st = fx.acct.account_status();
    assert_eq!(
        (st.account_id.as_str(), st.login_url.as_str()),
        (SUB, LOGIN)
    );
    // a new binding is an account record: D7a refuses it on the core and the node fails closed
    let e = fx
        .acct
        .bind_account(Some(binding_of(&ident(7), SUB)))
        .await
        .unwrap_err();
    assert!(!e.is_empty());
    assert!(fx.acct.core.fail_closed().is_some());
}

#[test]
fn forget_revoked_queues_the_keys_a_view_revokes() {
    let fx = Fx::new(Setup::default());
    let b = ident(2);
    let card = goat2_pen_proto::mesh::record::Card::make(
        &b,
        ChannelTag::Release,
        &fx.store.mesh_id(),
        &ident(1).node_id(),
        &"A".repeat(22),
        "node-b",
    )
    .unwrap();
    fx.sign(
        "admit",
        &RecordFields {
            card: Some(card),
            ..RecordFields::default()
        },
    );
    let old = fx.store.view();
    fx.revoke(&b.sign_pub_b64());
    let new = fx.store.view();
    fx.acct.forget_revoked(&old, &new);
    let q = fx.acct.admission.forgets.pending();
    assert_eq!(q.len(), 1);
    assert_eq!(
        (q[0].node_id.as_str(), q[0].login_url.as_str()),
        (b.node_id().as_str(), LOGIN)
    );
    // nothing newly revoked, nothing queued
    fx.acct.forget_revoked(&new, &new);
    assert_eq!(fx.acct.admission.forgets.pending().len(), 1);
}

#[tokio::test]
async fn the_pending_answer_is_the_request_as_go_marshals_it() {
    let fx = Fx::new(locked());
    queue(&fx, 2).await;
    let p = fx.acct.admission.pending.all(fx.now()).remove(0);
    let line = encoder_line(&PendingReply {
        pending: Some(vec![pending_json(&p)]),
    });
    let mut want = b"{\"pending\":[".to_vec();
    want.extend(strictjson::encode(&p.to_value()));
    want.extend(b"]}\n");
    assert_eq!(
        String::from_utf8(line).unwrap(),
        String::from_utf8(want).unwrap()
    );
    let none = encoder_line(&PendingReply::<super::super::ops::CardJson> { pending: None });
    assert_eq!(none, b"{\"pending\":null}\n");
}
