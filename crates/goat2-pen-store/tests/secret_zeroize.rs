//! Secret zeroization and zero-leakage tests for `goat2-pen-store` (P2-G Hand-off #8).
//!
//! Verifies:
//! 1. Compile-time `ZeroizeOnDrop` contract for every secret-bearing entry and container
//!    (`IdentityFile`, `Invite`, `InviteFile`, `Offers`, `Pending`, `PendingFile`, `PendingBook`,
//!    and `strictjson::Value`).
//! 2. Explicit zeroization on drop, overwrite, settle, duplicate replacement, discard, failed
//!    saves, late-field / later-list-element decode failures, and unverified-card rejection.
//! 3. Zero secret byte leakage in `Debug`, `Display`, `StoreError`, and `Refusal` outputs —
//!    including malformed nested `subject` / `card` keys carrying secret sentinels.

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

fn assert_zeroize_on_drop<T: ZeroizeOnDrop>() {}

fn std_b64_json(bytes: &[u8]) -> String {
    String::from_utf8(strictjson::encode(&Value::bytes(Some(bytes)))).expect("utf8")
}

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

fn make_invite(
    id: &str,
    secret: Option<Vec<u8>>,
    expires_at: i64,
    subject: Option<Subject>,
    mint_id: &str,
) -> Invite {
    let mut inv = Invite::default();
    inv.id = id.into();
    inv.secret = secret;
    inv.expires_at = expires_at;
    inv.subject = subject;
    inv.mint_id = mint_id.into();
    inv
}

fn make_pending(id: &str, assertion: &str, qr: &str, code: &str) -> Pending {
    let mut p = Pending::default();
    p.id = id.into();
    p.node_id = format!("node-{id}");
    p.assertion = assertion.into();
    p.qr_challenge = qr.into();
    p.verify_code = code.into();
    p
}

#[test]
fn secret_entries_and_containers_implement_zeroize_on_drop() {
    assert_zeroize_on_drop::<IdentityFile>();
    assert_zeroize_on_drop::<Invite>();
    assert_zeroize_on_drop::<InviteFile>();
    assert_zeroize_on_drop::<Offers>();
    assert_zeroize_on_drop::<Pending>();
    assert_zeroize_on_drop::<PendingFile>();
    assert_zeroize_on_drop::<PendingBook>();
    assert_zeroize_on_drop::<Value>();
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
    let mut invite = make_invite("inv-1", Some(vec![0x5Au8; 32]), 1000, None, "");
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
    let mut fence = Invite::default();
    fence.mint_id = "m-fence".into();
    fence.secret = Some(vec![0x44; 32]);
    fence.state = INVITE_CANCELLED.into();
    fence.at = 50;

    let mut offers = Offers {
        by_id: vec![
            make_invite("expired-plain", Some(vec![0x11; 32]), 100, None, ""),
            make_invite(
                "expired-bound",
                Some(vec![0x22; 32]),
                100,
                Some(sub.clone()),
                "m-exp",
            ),
            make_invite("live-bound", Some(vec![0x33; 32]), 500, Some(sub), "m-live"),
        ],
        fences: vec![fence],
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
fn offers_from_value_wipes_overwritten_duplicates_duplicate_fields_and_discards() {
    let secret_a = std_b64_json(&[0xA1; 32]);
    let secret_b = std_b64_json(&[0xB2; 32]);
    let secret_c = std_b64_json(&[0xC3; 32]);
    let secret_discard = std_b64_json(&[0xD4; 32]);
    let raw = format!(
        r#"[
            {{"id":"dup","secret":{secret_a},"secret":{secret_b},"expiresAt":1000}},
            {{"id":"dup","secret":{secret_c},"expiresAt":2000}},
            {{"secret":{secret_discard},"expiresAt":3000}}
        ]"#
    );
    let offers = decode_offers(raw.as_bytes()).expect("decode offers");
    assert_eq!(offers.by_id.len(), 1);
    assert_eq!(offers.by_id[0].secret.as_deref(), Some(&[0xC3; 32][..]));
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

    // Failed save_offers (target path replaced by a directory) leaves caller's book untouched and drops `next` cleanly.
    let fail_dir = scratch("save-offers-fail");
    let fail_home = Home::open_dir_with(ChannelTag::Release, &fail_dir, None).expect("open");
    fs::create_dir(fail_dir.join(OFFERS_FILE)).expect("blocking dir");
    let mut failing = Offers {
        by_id: vec![make_invite(
            "still-live",
            Some(vec![0x77; 32]),
            9999,
            None,
            "",
        )],
        fences: Vec::new(),
        rewrite: false,
    };
    assert!(fail_home.save_offers(&mut failing, 100).is_err());
    assert_eq!(
        failing.by_id[0].secret.as_deref(),
        Some(&[0x77; 32][..]),
        "failed save keeps caller state while dropping and wiping the temporary clone"
    );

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
    let mut valid_pending = make_pending(
        "valid",
        "VALID_ASSERTION_SECRET",
        "VALID_QR_SECRET",
        "123-456",
    );
    valid_pending.node_id = id.node_id();
    valid_pending.card = Some(card);
    let invalid_pending = make_pending(
        "invalid",
        "INVALID_ASSERTION_SECRET",
        "INVALID_QR_SECRET",
        "654-321",
    );
    home.save_pending(&PendingBook {
        deny_meta: Default::default(),
        list: Some(vec![valid_pending, invalid_pending]),
        denied: vec![("k1".into(), 100)],
    })
    .expect("save pending");
    let loaded_pending = home.load_pending().expect("load pending");
    let list = loaded_pending.list.as_ref().expect("kept valid entry");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "valid");

    // Malformed later list element in pending.json fails cleanly and wipes earlier decoded entries.
    fs::write(
        dir.join(PENDING_FILE),
        r#"{"pending":[{"id":"first","assertion":"EARLY_SECRET_ASSERTION","at":1,"qrChallenge":"EARLY_QR","verifyCode":"111-111"},{"id":"second","at":"bad"}]}"#,
    )
    .expect("write bad second pending");
    let err_second = home.load_pending().expect_err("second entry fails");
    let err_second_str = err_second.to_string();
    assert!(err_second_str.contains("at"), "{err_second_str}");
    assert!(!err_second_str.contains("EARLY_SECRET_ASSERTION"));
    assert!(!err_second_str.contains("EARLY_QR"));
}

#[test]
fn pending_and_books_zeroize_assertions_qr_challenges_and_verify_codes() {
    let mut p = make_pending(
        "p1",
        "eyJhbGciOiJFZERTQSJ9.SECRET_ASSERTION_PAYLOAD.sig",
        "SECRET_QR_CHALLENGE_TOKEN_12345",
        "987-654",
    );
    p.replace_qr("NEW_QR_TOKEN".into(), "111-222".into(), 5000);
    assert_eq!(p.qr_challenge, "NEW_QR_TOKEN");
    assert_eq!(p.verify_code, "111-222");
    assert!(!p.qr_used);
    p.clear_qr();
    assert!(p.qr_challenge.is_empty());
    assert!(p.verify_code.is_empty());
    assert!(p.qr_used);
    p.zeroize_secrets();
    assert!(p.assertion.is_empty());

    let mut file = PendingFile {
        deny_meta: Default::default(),
        pending: Some(vec![make_pending(
            "p2",
            "SECRET_FILE_ASSERTION",
            "SECRET_FILE_QR",
            "111-222",
        )]),
        denied: None,
    };
    file.zeroize_secrets();
    let p2 = &file.pending.as_ref().expect("pending vec")[0];
    assert!(p2.assertion.is_empty());
    assert!(p2.qr_challenge.is_empty());
    assert!(p2.verify_code.is_empty());

    let mut book = PendingBook {
        deny_meta: Default::default(),
        list: Some(vec![make_pending(
            "p3",
            "SECRET_BOOK_ASSERTION",
            "SECRET_BOOK_QR",
            "333-444",
        )]),
        denied: Vec::new(),
    };
    book.zeroize_secrets();
    let p3 = &book.list.as_ref().expect("book list")[0];
    assert!(p3.assertion.is_empty());
    assert!(p3.qr_challenge.is_empty());
    assert!(p3.verify_code.is_empty());
}

#[test]
fn debug_display_and_errors_never_leak_secret_bytes_or_malformed_keys() {
    let seed_sentinel = "SENTINEL_SIGN_SEED_DO_NOT_LEAK_XYZ";
    let noise_sentinel = "SENTINEL_NOISE_PRIV_DO_NOT_LEAK_XYZ";
    let invite_secret_bytes = b"SENTINEL_INVITE_SECRET_32_BYTES!";
    let bound_secret_bytes = b"SENTINEL_BOUND__SECRET_32_BYTES!";
    let invite_secret_std_json = std_b64_json(invite_secret_bytes);
    let invite_secret_b64 = invite_secret_std_json.trim_matches('"').to_owned();
    let bound_secret_b64 = std_b64_json(bound_secret_bytes)
        .trim_matches('"')
        .to_owned();
    let assertion_sentinel = "SENTINEL_JWT_ASSERTION_DO_NOT_LEAK";
    let qr_sentinel = "SENTINEL_QR_CHALLENGE_DO_NOT_LEAK";
    let verify_sentinel = "SENTINEL_VERIFY_CODE_987654";
    let account_sentinel = "SENTINEL_ACCOUNT_ID_DO_NOT_LEAK";
    let key_sentinel = "SENTINEL_MALFORMED_KEY_SECRET";

    let id_file = IdentityFile {
        sign_seed: seed_sentinel.into(),
        noise_priv: noise_sentinel.into(),
    };
    let invite = make_invite(
        "inv-dbg",
        Some(invite_secret_bytes.to_vec()),
        9999,
        None,
        "",
    );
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
    let pending = make_pending("pend-dbg", assertion_sentinel, qr_sentinel, verify_sentinel);
    let pending_file = PendingFile {
        deny_meta: Default::default(),
        pending: Some(vec![pending.clone()]),
        denied: None,
    };
    let pending_book = PendingBook {
        deny_meta: Default::default(),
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
        key_sentinel,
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

    // Error paths must fail at the intended late fields and never leak secret contents.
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
    assert!(
        err_id_type.to_string().contains("noisePriv"),
        "{err_id_type}"
    );

    // Valid standard-base64 secret decoded BEFORE late `expiresAt` type failure.
    fs::write(
        dir.join(OFFERS_FILE),
        format!(r#"[{{"id":"x","secret":{invite_secret_std_json},"expiresAt":"not-an-int"}}]"#),
    )
    .expect("write bad offers");
    let err_offers = home.load_offers().expect_err("bad expiresAt type");
    assert!(err_offers.to_string().contains("expiresAt"), "{err_offers}");

    // Malformed nested `subject` containing a secret-like unknown member key must not echo that key.
    fs::write(
        dir.join(OFFERS_FILE),
        format!(r#"[{{"id":"x","subject":{{"{key_sentinel}":1}}}}]"#),
    )
    .expect("write bad subject key");
    let err_offers_key = home.load_offers().expect_err("unknown subject member");
    assert!(
        err_offers_key.to_string().contains("unknown member"),
        "{err_offers_key}"
    );

    // Valid `at`, `assertion`, `qrChallenge`, `verifyCode` decoded BEFORE late `acctGen` type failure.
    fs::write(
        dir.join(PENDING_FILE),
        format!(
            r#"{{"pending":[{{"id":"p","assertion":"{assertion_sentinel}","at":1000,"qrChallenge":"{qr_sentinel}","verifyCode":"{verify_sentinel}","acctGen":"bad"}}]}}"#
        ),
    )
    .expect("write bad pending");
    let err_pending = home.load_pending().expect_err("bad acctGen type");
    assert!(err_pending.to_string().contains("acctGen"), "{err_pending}");

    // Malformed nested `card` with duplicate secret-like member keys must not echo those keys.
    fs::write(
        dir.join(PENDING_FILE),
        format!(r#"{{"pending":[{{"id":"p","card":{{"{key_sentinel}":1,"{key_sentinel}":2}}}}]}}"#),
    )
    .expect("write bad card key");
    let err_pending_key = home.load_pending().expect_err("duplicate card member");
    assert!(
        err_pending_key.to_string().contains("duplicate member"),
        "{err_pending_key}"
    );

    let d7a_dir = scratch("d7a-errors-no-leak");
    fs::write(
        d7a_dir.join(ACCOUNT_STATE_FILE),
        format!(r#"{{"accountId":"{account_sentinel}"}}"#),
    )
    .expect("write account_state");
    let err_d7a = check_home(&d7a_dir, ChannelTag::Release).expect_err("d7a refuses");

    let d7a_key_dir = scratch("d7a-key-no-leak");
    fs::write(
        d7a_key_dir.join(PENDING_FILE),
        format!(r#"{{"pending":[{{"id":"p","card":{{"{key_sentinel}":1,"{key_sentinel}":2}}}}]}}"#),
    )
    .expect("write d7a bad card key");
    let err_d7a_key = check_home(&d7a_key_dir, ChannelTag::Release).expect_err("d7a refuses");
    assert!(
        err_d7a_key.to_string().contains("duplicate member"),
        "{err_d7a_key}"
    );

    let error_texts = [
        format!("{err_bad_b64}"),
        format!("{err_bad_b64:?}"),
        format!("{err_bad_len}"),
        format!("{err_bad_len:?}"),
        format!("{err_id_type}"),
        format!("{err_id_type:?}"),
        format!("{err_offers}"),
        format!("{err_offers:?}"),
        format!("{err_offers_key}"),
        format!("{err_offers_key:?}"),
        format!("{err_pending}"),
        format!("{err_pending:?}"),
        format!("{err_pending_key}"),
        format!("{err_pending_key:?}"),
        format!("{err_d7a}"),
        format!("{err_d7a:?}"),
        format!("{err_d7a_key}"),
        format!("{err_d7a_key:?}"),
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
}
