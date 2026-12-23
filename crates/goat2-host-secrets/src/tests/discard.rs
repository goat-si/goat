//! [SecretRequests::discard_answer], with the request harness of the parent module.

use super::*;

#[tokio::test]
async fn a_discarded_answer_is_gone_and_only_once() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert!(
        !h.service
            .discard_answer(&"another-thread".into(), &request_id())
    );
    assert!(h.service.discard_answer(&thread(), &request_id()));
    assert!(h.store.values().is_empty());
    assert!(h.saved_ref().is_none());
    assert!(!h.service.discard_answer(&thread(), &request_id()));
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
            assert!(h.service.discard_answer(&thread(), &request_id()));
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(delivered, LoginDelivery::None);
    assert!(h.store.values().is_empty());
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
    assert!(h.service.discard_answer(&thread(), &request_id()));
    assert!(!file.exists());
    assert!(!h.service.discard_answer(&thread(), &request_id()));
}
