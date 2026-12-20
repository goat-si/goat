//! Fail-first unit tests for macOS Keychain duplicate-item bounded backoff & atomic
//! add->update fallback coordinator (`crate::keychain_write`).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Duration;

use crate::keychain_write::{
    ERR_SEC_ALLOCATE, ERR_SEC_AUTH_FAILED, ERR_SEC_DUPLICATE_ITEM, ERR_SEC_INTERACTION_NOT_ALLOWED,
    ERR_SEC_IO, ERR_SEC_ITEM_NOT_FOUND, ERR_SEC_NO_SUCH_KEYCHAIN, ERR_SEC_NOT_AVAILABLE,
    ERR_SEC_PARAM, ERR_SEC_UNIMPLEMENTED, ERR_SEC_USER_CANCELED, KeychainBackoffConfig,
    KeychainWriteError, KeychainWriteOutcome, KeychainWritePhase, KeychainWriteResolution,
    PermanentKeychainErrorKind, parse_os_status_from_text, retry_keychain_write_with_backoff,
    retry_keychain_write_with_backoff_async,
};

#[test]
fn fast_path_add_succeeds_without_update_or_backoff() {
    let config = KeychainBackoffConfig::default();
    let mut add_calls = 0u32;
    let mut update_calls = 0u32;
    let mut delays = Vec::new();

    let outcome = retry_keychain_write_with_backoff(
        &config,
        || {
            add_calls += 1;
            Ok(())
        },
        || {
            update_calls += 1;
            Ok(())
        },
        |d| delays.push(d),
        |_, _| Duration::ZERO,
    )
    .expect("add should succeed");

    assert_eq!(
        outcome,
        KeychainWriteOutcome {
            resolution: KeychainWriteResolution::Added,
            attempts: 1,
            total_backoff: Duration::ZERO,
        }
    );
    assert_eq!(add_calls, 1);
    assert_eq!(update_calls, 0);
    assert!(delays.is_empty());
}

#[test]
fn duplicate_item_immediately_falls_back_to_atomic_update() {
    let config = KeychainBackoffConfig::default();
    let mut add_calls = 0u32;
    let mut update_calls = 0u32;
    let mut delays = Vec::new();

    let outcome = retry_keychain_write_with_backoff(
        &config,
        || {
            add_calls += 1;
            Err(ERR_SEC_DUPLICATE_ITEM)
        },
        || {
            update_calls += 1;
            Ok(())
        },
        |d| delays.push(d),
        |_, _| Duration::ZERO,
    )
    .expect("update fallback should succeed");

    assert_eq!(
        outcome,
        KeychainWriteOutcome {
            resolution: KeychainWriteResolution::UpdatedOnDuplicate,
            attempts: 1,
            total_backoff: Duration::ZERO,
        }
    );
    assert_eq!(add_calls, 1);
    assert_eq!(update_calls, 1);
    assert!(delays.is_empty());
}

#[test]
fn retries_transient_contention_races_with_bounded_exp_backoff_and_capped_jitter() {
    let config = KeychainBackoffConfig::new(
        5,
        Duration::from_millis(20),
        Duration::from_millis(50),
        Duration::from_millis(10),
    );
    // Attempt 1: Add(-25299) -> Update(-25300) (concurrent delete race)
    // Attempt 2: Add(-25299) -> Update(-25299) (duplicate contention)
    // Attempt 3: Add(-36)                      (transient I/O lock contention)
    // Attempt 4: Add(-25299) -> Update(Ok)     (succeeds)
    let mut add_seq = VecDeque::from([
        Err(ERR_SEC_DUPLICATE_ITEM),
        Err(ERR_SEC_DUPLICATE_ITEM),
        Err(ERR_SEC_IO),
        Err(ERR_SEC_DUPLICATE_ITEM),
    ]);
    let mut update_seq = VecDeque::from([
        Err(ERR_SEC_ITEM_NOT_FOUND),
        Err(ERR_SEC_DUPLICATE_ITEM),
        Ok(()),
    ]);
    let mut delays = Vec::new();

    let outcome = retry_keychain_write_with_backoff(
        &config,
        || add_seq.pop_front().expect("add step"),
        || update_seq.pop_front().expect("update step"),
        |d| delays.push(d),
        // Intentionally return huge jitter to verify strict clamping to max_jitter (10ms).
        |_, _| Duration::from_secs(999),
    )
    .expect("should recover on attempt 4");

    assert_eq!(
        outcome.resolution,
        KeychainWriteResolution::UpdatedOnDuplicate
    );
    assert_eq!(outcome.attempts, 4);
    // Backoffs: attempt 1 -> 20 + 10 = 30ms; attempt 2 -> 40 + 10 = 50ms; attempt 3 -> min(80, 50) + 10 = 60ms.
    assert_eq!(
        delays,
        vec![
            Duration::from_millis(30),
            Duration::from_millis(50),
            Duration::from_millis(60),
        ]
    );
    assert_eq!(outcome.total_backoff, Duration::from_millis(140));
}

#[test]
fn bounded_retry_exhaustion_returns_structured_error_without_trailing_delay() {
    let config = KeychainBackoffConfig::new(
        3,
        Duration::from_millis(15),
        Duration::from_millis(100),
        Duration::from_millis(5),
    );
    let mut delays = Vec::new();
    let err = retry_keychain_write_with_backoff(
        &config,
        || Err(ERR_SEC_DUPLICATE_ITEM),
        || Err(ERR_SEC_ITEM_NOT_FOUND),
        |d| delays.push(d),
        |_, cap| cap,
    )
    .expect_err("must exhaust retries");

    assert_eq!(
        err,
        KeychainWriteError::RetryExhausted {
            attempts: 3,
            last_phase: KeychainWritePhase::Update,
            last_os_status: ERR_SEC_ITEM_NOT_FOUND,
            total_backoff: Duration::from_millis(55),
        }
    );
    // 3 attempts => exactly 2 backoff waits (no sleep after final attempt).
    assert_eq!(
        delays,
        vec![Duration::from_millis(20), Duration::from_millis(35)]
    );

    // max_attempts == 0 clamps to 1 and performs 0 delays.
    let clamped = KeychainBackoffConfig::new(
        0,
        Duration::from_millis(10),
        Duration::from_millis(20),
        Duration::from_millis(5),
    );
    let mut single_delays = Vec::new();
    let single_err = retry_keychain_write_with_backoff(
        &clamped,
        || Err(ERR_SEC_IO),
        || Ok(()),
        |d| single_delays.push(d),
        |_, _| Duration::ZERO,
    )
    .expect_err("single attempt must fail");
    assert_eq!(
        single_err,
        KeychainWriteError::RetryExhausted {
            attempts: 1,
            last_phase: KeychainWritePhase::Add,
            last_os_status: ERR_SEC_IO,
            total_backoff: Duration::ZERO,
        }
    );
    assert!(single_delays.is_empty());
}

#[test]
fn permanent_os_errors_fail_closed_immediately_in_add_and_update_phases() {
    let config = KeychainBackoffConfig::default();

    let permanent_cases = [
        (ERR_SEC_AUTH_FAILED, PermanentKeychainErrorKind::AuthFailed),
        (
            ERR_SEC_INTERACTION_NOT_ALLOWED,
            PermanentKeychainErrorKind::InteractionNotAllowed,
        ),
        (
            ERR_SEC_USER_CANCELED,
            PermanentKeychainErrorKind::UserCanceled,
        ),
        (
            ERR_SEC_NO_SUCH_KEYCHAIN,
            PermanentKeychainErrorKind::NoSuchKeychain,
        ),
        (ERR_SEC_PARAM, PermanentKeychainErrorKind::InvalidParam),
        (
            ERR_SEC_UNIMPLEMENTED,
            PermanentKeychainErrorKind::Unavailable,
        ),
        (
            ERR_SEC_NOT_AVAILABLE,
            PermanentKeychainErrorKind::Unavailable,
        ),
        (ERR_SEC_ALLOCATE, PermanentKeychainErrorKind::Other),
        (0, PermanentKeychainErrorKind::Other),
        (-99_999, PermanentKeychainErrorKind::Other),
    ];

    for (code, expected_kind) in permanent_cases {
        // Add phase immediate abort.
        let mut add_calls = 0u32;
        let mut delays = Vec::new();
        let err = retry_keychain_write_with_backoff(
            &config,
            || {
                add_calls += 1;
                Err(code)
            },
            || Ok(()),
            |d| delays.push(d),
            |_, _| Duration::ZERO,
        )
        .expect_err("permanent add error must abort");
        assert_eq!(
            err,
            KeychainWriteError::Permanent {
                phase: KeychainWritePhase::Add,
                os_status: code,
                kind: expected_kind,
            }
        );
        assert_eq!(add_calls, 1, "code {code} in Add must not retry");
        assert!(delays.is_empty(), "code {code} in Add must not delay");

        // Update phase immediate abort after duplicate item.
        let mut update_calls = 0u32;
        let mut delays = Vec::new();
        let err = retry_keychain_write_with_backoff(
            &config,
            || Err(ERR_SEC_DUPLICATE_ITEM),
            || {
                update_calls += 1;
                Err(code)
            },
            |d| delays.push(d),
            |_, _| Duration::ZERO,
        )
        .expect_err("permanent update error must abort");
        assert_eq!(
            err,
            KeychainWriteError::Permanent {
                phase: KeychainWritePhase::Update,
                os_status: code,
                kind: expected_kind,
            }
        );
        assert_eq!(update_calls, 1, "code {code} in Update must not retry");
        assert!(delays.is_empty(), "code {code} in Update must not delay");
    }

    // ERR_SEC_ITEM_NOT_FOUND (-25300) in the Add phase is permanent (only retryable in Update).
    let mut add_calls = 0u32;
    let mut delays = Vec::new();
    let err = retry_keychain_write_with_backoff(
        &config,
        || {
            add_calls += 1;
            Err(ERR_SEC_ITEM_NOT_FOUND)
        },
        || Ok(()),
        |d| delays.push(d),
        |_, _| Duration::ZERO,
    )
    .expect_err("item-not-found in Add must fail closed");
    assert_eq!(
        err,
        KeychainWriteError::Permanent {
            phase: KeychainWritePhase::Add,
            os_status: ERR_SEC_ITEM_NOT_FOUND,
            kind: PermanentKeychainErrorKind::Other,
        }
    );
    assert_eq!(add_calls, 1);
    assert!(delays.is_empty());
}

#[test]
fn text_status_parser_is_precise_and_never_matches_ordinary_hyphenated_strings() {
    assert_eq!(
        parse_os_status_from_text("errSecDuplicateItem"),
        Some(ERR_SEC_DUPLICATE_ITEM)
    );
    assert_eq!(
        parse_os_status_from_text("write failed: OSStatus -25299"),
        Some(ERR_SEC_DUPLICATE_ITEM)
    );
    assert_eq!(
        parse_os_status_from_text("status=-25300 during update"),
        Some(ERR_SEC_ITEM_NOT_FOUND)
    );
    assert_eq!(
        parse_os_status_from_text("denied (-25308) while locked"),
        Some(ERR_SEC_INTERACTION_NOT_ALLOWED)
    );
    assert_eq!(
        parse_os_status_from_text("-25299"),
        Some(ERR_SEC_DUPLICATE_ITEM)
    );
    assert_eq!(
        parse_os_status_from_text("code: -25293 (errSecAuthFailed)"),
        Some(ERR_SEC_AUTH_FAILED)
    );

    // Must NOT false-positive on hyphenated non-status tokens.
    for benign in [
        "aes-128-gcm",
        "2026-12-04",
        "key-50-secret-token",
        "item-36-value",
        "buf-108-end",
        "prefixerrSecDuplicateItemsuffix",
        "",
    ] {
        assert_eq!(
            parse_os_status_from_text(benign),
            None,
            "unexpected match for {benign:?}"
        );
    }
}

#[tokio::test]
async fn async_coordinator_matches_sync_state_machine_deterministically() {
    let config = KeychainBackoffConfig::new(
        4,
        Duration::from_millis(10),
        Duration::from_millis(40),
        Duration::from_millis(5),
    );
    let add_seq = RefCell::new(VecDeque::from([
        Err(ERR_SEC_DUPLICATE_ITEM),
        Err(ERR_SEC_DUPLICATE_ITEM),
    ]));
    let update_seq = RefCell::new(VecDeque::from([Err(ERR_SEC_ITEM_NOT_FOUND), Ok(())]));
    let delays = RefCell::new(Vec::new());

    let outcome = retry_keychain_write_with_backoff_async(
        &config,
        || {
            let res = add_seq.borrow_mut().pop_front().expect("add");
            async move { res }
        },
        || {
            let res = update_seq.borrow_mut().pop_front().expect("update");
            async move { res }
        },
        |d| {
            delays.borrow_mut().push(d);
            async {}
        },
        |_, _| Duration::from_millis(3),
    )
    .await
    .expect("async retry should succeed");

    assert_eq!(
        outcome,
        KeychainWriteOutcome {
            resolution: KeychainWriteResolution::UpdatedOnDuplicate,
            attempts: 2,
            total_backoff: Duration::from_millis(13),
        }
    );
    assert_eq!(*delays.borrow(), vec![Duration::from_millis(13)]);
}
