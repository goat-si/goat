//! #5561: issuer identifiers compare exactly (RFC 8414 section 3.3, RFC 9207 section 2.4). A trailing slash makes
//! another issuer. Only a server without a protected-resource document, whose issuer GOAT derives from its origin,
//! accepts either spelling of that origin, and then binds the one its metadata states.

use super::*;

#[tokio::test]
async fn metadata_for_a_trailing_slash_spelling_of_the_declared_issuer_is_refused() {
    let e = env().await;
    // The protected resource names `<origin>/`; the metadata at that issuer's location says `<origin>`.
    *e.fake.prm_issuer.lock().unwrap() = Some(format!("{}/", base(&e.fake)));
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Discovery
    );
    // And the other way round: the protected resource names `<origin>`, the metadata says `<origin>/`.
    *e.fake.prm_issuer.lock().unwrap() = None;
    *e.fake.as_issuer.lock().unwrap() = Some(format!("{}/", base(&e.fake)));
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Discovery
    );
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_callback_iss_must_equal_the_issuer_exactly() {
    let e = env().await;
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let mut cb = browser(&started.authorization_url).await;
    cb.iss = Some(format!("{}/", base(&e.fake)));
    assert_eq!(
        e.broker.complete_login(cb).await.unwrap_err(),
        McpOAuthErrorCode::IssuerMismatch
    );
    assert_eq!(e.fake.code_exchanges.load(Ordering::SeqCst), 0);
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
}

#[tokio::test]
async fn a_server_without_a_resource_document_binds_the_issuer_its_metadata_states() {
    let e = env().await;
    e.fake.no_prm.store(true, Ordering::SeqCst);
    let with_slash = format!("{}/", base(&e.fake));
    *e.fake.as_issuer.lock().unwrap() = Some(with_slash.clone());

    // `<origin>/` is a spelling of the derived origin issuer: accepted, and bound as stated.
    signed_in(&e).await;
    let conn = e.broker.status().connections[0].clone();
    assert_eq!(conn.state, McpOAuthState::Connected);
    assert_eq!(conn.issuer.as_deref(), Some(with_slash.as_str()));

    // From then on the callback must name exactly that issuer.
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let mut cb = browser(&started.authorization_url).await;
    cb.iss = Some(base(&e.fake));
    assert_eq!(
        e.broker.complete_login(cb).await.unwrap_err(),
        McpOAuthErrorCode::IssuerMismatch
    );

    // Any other issuer at the origin's metadata location is another authorization server.
    *e.fake.as_issuer.lock().unwrap() = Some(format!("{}/tenant", base(&e.fake)));
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Discovery
    );
}
