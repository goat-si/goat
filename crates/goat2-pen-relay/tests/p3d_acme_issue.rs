//! P3-D --autocert end to end: issuance and renewal against an in-process fake ACME CA (RFC 8555) that checks
//! TLS-ALPN-01 (RFC 8737) the way a CA does, by a TLS handshake to the relay's listener with SNI = host and ALPN
//! acme-tls/1, then checks SAN = host and a critical acmeIdentifier extension = SHA-256 of the key authorization.
//! The fake does not verify JWS signatures (instant-acme's own concern); it reads the protected header's URL and
//! JWK and the payload. Everything runs on loopback with the fake's own CA as the HTTP client's only root.

#[path = "p3d_acme_support.rs"]
mod support;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use bytes::Bytes;
use chrono::{Datelike as _, Timelike as _};
use goat2_pen_relay::SystemClock;
use goat2_pen_relay::serve::acme::{ACME_TLS_ALPN, AutocertManager, AutocertOptions, RetryTimings};
use http_body_util::{BodyExt as _, Full};
use hyper::{Request, Response, StatusCode};
use rcgen::{
    CertificateParams, IsCa, Issuer, KeyPair, PKCS_ECDSA_P256_SHA256, PublicKeyData,
    SignatureAlgorithm,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use sha2::Digest as _;
use support::*;

const DAY: Duration = Duration::from_secs(24 * 3600);

fn b64url() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
}

fn set_validity(params: &mut CertificateParams, not_before: SystemTime, not_after: SystemTime) {
    let conv = |t: SystemTime| {
        let dt: chrono::DateTime<chrono::Utc> = t.into();
        rcgen::date_time_ymd(dt.year(), dt.month() as u8, dt.day() as u8)
            + Duration::from_secs(u64::from(dt.num_seconds_from_midnight()))
    };
    params.not_before = conv(not_before);
    params.not_after = conv(not_after);
}

/// The public key of a CSR, for rcgen to sign.
struct CsrKey(Vec<u8>);

impl PublicKeyData for CsrKey {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }
    fn algorithm(&self) -> &'static SignatureAlgorithm {
        &PKCS_ECDSA_P256_SHA256
    }
}

#[derive(Default)]
struct State {
    nonce: u64,
    fail_orders: u32,
    requests: Vec<String>,
    thumbprint: Option<String>,
    orders: u32,
    token: String,
    authz_valid: bool,
    order_status: &'static str,
    chain_pem: Option<String>,
    validations: Vec<Result<(), String>>,
    /// Validations to fail on purpose (the CA expects another key authorization).
    break_validations: u32,
    validation_error: Option<String>,
}

struct Fake {
    base: String,
    ca_der: CertificateDer<'static>,
    issuer: Issuer<'static, KeyPair>,
    relay: Mutex<Option<SocketAddr>>,
    state: Mutex<State>,
}

impl Fake {
    fn order_json(&self, s: &State) -> Value {
        let mut order = json!({
            "status": s.order_status,
            "identifiers": [{"type": "dns", "value": HOST}],
            "authorizations": [format!("{}/authz/1", self.base)],
            "finalize": format!("{}/finalize/1", self.base),
        });
        if s.chain_pem.is_some() {
            order["certificate"] = json!(format!("{}/cert/1", self.base));
        }
        order
    }

    fn challenge_json(&self, s: &State) -> Value {
        let mut challenge = json!({
            "type": "tls-alpn-01",
            "url": format!("{}/chal/1", self.base),
            "token": s.token,
            "status": if s.authz_valid { "valid" } else if s.validation_error.is_some() { "invalid" } else { "pending" },
        });
        if let Some(detail) = &s.validation_error {
            challenge["error"] = json!({"type": "urn:ietf:params:acme:error:unauthorized", "detail": detail, "status": 403});
        }
        challenge
    }

    /// What a CA does for TLS-ALPN-01: a handshake to the relay with SNI = host and only acme-tls/1.
    async fn validate(&self, token: &str, thumbprint: &str) -> Result<(), String> {
        let relay = self.relay.lock().unwrap().ok_or("no relay address")?;
        let p = probe(relay, HOST, &[ACME_TLS_ALPN]).await?;
        if p.alpn.as_deref() != Some(ACME_TLS_ALPN) {
            return Err(format!("ALPN {:?}", p.alpn));
        }
        if p.chain.len() != 1 {
            return Err(format!("{} certificates", p.chain.len()));
        }
        let cert = p.chain[0].as_ref();
        if cert_dns_names(cert) != vec![HOST.to_owned()] {
            return Err(format!("SAN {:?}", cert_dns_names(cert)));
        }
        let digest = sha2::Sha256::digest(format!("{token}.{thumbprint}").as_bytes());
        let mut want = vec![0x04, 0x20];
        want.extend_from_slice(&digest);
        let ext = cert_extensions(cert)
            .into_iter()
            .find(|(oid, _, _)| oid == OID_ACME_IDENTIFIER);
        match ext {
            Some((_, true, value)) if value == want => Ok(()),
            Some((_, critical, _)) => {
                Err(format!("acmeIdentifier critical={critical} or wrong value"))
            }
            None => Err("no acmeIdentifier".to_owned()),
        }
    }
}

fn reply(
    status: StatusCode,
    nonce: u64,
    location: Option<String>,
    content_type: &str,
    body: Vec<u8>,
) -> Response<Full<Bytes>> {
    let mut b = Response::builder()
        .status(status)
        .header("replay-nonce", format!("nonce-{nonce}"))
        .header("content-type", content_type);
    if let Some(location) = location {
        b = b.header("location", location);
    }
    b.body(Full::new(Bytes::from(body))).unwrap()
}

fn reply_json(
    status: StatusCode,
    nonce: u64,
    location: Option<String>,
    body: &Value,
) -> Response<Full<Bytes>> {
    reply(
        status,
        nonce,
        location,
        "application/json",
        serde_json::to_vec(body).unwrap(),
    )
}

async fn route(
    fake: Arc<Fake>,
    req: Request<hyper::body::Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = req.uri().path().to_owned();
    let method = req.method().to_string();
    let body = req.into_body().collect().await.unwrap().to_bytes();
    let base = fake.base.clone();
    let nonce = {
        let mut s = fake.state.lock().unwrap();
        s.requests.push(format!("{method} {path}"));
        s.nonce += 1;
        s.nonce
    };
    if path == "/dir" {
        let dir = json!({
            "newNonce": format!("{base}/nonce"), "newAccount": format!("{base}/account"),
            "newOrder": format!("{base}/order"), "revokeCert": format!("{base}/revoke"),
            "keyChange": format!("{base}/key-change"),
        });
        return Ok(reply_json(StatusCode::OK, nonce, None, &dir));
    }
    if path == "/nonce" {
        return Ok(reply(StatusCode::OK, nonce, None, "text/plain", Vec::new()));
    }
    let jws: Value = serde_json::from_slice(&body).unwrap();
    let protected: Value =
        serde_json::from_slice(&b64url().decode(jws["protected"].as_str().unwrap()).unwrap())
            .unwrap();
    assert_eq!(protected["url"], format!("{base}{path}"), "JWS url");
    let payload_b64 = jws["payload"].as_str().unwrap();
    let payload: Option<Value> = (!payload_b64.is_empty())
        .then(|| serde_json::from_slice(&b64url().decode(payload_b64).unwrap()).unwrap());

    match path.as_str() {
        "/account" => {
            let jwk = &protected["jwk"];
            let mut point = vec![0x04];
            point.extend(b64url().decode(jwk["x"].as_str().unwrap()).unwrap());
            point.extend(b64url().decode(jwk["y"].as_str().unwrap()).unwrap());
            assert_eq!(
                payload.unwrap()["termsOfServiceAgreed"],
                true,
                "autocert.AcceptTOS"
            );
            fake.state.lock().unwrap().thumbprint = Some(jwk_thumbprint(&point));
            Ok(reply_json(
                StatusCode::CREATED,
                nonce,
                Some(format!("{base}/account/1")),
                &json!({"status": "valid"}),
            ))
        }
        "/order" => {
            let mut s = fake.state.lock().unwrap();
            if s.fail_orders > 0 {
                s.fail_orders -= 1;
                let problem = json!({"type": "urn:ietf:params:acme:error:serverInternal", "detail": "fake outage", "status": 500});
                return Ok(reply(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    nonce,
                    None,
                    "application/problem+json",
                    serde_json::to_vec(&problem).unwrap(),
                ));
            }
            assert_eq!(
                payload.unwrap()["identifiers"],
                json!([{"type": "dns", "value": HOST}])
            );
            s.orders += 1;
            s.token = format!("tok{}_{}", s.orders, nonce);
            s.authz_valid = false;
            s.validation_error = None;
            s.order_status = "pending";
            s.chain_pem = None;
            let order = fake.order_json(&s);
            Ok(reply_json(
                StatusCode::CREATED,
                nonce,
                Some(format!("{base}/order/1")),
                &order,
            ))
        }
        "/authz/1" => {
            let s = fake.state.lock().unwrap();
            let status = if s.authz_valid {
                "valid"
            } else if s.validation_error.is_some() {
                "invalid"
            } else {
                "pending"
            };
            let authz = json!({
                "status": status,
                "identifier": {"type": "dns", "value": HOST},
                "challenges": [{"type": "http-01", "url": format!("{base}/chal/2"), "token": "unused", "status": "pending"}, fake.challenge_json(&s)],
            });
            Ok(reply_json(StatusCode::OK, nonce, None, &authz))
        }
        "/chal/1" => {
            let (token, thumbprint) = {
                let mut s = fake.state.lock().unwrap();
                let mut thumbprint = s.thumbprint.clone().unwrap();
                if s.break_validations > 0 {
                    s.break_validations -= 1;
                    thumbprint.push_str("-other");
                }
                (s.token.clone(), thumbprint)
            };
            let result = fake.validate(&token, &thumbprint).await;
            let mut s = fake.state.lock().unwrap();
            s.authz_valid = result.is_ok();
            s.order_status = if result.is_ok() { "ready" } else { "invalid" };
            s.validation_error = result.as_ref().err().map(|e| format!("fake CA: {e}"));
            s.validations.push(result);
            // Like Let's Encrypt, the answer to the POST is "processing"; the outcome shows on the authorization.
            let mut chal = fake.challenge_json(&s);
            chal["status"] = json!("processing");
            if let Some(map) = chal.as_object_mut() {
                map.remove("error");
            }
            Ok(reply_json(StatusCode::OK, nonce, None, &chal))
        }
        "/order/1" => {
            let s = fake.state.lock().unwrap();
            Ok(reply_json(
                StatusCode::OK,
                nonce,
                None,
                &fake.order_json(&s),
            ))
        }
        "/finalize/1" => {
            let csr = b64url()
                .decode(payload.unwrap()["csr"].as_str().unwrap())
                .unwrap();
            let mut s = fake.state.lock().unwrap();
            assert_eq!(s.order_status, "ready");
            let mut params = CertificateParams::new(vec![HOST.to_owned()]).unwrap();
            let now = SystemTime::now();
            set_validity(
                &mut params,
                now - 3600 * Duration::from_secs(1),
                now + 90 * DAY,
            );
            let leaf = params
                .signed_by(&CsrKey(csr_public_key(&csr)), &fake.issuer)
                .unwrap();
            s.chain_pem = Some(format!(
                "{}{}",
                pem("CERTIFICATE", leaf.der()),
                pem("CERTIFICATE", &fake.ca_der)
            ));
            s.order_status = "valid";
            Ok(reply_json(
                StatusCode::OK,
                nonce,
                None,
                &fake.order_json(&s),
            ))
        }
        "/cert/1" => {
            let s = fake.state.lock().unwrap();
            let chain = s.chain_pem.clone().unwrap();
            Ok(reply(
                StatusCode::OK,
                nonce,
                None,
                "application/pem-certificate-chain",
                chain.into_bytes(),
            ))
        }
        _ => Ok(reply(
            StatusCode::NOT_FOUND,
            nonce,
            None,
            "text/plain",
            Vec::new(),
        )),
    }
}

fn pem(label: &str, der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap());
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

/// Starts the fake CA on loopback.
async fn fake_ca() -> Arc<Fake> {
    let ca_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Fake ACME CA");
    let ca_der = ca_params.self_signed(&ca_key).unwrap().der().clone();
    let issuer = Issuer::new(ca_params, ca_key);
    let server_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let server_cert = CertificateParams::new(vec!["127.0.0.1".to_owned()])
        .unwrap()
        .signed_by(&server_key, &issuer)
        .unwrap();
    let mut config =
        rustls::ServerConfig::builder_with_provider(goat2_pen_relay::serve::tls::provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![server_cert.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server_key.serialize_der())),
            )
            .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = Arc::new(Fake {
        base: format!("https://{addr}"),
        ca_der,
        issuer,
        relay: Mutex::new(None),
        state: Mutex::new(State {
            order_status: "pending",
            ..State::default()
        }),
    });
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let served = fake.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let fake = served.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let svc = hyper::service::service_fn(move |req| route(fake.clone(), req));
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(tls), svc)
                    .await;
            });
        }
    });
    fake
}

fn fast_timings() -> RetryTimings {
    RetryTimings {
        first_retry: Duration::from_millis(50),
        max_retry: Duration::from_millis(200),
        renew_retry: Duration::from_millis(50),
        issue_timeout: Duration::from_secs(20),
        poll_initial: Duration::from_millis(10),
        poll_timeout: Duration::from_secs(10),
    }
}

/// A manager on the fake CA, its listener's address registered with the fake for validation.
async fn manager_on(
    fake: &Arc<Fake>,
    dir: &std::path::Path,
    log: goat2_pen_relay::serve::LogSink,
) -> Arc<AutocertManager> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(fake.ca_der.clone()).unwrap();
    let options = AutocertOptions {
        directory_url: format!("{}/dir", fake.base),
        roots: Arc::new(roots),
        clock: Arc::new(SystemClock),
        timings: fast_timings(),
    };
    let m = AutocertManager::with_options(HOST, dir, Some(log), options).unwrap();
    let addr = serve_tls(m.server_config()).await;
    *fake.relay.lock().unwrap() = Some(addr);
    m
}

async fn wait_until(what: &str, lines: &Arc<Mutex<Vec<String>>>, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}; log:\n{}",
            lines.lock().unwrap().join("\n")
        );
        // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn assert_log_is_clean(lines: &Arc<Mutex<Vec<String>>>, fake: &Fake) {
    let joined = lines.lock().unwrap().join("\n");
    assert!(!joined.contains("PRIVATE"), "{joined}");
    assert!(!joined.contains("BEGIN"), "{joined}");
    let token = fake.state.lock().unwrap().token.clone();
    assert!(token.is_empty() || !joined.contains(&token), "{joined}");
}

#[tokio::test]
async fn p3d_acme_issues_through_tls_alpn_01_and_serves_the_certificate() {
    let fake = fake_ca().await;
    let tmp = tempfile::tempdir().unwrap();
    let (log, lines) = collect_log();
    let m = manager_on(&fake, tmp.path(), log).await;
    let relay = fake.relay.lock().unwrap().unwrap();
    assert_eq!(m.certificate_validity(), None);
    assert!(
        probe(relay, HOST, &[]).await.is_err(),
        "no certificate before issuance"
    );

    let run = tokio::spawn(m.clone().run());
    wait_until("issuance", &lines, || m.certificate_validity().is_some()).await;

    {
        let s = fake.state.lock().unwrap();
        assert_eq!(
            s.validations,
            vec![Ok(())],
            "the CA's TLS-ALPN-01 handshake saw the right certificate"
        );
        assert_eq!(s.orders, 1);
    }
    // The issued chain is served for the host, in the CA's order; the challenge certificate is gone.
    let p = probe(relay, HOST, &[b"http/1.1"]).await.unwrap();
    assert_eq!(p.chain.len(), 2);
    assert_eq!(cert_dns_names(p.chain[0].as_ref()), vec![HOST.to_owned()]);
    assert_eq!(p.chain[1], fake.ca_der);
    assert!(
        probe(relay, HOST, &[ACME_TLS_ALPN]).await.is_err(),
        "the challenge certificate outlived its order"
    );
    assert!(probe(relay, "attacker.example", &[]).await.is_err());

    // The DirCache layout: <host> = EC PRIVATE KEY then the chain, acme_account+key = EC PRIVATE KEY, both 0600,
    // nothing else (no temp files left).
    let text = std::fs::read_to_string(tmp.path().join(HOST)).unwrap();
    assert!(
        text.starts_with("-----BEGIN EC PRIVATE KEY-----\n"),
        "{}",
        &text[..40]
    );
    let blocks = pem_blocks(&text);
    let labels: Vec<&str> = blocks.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, ["EC PRIVATE KEY", "CERTIFICATE", "CERTIFICATE"]);
    assert_eq!(blocks[1].1, p.chain[0].as_ref());
    assert_eq!(blocks[2].1, p.chain[1].as_ref());
    assert_eq!(
        sec1_public_key(&blocks[0].1),
        cert_public_key(&blocks[1].1),
        "the cached key is the leaf's"
    );
    let account = std::fs::read_to_string(tmp.path().join("acme_account+key")).unwrap();
    let account_blocks = pem_blocks(&account);
    assert_eq!(account_blocks.len(), 1);
    assert_eq!(account_blocks[0].0, "EC PRIVATE KEY");
    assert_eq!(
        Some(jwk_thumbprint(&sec1_public_key(&account_blocks[0].1))),
        fake.state.lock().unwrap().thumbprint,
        "the cached account key is the one registered"
    );
    let mut names: Vec<String> = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["acme_account+key", HOST]);
    #[cfg(unix)]
    {
        assert_eq!(mode(&tmp.path().join(HOST)), 0o600);
        assert_eq!(mode(&tmp.path().join("acme_account+key")), 0o600);
    }

    // A second manager on the same directory (a restart) serves the cached certificate without the CA.
    let again = AutocertManager::new(HOST, tmp.path(), None).unwrap();
    assert_eq!(again.certificate_validity(), m.certificate_validity());

    let joined = lines.lock().unwrap().join("\n");
    assert!(joined.contains("obtained a certificate"), "{joined}");
    assert!(joined.contains("renewal after"), "{joined}");
    assert_log_is_clean(&lines, &fake);

    // run is single: a second loop on the same manager returns at once.
    tokio::time::timeout(Duration::from_secs(5), m.clone().run())
        .await
        .expect("a second run loop started");
    run.abort();
}

#[tokio::test]
async fn p3d_acme_retries_a_failed_issuance_with_backoff() {
    let fake = fake_ca().await;
    fake.state.lock().unwrap().fail_orders = 2;
    let tmp = tempfile::tempdir().unwrap();
    let (log, lines) = collect_log();
    let m = manager_on(&fake, tmp.path(), log).await;
    let run = tokio::spawn(m.clone().run());
    wait_until("issuance after two failures", &lines, || {
        m.certificate_validity().is_some()
    })
    .await;
    run.abort();

    let s = fake.state.lock().unwrap();
    let new_orders = s
        .requests
        .iter()
        .filter(|r| r.as_str() == "POST /order")
        .count();
    assert_eq!(new_orders, 3, "{:?}", s.requests);
    assert_eq!(s.orders, 1);
    // The account is registered once and kept across attempts.
    assert_eq!(
        s.requests
            .iter()
            .filter(|r| r.as_str() == "POST /account")
            .count(),
        1
    );
    drop(s);
    let joined = lines.lock().unwrap().join("\n");
    assert_eq!(joined.matches("fake outage").count(), 2, "{joined}");
    assert!(joined.contains("retrying after"), "{joined}");
    assert_log_is_clean(&lines, &fake);
}

#[tokio::test]
async fn p3d_acme_renews_a_cached_certificate_inside_the_window_with_the_go_account_key() {
    let fake = fake_ca().await;
    let tmp = tempfile::tempdir().unwrap();
    // A Go relay's account key and a cached certificate 10 days before expiry, its key in PKCS#8 this time.
    std::fs::write(tmp.path().join("acme_account+key"), GO_ACCOUNT_KEY).unwrap();
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let mut params = CertificateParams::new(vec![HOST.to_owned()]).unwrap();
    let now = SystemTime::now();
    set_validity(&mut params, now - 80 * DAY, now + 10 * DAY);
    let old = params.signed_by(&key, &fake.issuer).unwrap();
    let cached = format!(
        "{}{}{}",
        pem("PRIVATE KEY", &key.serialize_der()),
        pem("CERTIFICATE", old.der()),
        pem("CERTIFICATE", &fake.ca_der)
    );
    std::fs::write(tmp.path().join(HOST), cached).unwrap();

    let (log, lines) = collect_log();
    let m = manager_on(&fake, tmp.path(), log).await;
    let (_, old_not_after) = m
        .certificate_validity()
        .expect("the cached certificate is still valid");
    let relay = fake.relay.lock().unwrap().unwrap();
    assert_eq!(
        probe(relay, HOST, &[]).await.unwrap().chain[0],
        *old.der(),
        "served until renewed"
    );

    let run = tokio::spawn(m.clone().run());
    wait_until("renewal", &lines, || {
        m.certificate_validity()
            .is_some_and(|(_, not_after)| not_after != old_not_after)
    })
    .await;
    run.abort();

    let (_, new_not_after) = m.certificate_validity().unwrap();
    assert!(new_not_after > now + 80 * DAY);
    let p = probe(relay, HOST, &[]).await.unwrap();
    assert_ne!(p.chain[0], *old.der());
    // autocert renews with the same certificate key (renewal.go dr.key) and the cached account key.
    assert_eq!(cert_public_key(p.chain[0].as_ref()), key.public_key_raw());
    let go_account = pem_blocks(GO_ACCOUNT_KEY);
    assert_eq!(
        fake.state.lock().unwrap().thumbprint,
        Some(jwk_thumbprint(&sec1_public_key(&go_account[0].1)))
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("acme_account+key")).unwrap(),
        GO_ACCOUNT_KEY,
        "account key kept as is"
    );
    // The rewritten file is in Go's format.
    let blocks = pem_blocks(&std::fs::read_to_string(tmp.path().join(HOST)).unwrap());
    assert_eq!(blocks[0].0, "EC PRIVATE KEY");
    assert_eq!(sec1_public_key(&blocks[0].1), key.public_key_raw());
    assert_log_is_clean(&lines, &fake);
}

#[tokio::test]
async fn p3d_acme_leaves_a_fresh_cached_certificate_alone() {
    let fake = fake_ca().await;
    let tmp = tempfile::tempdir().unwrap();
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let mut params = CertificateParams::new(vec![HOST.to_owned()]).unwrap();
    let now = SystemTime::now();
    set_validity(&mut params, now - DAY, now + 89 * DAY);
    let cert = params.signed_by(&key, &fake.issuer).unwrap();
    let cached = format!(
        "{}{}",
        pem("PRIVATE KEY", &key.serialize_der()),
        pem("CERTIFICATE", cert.der())
    );
    std::fs::write(tmp.path().join(HOST), cached).unwrap();

    let (log, lines) = collect_log();
    let m = manager_on(&fake, tmp.path(), log).await;
    let run = tokio::spawn(m.clone().run());
    wait_until("the renewal plan", &lines, || {
        lines
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("renewal after"))
    })
    .await;
    // discipline-allow: test-fixed-sleep a negative check: no request may reach the CA in this window
    tokio::time::sleep(Duration::from_millis(300)).await;
    run.abort();
    assert!(
        fake.state.lock().unwrap().requests.is_empty(),
        "the CA was contacted for a fresh certificate"
    );
}

#[tokio::test]
async fn p3d_acme_reports_why_the_ca_refused_the_challenge() {
    let fake = fake_ca().await;
    fake.state.lock().unwrap().break_validations = 1;
    let tmp = tempfile::tempdir().unwrap();
    let (log, lines) = collect_log();
    let m = manager_on(&fake, tmp.path(), log).await;
    let run = tokio::spawn(m.clone().run());
    wait_until("issuance after a refused challenge", &lines, || {
        m.certificate_validity().is_some()
    })
    .await;
    run.abort();
    let s = fake.state.lock().unwrap();
    assert_eq!(s.validations.len(), 2);
    assert!(s.validations[0].is_err() && s.validations[1].is_ok());
    drop(s);
    let joined = lines.lock().unwrap().join("\n");
    assert!(
        joined.contains("is invalid: API error: fake CA: acmeIdentifier"),
        "{joined}"
    );
    assert_log_is_clean(&lines, &fake);
}
