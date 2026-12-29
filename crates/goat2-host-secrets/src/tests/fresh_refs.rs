//! Every answer gets a ref of its own, with the request harness of the parent module.

use super::*;

use std::collections::HashSet;

impl Harness {
    /// The keyed hash of thread and request, as an older version made it its ref.
    pub(super) fn request_key(&self) -> String {
        let salt = self.store.get("secret-request-salt").unwrap().unwrap();
        let salt: String = salt.iter().map(|b| format!("{b:02x}")).collect();
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, salt.as_bytes());
        let text = format!("{THREAD}\0{REQUEST}");
        let digest = ring::hmac::sign(&key, text.as_bytes());
        let half = &digest.as_ref()[..16];
        half.iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn ask_again(h: &Harness) {
    h.ledger.request.lock().unwrap().status = SecretRequestStatus::Pending;
}

#[tokio::test]
async fn a_request_answered_again_never_reuses_a_ref() {
    let h = Harness::new(Options::default());
    let mut refs = HashSet::new();
    for n in 0..8 {
        h.answer(save(&format!("value-{n}"))).await.unwrap();
        let secret_ref = h.saved_ref().unwrap();
        assert!(secret_ref.is_well_formed());
        assert_eq!(
            h.saved_ref().as_ref(),
            Some(&secret_ref),
            "it never changes"
        );
        assert!(refs.insert(secret_ref.clone()), "a ref came back");
        for old in refs.iter().filter(|old| **old != secret_ref) {
            assert_eq!(
                reason(h.service.consume(old, SCOPE)),
                Reason::RefUnavailable
            );
        }
        if n % 2 == 0 {
            assert_eq!(h.service.discard_answer(&thread(), &request_id()), Ok(true));
        } else {
            let value = h.service.consume(&secret_ref, SCOPE).unwrap();
            assert_eq!(value.expose(), format!("value-{n}"));
        }
        ask_again(&h);
    }
}

#[tokio::test]
async fn an_older_ref_does_not_reach_the_value_of_a_later_answer() {
    let h = Harness::new(login_options());
    h.answer(login("first-user", "first-password", None))
        .await
        .unwrap();
    let first = h.saved_ref().unwrap();
    let me = thread();
    // While a fill holds the first value, the person takes it back and answers again.
    let delivered = h
        .service
        .use_login(target(&first, &me, ORIGIN), |_| async {
            assert!(h.service.discard_answer(&thread(), &request_id()).is_err());
            ask_again(&h);
            h.answer(login("second-user", "second-password", None))
                .await
                .unwrap();
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(delivered, LoginDelivery::None);
    let values = h.store.values();
    assert!(!values.iter().any(|value| value.contains("first-password")));
    let second = h.saved_ref().unwrap();
    assert_ne!(first, second);
    h.service
        .use_login(target(&second, &me, ORIGIN), |item| async move {
            assert_eq!(item.password, "second-password");
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .await
        .unwrap();
}

/// What a version before random refs stored: the name is the keyed hash of thread and request.
fn store_like_an_older_version(h: &Harness, value: &str) -> SecretRef {
    let key = h.request_key();
    let envelope = serde_json::json!({"scope": SCOPE, "value": value, "savedAt": START});
    h.store
        .set(
            &format!("secret-request-{key}"),
            envelope.to_string().as_bytes(),
        )
        .unwrap();
    SecretRef::new(format!("secret-ref:{key}"))
}

#[tokio::test]
async fn a_ref_from_an_older_version_works_until_it_expires() {
    let h = Harness::new(Options::default());
    let older = store_like_an_older_version(&h, "older-value");
    assert_eq!(h.saved_ref(), Some(older.clone()));
    assert_eq!(
        h.service.consume(&older, SCOPE).unwrap().expose(),
        "older-value"
    );

    let older = store_like_an_older_version(&h, "older-value");
    assert_eq!(h.service.discard_answer(&thread(), &request_id()), Ok(true));
    assert_eq!(
        reason(h.service.consume(&older, SCOPE)),
        Reason::RefUnavailable
    );

    let older = store_like_an_older_version(&h, "older-value");
    h.advance(SECRET_REF_TTL_MS + 1);
    assert_eq!(reason(h.service.consume(&older, SCOPE)), Reason::RefExpired);
}

#[tokio::test]
async fn an_answer_that_cannot_be_looked_up_is_never_reported_gone() {
    let h = Harness::new(Options::default());
    h.answer(save("still-there")).await.unwrap();
    h.store.gets_fail.store(true, Ordering::SeqCst);
    assert!(h.saved_ref().is_none());
    assert!(h.service.discard_answer(&thread(), &request_id()).is_err());
    ask_again(&h);
    let declined = h.answer(SecretRequestAnswer::Decline).await;
    assert_eq!(reason(declined), Reason::StoreFailed);
    h.store.gets_fail.store(false, Ordering::SeqCst);
    assert!(h.saved_ref().is_some());
}

#[tokio::test]
async fn a_damaged_value_of_another_request_stops_nothing() {
    let h = Harness::new(Options::default());
    let damaged = format!("secret-request-{}", "d".repeat(32));
    h.store.set(&damaged, b"not an envelope").unwrap();
    h.answer(save("fine")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        h.service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "fine"
    );
    // Whose value that was cannot be told, so nobody is told that nothing is left, until the sweep took it.
    assert!(h.service.discard_answer(&thread(), &request_id()).is_err());
    h.service.sweep();
    assert_eq!(
        h.service.discard_answer(&thread(), &request_id()),
        Ok(false)
    );
}

#[tokio::test]
async fn a_damaged_value_from_an_older_version_is_still_taken_back() {
    let h = Harness::new(Options::default());
    let name = format!("secret-request-{}", h.request_key());
    h.store.set(&name, b"not an envelope").unwrap();
    assert_eq!(h.service.discard_answer(&thread(), &request_id()), Ok(true));
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn a_value_held_by_a_fill_is_never_reported_gone() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    h.service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| async {
            // The first call deletes the stored copy, so the second finds no name for it.
            for _ in 0..2 {
                assert!(h.service.discard_answer(&thread(), &request_id()).is_err());
            }
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    assert_eq!(
        h.service.discard_answer(&thread(), &request_id()),
        Ok(false)
    );
}

#[tokio::test]
async fn a_delivered_file_is_found_again_without_its_ref() {
    let directory = tempfile::tempdir().unwrap();
    let h = Harness::new(Options {
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        ..Options::default()
    });
    h.answer(save("cf_token")).await.unwrap();
    let file = h.service.save_to_file(&thread(), &request_id()).await;
    let again = h.service.save_to_file(&thread(), &request_id()).await;
    assert_eq!(file, again);
    assert!(h.saved_ref().is_none());
    assert_eq!(h.service.discard_answer(&thread(), &request_id()), Ok(true));
    assert!(!file.unwrap().exists());
}

#[tokio::test]
async fn a_delivered_file_does_not_hide_a_value_that_cannot_be_read() {
    let directory = tempfile::tempdir().unwrap();
    let h = Harness::new(Options {
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        ..Options::default()
    });
    h.answer(save("cf_token")).await.unwrap();
    let stored = h.store.values.lock().unwrap().clone();
    h.service
        .save_to_file(&thread(), &request_id())
        .await
        .unwrap();
    // As if the process ended between writing the file and removing the stored copy.
    *h.store.values.lock().unwrap() = stored;
    h.store.gets_fail.store(true, Ordering::SeqCst);
    assert!(h.service.discard_answer(&thread(), &request_id()).is_err());
    h.store.gets_fail.store(false, Ordering::SeqCst);
    assert_eq!(h.service.discard_answer(&thread(), &request_id()), Ok(true));
    assert!(h.saved_ref().is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_value_of_another_request_does_not_stop_a_decline() {
    let directory = temp_dir();
    let root = directory.path().join("secrets");
    let store = Arc::new(FileSecretStore::open(&root).unwrap());
    // A folder under a value's name cannot be read as a value.
    let unreadable = root.join(format!("secret-request-{}.bin", "e".repeat(32)));
    std::fs::create_dir(&unreadable).unwrap();
    let service = SecretRequests::new(
        store,
        Arc::new(FakeLedgerHandle::new()),
        None,
        Arc::new(|| START),
    )
    .unwrap();
    let decline = answer_input(SecretRequestAnswer::Decline);
    service.answer(decline).await.unwrap();
    // Whether that one was this request's cannot be known.
    assert!(service.discard_answer(&thread(), &request_id()).is_err());
}
