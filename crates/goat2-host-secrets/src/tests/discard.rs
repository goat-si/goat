//! [SecretRequests::discard_answer], with the request harness of the parent module.

use super::*;

impl Harness {
    /// Takes the answer back: whether there was one, or an error while nobody can tell.
    pub(super) fn discard(&self) -> Result<bool, SecretRequestError> {
        self.service.discard_answer(&thread(), &request_id())
    }
}

#[tokio::test]
async fn a_discarded_answer_is_gone_and_only_once() {
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    let other = "another-thread".into();
    assert_eq!(h.service.discard_answer(&other, &request_id()), Ok(false));
    assert_eq!(h.discard(), Ok(true));
    assert!(h.store.values().is_empty());
    assert!(h.saved_ref().is_none());
    assert_eq!(h.discard(), Ok(false));
    let used = h.fill(Fill::Login, &secret_ref, LoginDelivery::Complete);
    assert_eq!(used.await, Err(Reason::RefUnavailable));
}

#[tokio::test]
async fn an_answer_discarded_during_a_fill_is_not_reported_gone_and_does_not_come_back() {
    for delivery in [LoginDelivery::None, LoginDelivery::Complete] {
        let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
        let fill = HeldFill::start(&h, Fill::Login, &secret_ref, delivery).await;
        // The fill holds the value now, so this cannot say it is gone. The first call deletes the stored copy, so the
        // second finds no name for it.
        for call in 1..=2 {
            assert!(h.discard().is_err(), "{delivery:?}, call {call}");
        }
        assert_eq!(fill.finish().await, Ok(delivery));
        assert!(h.store.values().is_empty(), "{delivery:?}");
        assert_eq!(h.discard(), Ok(false), "{delivery:?}");
    }
}

#[tokio::test]
async fn a_delivered_file_is_found_again_without_its_ref_and_discarded() {
    for deliveries in 1..=2 {
        let directory = tempfile::tempdir().unwrap();
        let (h, _) = Harness::answered(file_options(&directory), save("cf_token")).await;
        let file = h.save_to_file().await.unwrap();
        for _ in 1..deliveries {
            assert_eq!(h.save_to_file().await, Ok(file.clone()));
        }
        assert!(file.exists(), "{deliveries}");
        assert!(h.saved_ref().is_none(), "{deliveries}");
        assert_eq!(h.discard(), Ok(true), "{deliveries}");
        assert!(!file.exists(), "{deliveries}");
        assert_eq!(h.discard(), Ok(false), "{deliveries}");
    }
}

#[tokio::test]
async fn a_value_that_cannot_be_deleted_is_an_error_not_a_no() {
    let options = Options {
        remove_fails: true,
        ..login_options()
    };
    let (h, _) = Harness::answered(options, test_login()).await;
    assert!(h.discard().is_err());
}

#[tokio::test]
async fn an_answer_still_being_taken_in_is_an_error() {
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (reader_started, reader_release) = (started.clone(), release.clone());
    let reader: Arc<dyn ReferenceReader> = Arc::new(FnReader(Box::new(move |_| {
        let (started, release) = (reader_started.clone(), reader_release.clone());
        Box::pin(async move {
            started.notify_one();
            release.notified().await;
            Ok(SecretValue::new("from-the-provider"))
        })
    })));
    let h = Harness::new(Options {
        reader: Some(reader),
        ..Options::default()
    });
    let discard = async {
        started.notified().await;
        // Nothing is stored yet, and something is about to be.
        assert!(h.discard().is_err());
        release.notify_one();
    };
    let (answered, ()) = tokio::join!(h.answer(reference()), discard);
    answered.unwrap();
    assert_eq!(h.discard(), Ok(true));
    assert_eq!(h.discard(), Ok(false));
}
