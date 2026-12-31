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
            assert_eq!(h.consume(old), Err(Reason::RefUnavailable));
        }
        if n % 2 == 0 {
            assert_eq!(h.discard(), Ok(true));
        } else {
            assert_eq!(h.consume(&secret_ref), Ok(format!("value-{n}")));
        }
        ask_again(&h);
    }
}

#[tokio::test]
async fn an_older_ref_does_not_reach_the_value_of_a_later_answer() {
    let answer = login("first-user", "first-password", None);
    let (h, first) = Harness::answered(login_options(), answer).await;
    // While a fill holds the first value, the person takes it back and answers again.
    let fill = HeldFill::start(&h, Fill::Login, &first, LoginDelivery::None).await;
    assert!(h.discard().is_err());
    ask_again(&h);
    let answer = login("second-user", "second-password", None);
    h.answer(answer).await.unwrap();
    assert_eq!(fill.finish().await, Ok(LoginDelivery::None));
    let values = h.store.values();
    assert!(!values.iter().any(|value| value.contains("first-password")));
    let second = h.saved_ref().unwrap();
    assert_ne!(first, second);
    h.service
        .use_login(target(&second, &thread(), ORIGIN), |item| async move {
            assert_eq!(item.password, "second-password");
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn an_answer_that_cannot_be_looked_up_is_never_reported_gone() {
    let (h, _) = Harness::answered(Options::default(), save("still-there")).await;
    h.store.gets_fail.store(true, Ordering::SeqCst);
    assert!(h.saved_ref().is_none());
    assert!(h.discard().is_err());
    ask_again(&h);
    let declined = h.refusal(SecretRequestAnswer::Decline).await;
    assert_eq!(declined, Some(Reason::StoreFailed));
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
    assert_eq!(h.consume(&secret_ref), Ok("fine".into()));
    // Whose value that was cannot be told, so nobody is told that nothing is left, until the sweep took it.
    assert!(h.discard().is_err());
    h.service.sweep();
    assert_eq!(h.discard(), Ok(false));
}

#[tokio::test]
async fn a_delivered_file_does_not_hide_a_value_that_cannot_be_read() {
    let directory = tempfile::tempdir().unwrap();
    let (h, _) = Harness::answered(file_options(&directory), save("cf_token")).await;
    let stored = h.store.values.lock().unwrap().clone();
    h.save_to_file().await.unwrap();
    // As if the process ended between writing the file and removing the stored copy.
    *h.store.values.lock().unwrap() = stored;
    h.store.gets_fail.store(true, Ordering::SeqCst);
    assert!(h.discard().is_err());
    h.store.gets_fail.store(false, Ordering::SeqCst);
    assert_eq!(h.discard(), Ok(true));
    assert!(h.saved_ref().is_none());
}
