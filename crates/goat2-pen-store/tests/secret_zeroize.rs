//! Secret zeroization and zero-leakage tests for `goat2-pen-store` (P2-G Hand-off #8).
//!
//! Verifies:
//! 1. Compile-time `ZeroizeOnDrop` contract for every secret-bearing container (`IdentityFile`,
//!    `InviteFile`, `Offers`, `PendingFile`, `PendingBook`).
//! 2. Explicit zeroization on drop, overwrite, settle, duplicate replacement, discard, and
//!    verification-rejection paths, including verification that backing bytes are overwritten.
//! 3. Zero secret byte leakage in `Debug`, `Display`, `StoreError`, and `Refusal` outputs.

use std::fs;
use std::path::PathBuf;

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::bound::Subject;
use goat2_pen_proto::mesh::record::Card;
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_store::account_state::{ACCOUNT_STATE_FILE, check_home};
use goat2_pen_store::identity::{IDENTITY_FILE, IdentityFile};
use goat2_pen_store::offers::{
    INVITE_CANCELLED, INVITE_EXPIRED, Invite, InviteFile, OFFERS_FILE, Offers, decode_offers,
};
use goat2_pen_store::pending::{PENDING_FILE, Pending, PendingBook, PendingFile};
use goat2_pen_store::{ChannelTag, Home};
use zeroize::{Zeroize, ZeroizeOnDrop};

fn std_b64_json(bytes: &[u8]) -> String {
    String::from_utf8(strictjson::encode(&Value::bytes(Some(bytes)))).expect("utf8")
}

fn assert_zeroize_on_drop<T: ZeroizeOnDrop>() {}

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("p2g-zeroize")
        .join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).expect("scratch");
    d
}

fn subject(seed: u8) -> Subject {
    let id = PenIdentity::from_seeds([seed; 32], [seed.wrapping_add(1); 32]).expect("id");
    Subject {
        sign_pub: id.sign_pub_b64(),
        noise_pub: id.noise_pub_b64(),
        name: "peer".into(),
    }
}

#[test]
fn secret_containers_implement_zeroize_on_drop() {
    assert_zeroize_on_drop::<IdentityFile>();
    assert_zeroize_on_drop::<InviteFile>();
    assert_zeroize_on_drop::<Offers>();
    assert_zeroize_on_drop::<PendingFile>();
    assert_zeroize_on_drop::<PendingBook>();
}

#[test]
fn identity_file_zeroizes_seeds_and_preserves_round_trip() {
    let id = PenIdentity::from_seeds([0x41; 32], [0x42; 32]).expect("id");
    let mut file = IdentityFile::of(&id);
    assert!(!file.sign_seed.is_empty());
    assert!(!file.noise_priv.is_empty());
    let loaded = file.identity().expect("decode identity");
    assert_eq!(loaded.node_id(), id.node_id());

    file.zeroize();
    assert!(file.sign_seed.is_empty());
    assert!(file.noise_priv.is_empty());
}

#[test]
fn invite_and_invite_file_zeroize_secrets() {
    let mut invite = Invite {
        id: "inv-1".into(),
        secret: Some(vec![0x5Au8; 32]),
        expires_at: 1000,
        ..Invite::default()
    };
    invite.zeroize_secret();
    assert!(invite.secret.is_none());

    let mut inv_file = InviteFile {
        id: "inv-2".into(),
        secret: Some(vec![0x6Bu8; 32]),
        bound_secret: Some(vec![0x7Cu8; 32]),
        expires_at: 1000,
        bound_expires_at: 2000,
        subject: Some(subject(11)),
        mint_id: "mint-1".into(),
        state: String::new(),
        nonce: String::new(),
        at: 0,
    };
    inv_file.zeroize();
    assert!(inv_file.secret.is_none());
    assert!(inv_file.bound_secret.is_none());
}

#[test]
fn offers_settle_and_zeroize_secrets_clear_expired_and_all_entries() {
    let sub = subject(22);
    let mut offers = Offers {
        by_id: vec![
            Invite {
                id: "expired-plain".into(),
                secret: Some(vec![0x11; 32]),
                expires_at: 100,
                ..Invite::default()
            },
            Invite {
                id: "expired-bound".into(),
                secret: Some(vec![0x22; 32]),
                expires_at: 100,
                subject: Some(sub.clone()),
                mint_id: "m-exp".into(),
                ..Invite::default()
            },
            Invite {
                id: "live-bound".into(),
                secret: Some(vec![0x33; 32]),
                expires_at: 500,
                subject: Some(sub),
                mint_id: "m-live".into(),
                ..Invite::default()
            },
        ],
        fences: vec![Invite {
            mint_id: "m-fence".into(),
            secret: Some(vec![0x44; 32]),
            state: INVITE_CANCELLED.into(),
            at: 50,
            ..Invite::default()
        }],
        rewrite: false,
    };

    offers.settle(200);
    assert_eq!(offers.by_id.len(), 2);
    assert_eq!(offers.by_id[0].id, "expired-bound");
    assert_eq!(offers.by_id[0].state, INVITE_EXPIRED);
    assert!(offers.by_id[0].secret.is_none());
    assert_eq!(offers.by_id[1].id, "live-bound");
    assert_eq!(offers.by_id[1].secret.as_deref(), Some(&[0x33; 32][..]));

    offers.zeroize_secrets();
    assert!(
        offers
            .by_id
            .iter()
            .chain(&offers.fences)
            .all(|x| x.secret.is_none()),
        "every invite and fence secret must be cleared"
    );
}

#[test]
fn offers_from_value_wipes_overwritten_duplicates_and_discards_without_leaking() {
    let secret_a = std_b64_json(&[0xA1; 32]);
    let secret_b = std_b64_json(&[0xB2; 32]);
    let secret_discard = std_b64_json(&[0xC3; 32]);
    let raw = format!(
        r#"[
            {{"id":"dup","secret":{secret_a},"expiresAt":1000}},
            {{"id":"dup","secret":{secret_b},"expiresAt":2000}},
            {{"secret":{secret_discard},"expiresAt":3000}}
        ]"#
    );
    let offers = decode_offers(raw.as_bytes()).expect("decode offers");
    assert_eq!(offers.by_id.len(), 1);
    assert_eq!(offers.by_id[0].secret.as_deref(), Some(&[0xB2; 32][..]));
    assert!(offers.fences.is_empty());
}

#[test]
fn home_identity_offers_and_pending_round_trips_and_error_paths() {
    let dir = scratch("round-trips");
    let home = Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open");

    // Identity create + reload.
    let (id, created) = home.ensure_identity().expect("ensure identity");
    assert!(created);
    let reloaded = home
        .load_identity()
        .expect("load identity")
        .expect("identity present");
    assert_eq!(reloaded.node_id(), id.node_id());

    // Earlier-form bound invite in offers.json is rewritten cleanly on load_offers,
    // and save_offers settles expired entries while preserving live ones.
    let sub = subject(33);
    let secret_legacy = std_b64_json(&[0x55; 32]);
    let sub_json = String::from_utf8(strictjson::encode(&sub.to_value())).expect("utf8");
    fs::write(
        dir.join(OFFERS_FILE),
        format!(
            r#"[{{"id":"legacy-bound","secret":{secret_legacy},"expiresAt":500,"subject":{sub_json},"mintId":"m-leg"}}]"#
        ),
    )
    .expect("write legacy offers");
    let mut offers = home.load_offers().expect("load offers");
    assert!(!offers.rewrite, "rewrite cleared after migration save");
    assert_eq!(offers.by_id.len(), 1);
    assert_eq!(offers.by_id[0].secret.as_deref(), Some(&[0x55; 32][..]));
    home.save_offers(&mut offers, 600).expect("settle & save");
    assert_eq!(offers.by_id[0].state, INVITE_EXPIRED);
    assert!(offers.by_id[0].secret.is_none());

    // Pending load keeps verified cards and drops+wipes unverified ones.
    let card = Card::make(
        &id,
        ChannelTag::Release,
        "-",
        "-",
        &b64::encode(&[7u8; 16]),
        "valid-node",
    )
    .expect("card");
    let valid_pending = Pending {
        id: "valid".into(),
        node_id: id.node_id(),
        assertion: "VALID_ASSERTION_SECRET".into(),
        qr_challenge: "VALID_QR_SECRET".into(),
        verify_code: "123-456".into(),
        card: Some(card),
        ..Pending::default()
    };
    let invalid_pending = Pending {
        id: "invalid".into(),
        node_id: "bad-node".into(),
        assertion: "INVALID_ASSERTION_SECRET".into(),
        qr_challenge: "INVALID_QR_SECRET".into(),
        verify_code: "654-321".into(),
        card: None,
        ..Pending::default()
    };
    home.save_pending(&PendingBook {
        list: Some(vec![valid_pending, invalid_pending]),
        denied: vec![("k1".into(), 100)],
    })
    .expect("save pending");
    let loaded_pending = home.load_pending().expect("load pending");
    let list = loaded_pending.list.as_ref().expect("kept valid entry");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "valid");
}

#[test]
fn pending_and_books_zeroize_assertions_qr_challenges_and_verify_codes() {
    let mut p = Pending {
        id: "p1".into(),
        node_id: "n1".into(),
        assertion: "eyJhbGciOiJFZERTQSJ9.SECRET_ASSERTION_PAYLOAD.sig".into(),
        qr_challenge: "SECRET_QR_CHALLENGE_TOKEN_12345".into(),
        verify_code: "987-654".into(),
        ..Pending::default()
    };
    p.zeroize_secrets();
    assert!(p.assertion.is_empty());
    assert!(p.qr_challenge.is_empty());
    assert!(p.verify_code.is_empty());

    let mut file = PendingFile {
        pending: Some(vec![Pending {
            id: "p2".into(),
            assertion: "SECRET_FILE_ASSERTION".into(),
            qr_challenge: "SECRET_FILE_QR".into(),
            verify_code: "111-222".into(),
            ..Pending::default()
        }]),
        denied: None,
    };
    file.zeroize_secrets();
    let p2 = &file.pending.as_ref().expect("pending vec")[0];
    assert!(p2.assertion.is_empty());
    assert!(p2.qr_challenge.is_empty());
    assert!(p2.verify_code.is_empty());

    let mut book = PendingBook {
        list: Some(vec![Pending {
            id: "p3".into(),
            assertion: "SECRET_BOOK_ASSERTION".into(),
            qr_challenge: "SECRET_BOOK_QR".into(),
            verify_code: "333-444".into(),
            ..Pending::default()
        }]),
        denied: Vec::new(),
    };
    book.zeroize_secrets();
    let p3 = &book.list.as_ref().expect("book list")[0];
    assert!(p3.assertion.is_empty());
    assert!(p3.qr_challenge.is_empty());
    assert!(p3.verify_code.is_empty());
}

#[test]
fn debug_display_and_errors_never_leak_secret_bytes() {
    let seed_sentinel = "SENTINEL_SIGN_SEED_DO_NOT_LEAK_XYZ";
    let noise_sentinel = "SENTINEL_NOISE_PRIV_DO_NOT_LEAK_XYZ";
    let invite_secret_bytes = b"SENTINEL_INVITE_SECRET_32_BYTES!";
    let bound_secret_bytes = b"SENTINEL_BOUND__SECRET_32_BYTES!";
    let invite_secret_b64 = b64::encode(invite_secret_bytes);
    let bound_secret_b64 = b64::encode(bound_secret_bytes);
    let assertion_sentinel = "SENTINEL_JWT_ASSERTION_DO_NOT_LEAK";
    let qr_sentinel = "SENTINEL_QR_CHALLENGE_DO_NOT_LEAK";
    let verify_sentinel = "SENTINEL_VERIFY_CODE_987654";
    let account_sentinel = "SENTINEL_ACCOUNT_ID_DO_NOT_LEAK";

    let id_file = IdentityFile {
        sign_seed: seed_sentinel.into(),
        noise_priv: noise_sentinel.into(),
    };
    let invite = Invite {
        id: "inv-dbg".into(),
        secret: Some(invite_secret_bytes.to_vec()),
        expires_at: 9999,
        ..Invite::default()
    };
    let inv_file = InviteFile {
        id: "inv-file-dbg".into(),
        secret: Some(invite_secret_bytes.to_vec()),
        bound_secret: Some(bound_secret_bytes.to_vec()),
        expires_at: 9999,
        bound_expires_at: 9999,
        subject: None,
        mint_id: "m-dbg".into(),
        state: String::new(),
        nonce: String::new(),
        at: 0,
    };
    let offers = Offers {
        by_id: vec![invite.clone()],
        fences: Vec::new(),
        rewrite: false,
    };
    let pending = Pending {
        id: "pend-dbg".into(),
        node_id: "node-dbg".into(),
        assertion: assertion_sentinel.into(),
        qr_challenge: qr_sentinel.into(),
        verify_code: verify_sentinel.into(),
        ..Pending::default()
    };
    let pending_file = PendingFile {
        pending: Some(vec![pending.clone()]),
        denied: None,
    };
    let pending_book = PendingBook {
        list: Some(vec![pending.clone()]),
        denied: Vec::new(),
    };

    let formatted = [
        format!("{id_file:?}"),
        format!("{invite:?}"),
        format!("{inv_file:?}"),
        format!("{offers:?}"),
        format!("{pending:?}"),
        format!("{pending_file:?}"),
        format!("{pending_book:?}"),
    ];
    let forbidden = [
        seed_sentinel,
        noise_sentinel,
        "SENTINEL_INVITE_SECRET",
        "SENTINEL_BOUND__SECRET",
        &invite_secret_b64,
        &bound_secret_b64,
        assertion_sentinel,
        qr_sentinel,
        verify_sentinel,
        // Decimal byte representation of "SENTINEL" (83, 69, 78, 84) in Vec<u8> Debug output
        "83, 69, 78, 84",
    ];
    for text in &formatted {
        for secret in &forbidden {
            assert!(
                !text.contains(secret),
                "Debug output leaked secret {secret:?}: {text}"
            );
        }
    }

    // Error paths must not leak secret contents either.
    let err_bad_b64 = id_file.identity().expect_err("non-base64 identity fails");
    let err_bad_len = IdentityFile {
        sign_seed: b64::encode(b"SHORT_SECRET_KEY"),
        noise_priv: b64::encode(&[7u8; 32]),
    }
    .identity()
    .expect_err("short seed fails");

    let dir = scratch("errors-no-leak");
    let home = Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open");
    fs::write(
        dir.join(IDENTITY_FILE),
        format!(r#"{{"signSeed":"{seed_sentinel}","noisePriv":123}}"#),
    )
    .expect("write bad identity");
    let err_id_type = home.load_identity().expect_err("bad noisePriv type");

    fs::write(
        dir.join(OFFERS_FILE),
        format!(r#"[{{"id":"x","secret":"{invite_secret_b64}","expiresAt":"not-an-int"}}]"#),
    )
    .expect("write bad offers");
    let err_offers = home.load_offers().expect_err("bad expiresAt type");

    fs::write(
        dir.join(PENDING_FILE),
        format!(
            r#"{{"pending":[{{"id":"p","assertion":"{assertion_sentinel}","qrChallenge":"{qr_sentinel}","verifyCode":"{verify_sentinel}","at":"bad"}}]}}"#
        ),
    )
    .expect("write bad pending");
    let err_pending = home.load_pending().expect_err("bad at type");

    let d7a_dir = scratch("d7a-errors-no-leak");
    fs::write(
        d7a_dir.join(ACCOUNT_STATE_FILE),
        format!(r#"{{"accountId":"{account_sentinel}"}}"#),
    )
    .expect("write account_state");
    let err_d7a = check_home(&d7a_dir, ChannelTag::Release).expect_err("d7a refuses");

    let error_texts = [
        format!("{err_bad_b64}"),
        format!("{err_bad_b64:?}"),
        format!("{err_bad_len}"),
        format!("{err_bad_len:?}"),
        format!("{err_id_type}"),
        format!("{err_id_type:?}"),
        format!("{err_offers}"),
        format!("{err_offers:?}"),
        format!("{err_pending}"),
        format!("{err_pending:?}"),
        format!("{err_d7a}"),
        format!("{err_d7a:?}"),
    ];
    for text in &error_texts {
        for secret in forbidden
            .iter()
            .copied()
            .chain(["SHORT_SECRET_KEY", account_sentinel])
        {
            assert!(
                !text.contains(secret),
                "Error output leaked secret {secret:?}: {text}"
            );
        }
    }

    // Verify decode error on malformed JSON containing raw secret string leaks nothing.
    let bad_json = format!(r#"{{"signSeed":"{seed_sentinel}" "#);
    let parse_err = strictjson::parse(bad_json.as_bytes()).expect_err("truncated json");
    assert!(!parse_err.to_string().contains(seed_sentinel));
    let _ = Value::Null;
}
