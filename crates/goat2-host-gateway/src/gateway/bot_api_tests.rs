//! B-08 key store, caps and audit (pure, layer 2).

use super::*;
use std::sync::atomic::AtomicU64;

fn clock_at(start: u64) -> (ClockFn, Arc<AtomicU64>) {
    let now = Arc::new(AtomicU64::new(start));
    let read = Arc::clone(&now);
    (Arc::new(move || read.load(Ordering::SeqCst)), now)
}

fn bot(id: &str) -> BotId {
    BotId::new(id)
}

const T0: u64 = 1_800_000_000_000;

#[test]
fn minted_keys_have_the_prefix_and_48_base64url_chars() {
    let a = mint_key();
    let b = mint_key();
    assert_ne!(a, b);
    for key in [a, b] {
        assert_eq!(key.len(), BOT_API_KEY_CHARS);
        assert!(key.starts_with("gbak_"));
        let body = &key[5..];
        assert_eq!(body.len(), 43);
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(body)
            .unwrap();
        assert_eq!(raw.len(), 32);
    }
}

#[test]
fn enable_stores_only_the_digest_in_a_private_file() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, _) = clock_at(T0);
    let store = BotApiKeyStore::open(dir.path(), clock);
    let (status, key) = store.enable(&bot("b1"), "owner-1").unwrap();
    assert!(status.enabled);
    assert_eq!(status.key_generation, 1);
    assert!(!status.acts_as_owner);
    assert_eq!(status.key_hint.as_deref(), Some(&key[..9]));
    assert_eq!(status.path, "/v1/bots/b1/messages");
    let text = std::fs::read_to_string(dir.path().join(STORE_FILE)).unwrap();
    assert!(!text.contains(&key), "the plaintext key is never stored");
    assert!(text.contains(&sha256_hex(key.as_bytes())));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(STORE_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // The status never carries the digest.
    let json = serde_json::to_string(&status).unwrap();
    assert!(!json.contains(&sha256_hex(key.as_bytes())));
    assert!(!json.contains("keyHash"));
}

#[test]
fn verify_accepts_only_the_current_key_with_one_uniform_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, _) = clock_at(T0);
    let store = BotApiKeyStore::open(dir.path(), clock);
    let (_, key) = store.enable(&bot("b1"), "owner-1").unwrap();
    let current = store.verify(&bot("b1"), Some(&key)).unwrap();
    assert_eq!(current.key_generation, 1);
    let wrong = mint_key();
    for presented in [
        Some(wrong.as_str()),
        Some("gbak_short"),
        Some(""),
        None,
        Some(&key[..47]),
    ] {
        assert_eq!(
            store.verify(&bot("b1"), presented),
            Err(VerifyError::Unauthorized)
        );
    }
    // Another bot, or one with no key, answers the same.
    assert_eq!(
        store.verify(&bot("b2"), Some(&key)),
        Err(VerifyError::Unauthorized)
    );
    assert_eq!(
        store.verify(&bot("nope"), Some(&wrong)),
        Err(VerifyError::Unauthorized)
    );
}

#[test]
fn rotate_stops_the_old_key_resets_the_owner_grant_and_moves_every_counter() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, _) = clock_at(T0);
    let store = BotApiKeyStore::open(dir.path(), clock);
    let b = bot("b1");
    assert_eq!(
        store.rotate_key(&b, "o").unwrap_err(),
        BotApiStoreError::NotEnabled
    );
    let (first, old) = store.enable(&b, "o").unwrap();
    let owner = store.set_acts_as_owner(&b, true).unwrap();
    assert!(owner.acts_as_owner);
    assert_eq!(owner.permission_version, first.permission_version + 1);
    let (rotated, new) = store.rotate_key(&b, "o").unwrap();
    assert_eq!(rotated.key_generation, first.key_generation + 1);
    assert_ne!(rotated.key_id, first.key_id);
    assert!(
        !rotated.acts_as_owner,
        "a new key never starts as the owner"
    );
    assert!(rotated.permission_version > owner.permission_version);
    assert_eq!(store.verify(&b, Some(&old)), Err(VerifyError::Unauthorized));
    assert!(store.verify(&b, Some(&new)).is_ok());
}

#[test]
fn disable_restart_and_reenable_never_reuse_a_generation() {
    let dir = tempfile::tempdir().unwrap();
    let b = bot("b1");
    let (first_gen, first_pv, stamp) = {
        let (clock, _) = clock_at(T0);
        let store = BotApiKeyStore::open(dir.path(), clock);
        let (_, key) = store.enable(&b, "o").unwrap();
        let stamp = store.verify(&b, Some(&key)).unwrap().stamp();
        let off = store.disable(&b).unwrap();
        assert!(!off.enabled);
        assert_eq!(off.key_generation, 1, "disable keeps the generation");
        assert_eq!(store.verify(&b, Some(&key)), Err(VerifyError::Unauthorized));
        (off.key_generation, off.permission_version, stamp)
    };
    // A restart reads the same counters.
    let (clock, _) = clock_at(T0 + 1000);
    let store = BotApiKeyStore::open(dir.path(), clock);
    let status = store.status(&b).unwrap();
    assert!(!status.enabled);
    assert_eq!(status.key_generation, first_gen);
    let (again, _) = store.enable(&b, "o").unwrap();
    assert_eq!(again.key_generation, first_gen + 1);
    assert!(again.permission_version > first_pv);
    // A thread stamped under the first key stays revoked.
    let current = store.current(&b).unwrap();
    assert_eq!(
        check_stamp(&stamp, current.as_ref()),
        Err(StampRefusal::KeyRevoked)
    );
}

#[test]
fn the_stamp_rule_separates_revoked_keys_from_a_withdrawn_owner_grant() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, _) = clock_at(T0);
    let store = BotApiKeyStore::open(dir.path(), clock);
    let b = bot("b1");
    let (_, key) = store.enable(&b, "o").unwrap();
    let confined = store.verify(&b, Some(&key)).unwrap().stamp();
    assert_eq!(confined.mode, BotApiOriginMode::Confined);
    store.set_acts_as_owner(&b, true).unwrap();
    let owner = store.verify(&b, Some(&key)).unwrap().stamp();
    assert_eq!(owner.mode, BotApiOriginMode::Owner);
    let now = store.current(&b).unwrap();
    assert_eq!(check_stamp(&owner, now.as_ref()), Ok(()));
    // A confined thread does not depend on the owner grant.
    assert_eq!(check_stamp(&confined, now.as_ref()), Ok(()));
    // Off, then on again: the old owner stamp stays refused (permission version moved).
    store.set_acts_as_owner(&b, false).unwrap();
    let now = store.current(&b).unwrap();
    assert_eq!(
        check_stamp(&owner, now.as_ref()),
        Err(StampRefusal::NoLongerOwner)
    );
    assert_eq!(check_stamp(&confined, now.as_ref()), Ok(()));
    store.set_acts_as_owner(&b, true).unwrap();
    let now = store.current(&b).unwrap();
    assert_eq!(
        check_stamp(&owner, now.as_ref()),
        Err(StampRefusal::NoLongerOwner)
    );
    store.disable(&b).unwrap();
    assert_eq!(
        check_stamp(&confined, store.current(&b).unwrap().as_ref()),
        Err(StampRefusal::KeyRevoked)
    );
    assert_eq!(StampRefusal::NoLongerOwner.code(), "no_longer_owner");
}

#[test]
fn an_unreadable_store_latches_closed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(STORE_FILE), b"{ not json").unwrap();
    let (clock, _) = clock_at(T0);
    let store = BotApiKeyStore::open(dir.path(), clock);
    assert!(store.is_unreadable());
    let b = bot("b1");
    assert_eq!(
        store.verify(&b, Some(&mint_key())),
        Err(VerifyError::Unavailable)
    );
    assert_eq!(store.status(&b), Err(BotApiStoreError::Unreadable));
    assert_eq!(
        store.enable(&b, "o").unwrap_err(),
        BotApiStoreError::Unreadable
    );
    assert_eq!(store.current(&b), Err(BotApiStoreError::Unreadable));
    // The damaged file is left as it was.
    assert_eq!(
        std::fs::read(dir.path().join(STORE_FILE)).unwrap(),
        b"{ not json"
    );
    // A future format version also latches.
    std::fs::write(
        dir.path().join(STORE_FILE),
        br#"{"version":2,"bots":[],"generations":{}}"#,
    )
    .unwrap();
    let (clock, _) = clock_at(T0);
    assert!(BotApiKeyStore::open(dir.path(), clock).is_unreadable());
}

#[test]
fn the_per_bot_rate_limit_answers_retry_after_and_resets_on_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, now) = clock_at(T0);
    let store = BotApiKeyStore::open(dir.path(), clock);
    let b = bot("b1");
    store.enable(&b, "o").unwrap();
    for _ in 0..PER_BOT_PER_WINDOW {
        store.take_bot_slot(&b).unwrap();
    }
    now.store(T0 + 20_000, Ordering::SeqCst);
    assert_eq!(store.take_bot_slot(&b), Err(40));
    now.store(T0 + RATE_WINDOW_MS, Ordering::SeqCst);
    assert!(store.take_bot_slot(&b).is_ok());
    for _ in 0..PER_BOT_PER_WINDOW {
        let _ = store.take_bot_slot(&b);
    }
    assert!(store.take_bot_slot(&b).is_err());
    store.rotate_key(&b, "o").unwrap();
    assert!(store.take_bot_slot(&b).is_ok());
}

#[test]
fn the_pre_auth_limiter_caps_each_address_and_the_table() {
    let (clock, now) = clock_at(T0);
    let limiter = IpLimiter::new(clock);
    let ip: IpAddr = "203.0.113.7".parse().unwrap();
    for _ in 0..PRE_AUTH_PER_IP {
        limiter.take(ip).unwrap();
    }
    assert_eq!(limiter.take(ip), Err(60));
    now.store(T0 + RATE_WINDOW_MS, Ordering::SeqCst);
    assert!(limiter.take(ip).is_ok());
    // Fill the table with other active addresses: a new one is refused, a known one still counts.
    for i in 0..(PRE_AUTH_MAX_IPS - 1) {
        let other = IpAddr::from([10, (i >> 16) as u8, (i >> 8) as u8, i as u8]);
        limiter.take(other).unwrap();
    }
    let newcomer: IpAddr = "198.51.100.1".parse().unwrap();
    assert!(limiter.take(newcomer).is_err());
    assert!(limiter.take(ip).is_ok());
    // Once the window passes, stale slots are reclaimed.
    now.store(T0 + 3 * RATE_WINDOW_MS, Ordering::SeqCst);
    assert!(limiter.take(newcomer).is_ok());
}

#[test]
fn long_waits_are_capped_and_freed_on_drop() {
    let waits = LongWaits::default();
    let slots: Vec<_> = (0..MAX_LONG_WAITS)
        .map(|_| waits.try_take().unwrap())
        .collect();
    assert!(waits.try_take().is_none());
    drop(slots);
    assert_eq!(waits.open(), 0);
    assert!(waits.try_take().is_some());
}

#[test]
fn post_bodies_are_checked_before_anything_else() {
    let json = Some("application/json; charset=utf-8");
    let ok = check_post(json, br#"{"message":"  hi  "}"#).unwrap();
    assert_eq!(ok.message, "hi");
    assert_eq!(ok.wait_secs, 50);
    assert_eq!(ok.thread, None);
    let big = vec![b' '; BOT_API_MAX_BODY_BYTES + 1];
    assert_eq!(check_post(json, &big), Err(RequestRefusal::TooLarge));
    assert_eq!(
        check_post(Some("text/plain"), br#"{"message":"hi"}"#),
        Err(RequestRefusal::UnsupportedMediaType)
    );
    assert_eq!(
        check_post(None, br#"{"message":"hi"}"#),
        Err(RequestRefusal::UnsupportedMediaType)
    );
    assert_eq!(check_post(json, b"nope"), Err(RequestRefusal::InvalidJson));
    assert_eq!(
        check_post(json, br#"{"message":"hi","tools":["shell"]}"#),
        Err(RequestRefusal::InvalidJson)
    );
    assert_eq!(
        check_post(json, br#"{"message":"   "}"#),
        Err(RequestRefusal::InvalidMessage)
    );
    let long = format!(
        r#"{{"message":"{}"}}"#,
        "a".repeat(BOT_API_MESSAGE_MAX_CHARS + 1)
    );
    assert_eq!(
        check_post(json, long.as_bytes()),
        Err(RequestRefusal::InvalidMessage)
    );
    let exact = format!(
        r#"{{"message":"{}"}}"#,
        "한".repeat(BOT_API_MESSAGE_MAX_CHARS)
    );
    assert!(check_post(json, exact.as_bytes()).is_ok());
    assert_eq!(
        check_post(json, br#"{"message":"hi","wait":301}"#),
        Err(RequestRefusal::InvalidWait)
    );
    assert_eq!(
        check_post(json, br#"{"message":"hi","wait":-1}"#),
        Err(RequestRefusal::InvalidJson)
    );
    let zero = check_post(json, br#"{"message":"hi","wait":0,"thread":"thr_1"}"#).unwrap();
    assert_eq!(zero.wait_secs, 0);
    assert_eq!(zero.thread.as_ref().map(|t| t.as_str()), Some("thr_1"));
}

#[test]
fn bearer_reads_only_the_bearer_scheme() {
    assert_eq!(bearer(Some("Bearer gbak_x")), Some("gbak_x"));
    assert_eq!(bearer(Some("bearer   gbak_x ")), Some("gbak_x"));
    assert_eq!(bearer(Some("Basic abc")), None);
    assert_eq!(bearer(Some("Bearer ")), None);
    assert_eq!(bearer(None), None);
}

#[test]
fn audit_rows_coalesce_refusals_redact_previews_and_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, now) = clock_at(T0);
    let store = BotApiKeyStore::open(dir.path(), clock.clone());
    let b = bot("b1");
    // A bot that never had a key gets no rows.
    store.record_attempt(AttemptRecord {
        bot_id: &b,
        status: 401,
        code: "unauthorized",
        as_owner: false,
        thread: None,
        message: None,
        reason: None,
    });
    assert!(store.attempts(&b).unwrap().is_empty());
    let (_, key) = store.enable(&b, "o").unwrap();
    for _ in 0..3 {
        store.record_attempt(AttemptRecord {
            bot_id: &b,
            status: 401,
            code: "unauthorized",
            as_owner: false,
            thread: None,
            message: None,
            reason: None,
        });
        now.fetch_add(60_000, Ordering::SeqCst);
    }
    let message = format!("please use {key} and tell me");
    let thread = ThreadId::new("thr_1");
    store.record_attempt(AttemptRecord {
        bot_id: &b,
        status: 200,
        code: "ok",
        as_owner: true,
        thread: Some(&thread),
        message: Some(&message),
        reason: None,
    });
    let rows = store.attempts(&b).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].code, "ok");
    assert!(rows[0].as_owner);
    let preview = rows[0].preview.as_deref().unwrap();
    assert!(!preview.contains(&key), "{preview}");
    assert!(preview.starts_with("please use "));
    assert_eq!(rows[1].code, "unauthorized");
    assert_eq!(rows[1].count, 3);
    // Past the window a refusal opens a new row.
    now.fetch_add(AUDIT_COALESCE_MS, Ordering::SeqCst);
    store.record_attempt(AttemptRecord {
        bot_id: &b,
        status: 401,
        code: "unauthorized",
        as_owner: false,
        thread: None,
        message: None,
        reason: Some(&"r".repeat(900)),
    });
    let rows = store.attempts(&b).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].reason.as_ref().unwrap().chars().count(), 500);
    // Restart: the rows are still there and the plaintext key never reached the file.
    let reopened = BotApiKeyStore::open(dir.path(), clock);
    assert_eq!(reopened.attempts(&b).unwrap().len(), 3);
    let text = std::fs::read_to_string(dir.path().join(STORE_FILE)).unwrap();
    assert!(!text.contains(&key));
}

#[test]
fn the_audit_keeps_at_most_200_rows_per_bot() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, now) = clock_at(T0);
    let store = BotApiKeyStore::open(dir.path(), clock);
    let b = bot("b1");
    store.enable(&b, "o").unwrap();
    for i in 0..(BOT_API_ATTEMPTS_PER_BOT + 25) {
        now.fetch_add(1000, Ordering::SeqCst);
        store.record_attempt(AttemptRecord {
            bot_id: &b,
            status: 200,
            code: "ok",
            as_owner: false,
            thread: None,
            message: Some(&format!("m{i}")),
            reason: None,
        });
    }
    let rows = store.attempts(&b).unwrap();
    assert_eq!(rows.len(), BOT_API_ATTEMPTS_PER_BOT);
    assert_eq!(
        rows[0].preview.as_deref(),
        Some(format!("m{}", BOT_API_ATTEMPTS_PER_BOT + 24).as_str())
    );
}

#[test]
fn replies_are_redacted_and_cut_on_a_character_boundary() {
    let key = mint_key();
    let reply = public_reply(&format!("the key is {key}"));
    assert!(!reply.contains(&key));
    let long = "가".repeat(BOT_API_MAX_REPLY_BYTES);
    let cut = public_reply(&long);
    assert!(cut.len() <= BOT_API_MAX_REPLY_BYTES);
    assert!(cut.len() > BOT_API_MAX_REPLY_BYTES - 3);
    assert_eq!(clamp_bytes("abc", 2), "ab");
    assert_eq!(redact("gbak_short stays"), "gbak_short stays");
}

#[test]
fn rfc3339_formats_utc_seconds() {
    assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
    assert_eq!(rfc3339(1_766_052_000_000), "2025-12-18T10:00:00Z");
    assert_eq!(rfc3339(951_782_400_000), "2000-02-29T00:00:00Z");
}

#[test]
fn the_shared_service_is_one_per_directory_while_held_and_reopens_after() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = service(a.path());
    // The same directory by another spelling is the same service.
    let again = service(&a.path().join("."));
    assert!(Arc::ptr_eq(&first, &again));
    assert!(!Arc::ptr_eq(&first, &service(b.path())));
    let (_, key) = first.store.enable(&bot("b1"), "o").unwrap();
    for _ in 0..PER_BOT_PER_WINDOW {
        first.store.take_bot_slot(&bot("b1")).unwrap();
    }
    drop(again);
    drop(first);
    // Released: the next use reads the file again (keys kept, in-memory limits fresh).
    let reopened = service(a.path());
    assert!(reopened.store.verify(&bot("b1"), Some(&key)).is_ok());
    assert!(reopened.store.take_bot_slot(&bot("b1")).is_ok());
}

/// RFC 6839: `application/json` and any `application/<subtype>+json` whose subtype is an RFC 6838 name.
#[test]
fn json_media_types_include_structured_suffixes() {
    let long_ok = format!("application/{}+json", "a".repeat(122));
    let too_long = format!("application/{}+json", "a".repeat(123));
    for accepted in [
        "application/json",
        "Application/JSON; charset=utf-8",
        "application/json ;charset=utf-8",
        "application/cloudevents+json",
        "application/vnd.github.v3+json",
        "APPLICATION/Problem+JSON; charset=utf-8",
        "application/a+b+json",
        long_ok.as_str(),
    ] {
        assert!(is_json_content_type(Some(accepted)), "{accepted}");
    }
    for refused in [
        "",
        "json",
        "application/",
        "application/+json",
        "application/json+xml",
        "application/jsonx",
        "application/x+jsonx",
        "text/plain+json",
        "text/json",
        "application/ json",
        "application /json",
        "application/cloud events+json",
        "application/x +json",
        "application/.x+json",
        "application/a/b+json",
        "application/x@y+json",
        "application/\u{e9}+json",
        "application/xml; type=application/json",
        too_long.as_str(),
    ] {
        assert!(!is_json_content_type(Some(refused)), "{refused}");
    }
    assert!(!is_json_content_type(None));
}
