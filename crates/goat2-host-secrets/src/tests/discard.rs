//! [SecretRequests::discard_answer], with the request harness of the parent module.

use super::*;

#[tokio::test]
async fn a_discarded_answer_is_gone_and_only_once() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        h.service
            .discard_answer(&"another-thread".into(), &request_id()),
        Ok(false)
    );
    assert_eq!(h.service.discard_answer(&thread(), &request_id()), Ok(true));
    assert!(h.store.values().is_empty());
    assert!(h.saved_ref().is_none());
    assert_eq!(
        h.service.discard_answer(&thread(), &request_id()),
        Ok(false)
    );
    let me = thread();
    let used = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| async {
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .await;
    assert!(used.is_err());
}

#[tokio::test]
async fn a_fill_that_delivered_nothing_does_not_bring_a_discarded_answer_back() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let delivered = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| async {
            // The fill holds the value now, so this cannot say it is gone.
            assert!(h.service.discard_answer(&thread(), &request_id()).is_err());
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(delivered, LoginDelivery::None);
    assert!(h.store.values().is_empty());
    assert_eq!(
        h.service.discard_answer(&thread(), &request_id()),
        Ok(false)
    );
}

#[tokio::test]
async fn discarding_deletes_a_delivered_file_too() {
    let directory = tempfile::tempdir().unwrap();
    let h = Harness::new(Options {
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        ..Options::default()
    });
    h.answer(save("cf_token")).await.unwrap();
    let file = h
        .service
        .save_to_file(&thread(), &request_id())
        .await
        .unwrap();
    assert!(file.exists());
    assert_eq!(h.service.discard_answer(&thread(), &request_id()), Ok(true));
    assert!(!file.exists());
    assert_eq!(
        h.service.discard_answer(&thread(), &request_id()),
        Ok(false)
    );
}

#[tokio::test]
async fn a_value_that_cannot_be_deleted_is_an_error_not_a_no() {
    let h = Harness::new(Options {
        remove_fails: true,
        ..login_options()
    });
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    assert!(h.service.discard_answer(&thread(), &request_id()).is_err());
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
        assert!(h.service.discard_answer(&thread(), &request_id()).is_err());
        release.notify_one();
    };
    let (answered, ()) = tokio::join!(h.answer(reference()), discard);
    answered.unwrap();
    assert_eq!(h.service.discard_answer(&thread(), &request_id()), Ok(true));
    assert_eq!(
        h.service.discard_answer(&thread(), &request_id()),
        Ok(false)
    );
}
