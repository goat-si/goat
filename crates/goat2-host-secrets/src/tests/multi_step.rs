//! Sign-in pages that ask for the username first and the password on the next page: a fill that typed
//! only the username keeps the password for one more fill.

use super::*;

const USER: &str = "step-one-user";
const PASSWORD: &str = "step-two-password";

async fn saved_login(key: Option<&str>) -> (Harness, SecretRef) {
    let h = Harness::new(login_options());
    h.answer(login(USER, PASSWORD, key)).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    (h, secret_ref)
}

/// One login fill that reports `delivery`, with the username and password it was handed.
async fn fill(
    h: &Harness,
    secret_ref: &SecretRef,
    delivery: LoginDelivery,
) -> Result<(String, String), Reason> {
    let handed = Mutex::new(None);
    let me = thread();
    let used = h
        .service
        .use_login(target(secret_ref, &me, ORIGIN), |item| {
            *handed.lock().unwrap() = Some((item.username.clone(), item.password.clone()));
            done(delivery)
        })
        .await;
    match used {
        Ok(reported) => {
            assert_eq!(reported, delivery);
            Ok(handed.into_inner().unwrap().unwrap())
        }
        failed => Err(use_reason(failed)),
    }
}

#[tokio::test]
async fn a_username_only_fill_keeps_the_password_for_exactly_one_more_fill() {
    let (h, secret_ref) = saved_login(None).await;
    assert_eq!(
        fill(&h, &secret_ref, LoginDelivery::UsernameOnly).await,
        Ok((USER.into(), PASSWORD.into()))
    );
    let kept = h.store.values();
    assert_eq!(kept.len(), 1);
    assert!(!kept[0].contains(USER), "the typed username is not kept");
    assert_eq!(
        fill(&h, &secret_ref, LoginDelivery::Complete).await,
        Ok((String::new(), PASSWORD.into()))
    );
    assert!(h.store.values().is_empty());
    assert_eq!(
        fill(&h, &secret_ref, LoginDelivery::Complete).await,
        Err(Reason::RefUnavailable)
    );
}

#[tokio::test]
async fn any_second_step_that_may_have_typed_spends_the_ref() {
    for second in [
        LoginDelivery::Partial,
        LoginDelivery::UsernameOnly,
        LoginDelivery::Uncertain,
    ] {
        let (h, secret_ref) = saved_login(None).await;
        fill(&h, &secret_ref, LoginDelivery::UsernameOnly)
            .await
            .unwrap();
        fill(&h, &secret_ref, second).await.unwrap();
        assert!(h.store.values().is_empty(), "{second:?}");
    }
}

#[tokio::test]
async fn a_partial_fill_that_did_not_prove_username_only_still_spends_the_ref() {
    for delivery in [LoginDelivery::Partial, LoginDelivery::Uncertain] {
        let (h, secret_ref) = saved_login(None).await;
        fill(&h, &secret_ref, delivery).await.unwrap();
        assert!(h.store.values().is_empty(), "{delivery:?}");
    }
}

#[tokio::test]
async fn the_kept_password_expires_and_an_untyped_second_step_does_not_extend_it() {
    let (h, secret_ref) = saved_login(None).await;
    fill(&h, &secret_ref, LoginDelivery::UsernameOnly)
        .await
        .unwrap();
    h.advance(PASSWORD_AFTER_USERNAME_MS - 1);
    // Refused before typing: the password stays, with the time it had left.
    fill(&h, &secret_ref, LoginDelivery::None).await.unwrap();
    assert_eq!(h.service.sweep().0, 0);
    h.advance(1);
    assert_eq!(
        fill(&h, &secret_ref, LoginDelivery::Complete).await,
        Err(Reason::RefExpired)
    );
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn the_sweep_removes_a_kept_password_after_its_window() {
    let (h, secret_ref) = saved_login(None).await;
    fill(&h, &secret_ref, LoginDelivery::UsernameOnly)
        .await
        .unwrap();
    h.advance(PASSWORD_AFTER_USERNAME_MS);
    assert_eq!(h.service.sweep().0, 1);
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn a_username_only_fill_never_lets_a_login_outlive_its_own_ref() {
    let (h, secret_ref) = saved_login(None).await;
    h.advance(SECRET_REF_TTL_MS - 1);
    fill(&h, &secret_ref, LoginDelivery::UsernameOnly)
        .await
        .unwrap();
    h.advance(2);
    assert_eq!(
        fill(&h, &secret_ref, LoginDelivery::Complete).await,
        Err(Reason::RefExpired)
    );
}

#[tokio::test]
async fn an_authenticator_still_works_after_both_steps() {
    let (h, secret_ref) = saved_login(Some("JBSWY3DPEHPK3PXP")).await;
    fill(&h, &secret_ref, LoginDelivery::UsernameOnly)
        .await
        .unwrap();
    assert_eq!(
        fill(&h, &secret_ref, LoginDelivery::Complete).await,
        Ok((String::new(), PASSWORD.into()))
    );
    assert!(!h.store.values().iter().any(|v| v.contains(PASSWORD)));
    let me = thread();
    assert_eq!(
        h.service
            .use_one_time_code(target(&secret_ref, &me, ORIGIN), |_| done(
                LoginDelivery::Complete
            ))
            .await
            .unwrap(),
        LoginDelivery::Complete
    );
}
