use async_trait::async_trait;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_rustls::TlsAcceptor;

use super::*;

#[derive(Clone)]
struct FakeVault {
    /// How many uses can still be written down.
    uses_left: Arc<AtomicUsize>,
    binding: Option<SecretBinding>,
    value: Option<&'static str>,
    reads: Arc<AtomicUsize>,
}

impl SecretFetchVault for FakeVault {
    fn find_binding(&self, name: &str) -> Result<Option<SecretBinding>, SecretFetchError> {
        if name == "key" {
            Ok(self.binding.clone())
        } else {
            Ok(None)
        }
    }
    fn read_secret_value(
        &self,
        name: &str,
    ) -> Result<Option<(SecretBinding, SecretPlaintext)>, SecretFetchError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let binding = self.find_binding(name)?;
        Ok(binding.zip(self.value.map(SecretPlaintext::from)))
    }
    fn record_use(&self, _: &SecretBinding, _: &Url) -> Result<(), SecretFetchError> {
        let one_less = |left: usize| left.checked_sub(1);
        let (seen, left) = (Ordering::SeqCst, &self.uses_left);
        let written = left.fetch_update(seen, seen, one_less);
        written
            .map(drop)
            .map_err(|_| SecretFetchError::VaultUnavailable)
    }
}

#[derive(Clone)]
struct FakeResolver {
    addresses: Vec<SocketAddr>,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl HostResolver for FakeResolver {
    async fn resolve(&self, _host: &str, _port: u16) -> Result<Vec<SocketAddr>, SecretFetchError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.addresses.clone())
    }
}

fn request(url: &str) -> SecretFetchRequest {
    SecretFetchRequest {
        secret: "key".into(),
        url: url.into(),
        headers: BTreeMap::from([("authorization".into(), "Bearer {{secret}}".into())]),
        ..Default::default()
    }
}

fn vault(domain: &str, value: &'static str) -> FakeVault {
    FakeVault {
        binding: Some(SecretBinding {
            domain: domain.into(),
            ..Default::default()
        }),
        uses_left: Arc::new(AtomicUsize::new(100)),
        value: Some(value),
        reads: Arc::new(AtomicUsize::new(0)),
    }
}

#[test]
fn public_address_table_rejects_private_and_reserved_ranges() {
    for address in [
        "0.0.0.1:443",
        "10.0.0.1:443",
        "100.64.0.1:443",
        "127.0.0.1:443",
        "169.254.1.1:443",
        "172.16.0.1:443",
        "192.0.0.1:443",
        "192.0.2.1:443",
        "192.88.99.1:443",
        "192.168.1.1:443",
        "198.18.0.1:443",
        "198.51.100.1:443",
        "203.0.113.1:443",
        "224.0.0.1:443",
        "240.0.0.1:443",
        "[::1]:443",
        "[::]:443",
        "[::ffff:192.0.2.1]:443",
        "[64:ff9b::1]:443",
        "[64:ff9b:1::1]:443",
        "[fc00::1]:443",
        "[fe80::1]:443",
        "[ff02::1]:443",
        "[2001::1]:443",
        "[2001:db8::1]:443",
        "[2002::1]:443",
        "[3ff0::1]:443",
    ] {
        assert!(!is_public_address(address.parse().unwrap()), "{address}");
    }
    assert!(is_public_address("8.8.8.8:443".parse().unwrap()));
    assert!(is_public_address(
        "[2001:4860:4860::8888]:443".parse().unwrap()
    ));
}

#[tokio::test]
async fn request_checks_happen_before_secret_read() {
    let reads = Arc::new(AtomicUsize::new(0));
    let v = FakeVault {
        binding: Some(SecretBinding {
            domain: "api.example".into(),
            ..Default::default()
        }),
        uses_left: Arc::new(AtomicUsize::new(100)),
        value: Some("marker-secret"),
        reads: reads.clone(),
    };
    let r = FakeResolver {
        addresses: vec!["8.8.8.8:443".parse().unwrap()],
        calls: Arc::new(AtomicUsize::new(0)),
    };
    let mut bad = request("https://api.example/v1/{{bad}}");
    bad.body = Some("{{bad}}".into());
    let error = fetch_with_policy(&v, &r, bad, |_| true, |client| client)
        .await
        .unwrap_err();
    assert_eq!(error, SecretFetchError::PlaceholderRefused);
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[test]
fn binding_requires_exact_host_and_https_443_or_exact_origin() {
    let port = "https://api.example:8443/v1";
    for (url, domain, hosts, allowed) in [
        ("https://api.example/v1", "api.example", &[][..], true),
        ("https://sub.api.example/v1", "api.example", &[], false),
        (port, "api.example", &[], false),
        (port, "https://api.example:8443", &[], true),
        ("https://api.example/v1", "", &[], false),
        (
            "https://files.example/v1",
            "api.example",
            &["files.example"],
            true,
        ),
        (
            "https://api.example/v1",
            "api.example",
            &["files.example"],
            true,
        ),
        (
            "https://sub.files.example/v1",
            "api.example",
            &["files.example"],
            false,
        ),
        (
            "https://files.example:8443/v1",
            "api.example",
            &["files.example"],
            false,
        ),
        (
            "http://files.example/v1",
            "api.example",
            &["files.example"],
            false,
        ),
        (
            "https://other.github.io/v1",
            "api.example",
            &["me.github.io"],
            false,
        ),
    ] {
        let binding = SecretBinding {
            domain: domain.into(),
            allowed_hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
            ..Default::default()
        };
        let checked = validate_binding(&Url::parse(url).unwrap(), &binding, "GET");
        assert_eq!(
            checked.is_ok(),
            allowed,
            "{url} for {domain:?} and {hosts:?}"
        );
    }
}

#[test]
fn method_and_path_constraints_are_enforced() {
    let binding = SecretBinding {
        domain: "api.example".into(),
        entry_id: String::new(),
        allowed_hosts: Vec::new(),
        methods: Some(vec!["POST".into()]),
        path_prefix: Some("/v1".into()),
    };
    let url = Url::parse("https://api.example/v1/items").unwrap();
    assert!(validate_binding(&url, &binding, "POST").is_ok());
    assert_eq!(
        validate_binding(&url, &binding, "GET"),
        Err(SecretFetchError::MethodNotAllowed)
    );
    assert!(
        validate_binding(
            &Url::parse("https://api.example/v10").unwrap(),
            &binding,
            "POST"
        )
        .is_err()
    );
    assert!(validate_path_prefix("/v1/%2fescape", "/v1").is_err());
}

#[test]
fn header_rules_drop_and_refuse_the_right_names() {
    let ok = BTreeMap::from([
        ("Range".into(), "bytes=0-1".into()),
        ("Authorization".into(), "{{secret}}".into()),
    ]);
    assert_eq!(validate_header_templates(&ok).unwrap().len(), 1);
    for name in [
        "Host",
        "Connection",
        "Content-Length",
        "Proxy-Authorization",
    ] {
        let headers = BTreeMap::from([(name.into(), "{{secret}}".into())]);
        assert_eq!(
            validate_header_templates(&headers),
            Err(SecretFetchError::HeaderRefused)
        );
    }
}

#[test]
fn scrubber_covers_raw_percent_hex_base64_json_html_and_split_points() {
    let secret = b"abcdefgh";
    let scrubber = SecretScrubber::new(secret, Some("user"));
    let forms = [
        "abcdefgh",
        "%61%62%63%64%65%66%67%68",
        "%61b%63d%65f%67h",
        "6162636465666768",
        "6162636465666768",
        "YWJjZGVmZ2g=",
        "YWJjZGVmZ2g=",
        "\\u0061\\u0062\\u0063\\u0064\\u0065\\u0066\\u0067\\u0068",
        "&#97;&#98;&#99;&#100;&#101;&#102;&#103;&#104;",
    ];
    for form in forms {
        assert_eq!(scrubber.scrub_text(form), "[REDACTED]");
    }
    for split in 0..forms[0].len() {
        let mut s = SecretScrubber::new(secret, None);
        let mut out = Vec::new();
        s.push(&forms[0].as_bytes()[..split], &mut out);
        s.push(&forms[0].as_bytes()[split..], &mut out);
        s.finish(&mut out, false);
        assert_eq!(out, b"[REDACTED]");
    }
}

#[test]
fn scrubber_drops_truncated_tail_and_scrubs_half_of_long_secrets() {
    let secret = b"abcdefghijklmnop";
    let s = SecretScrubber::new(secret, None);
    assert_eq!(s.scrub_text("abcdefgh"), "[REDACTED]");
    let mut s = SecretScrubber::new(secret, None);
    let mut out = Vec::new();
    s.push(b"prefix abcdefghijklmnop suffix", &mut out);
    s.finish(&mut out, true);
    assert!(!out.windows(secret.len()).any(|window| window == secret));
    assert!(out.len() < b"prefix abcdefghijklmnop suffix".len());
}

#[test]
fn errors_and_debug_are_value_free() {
    let value = "marker-secret";
    let request = request("https://api.example/v1");
    let text = format!("{request:?} {:?}", SecretFetchError::RequestFailed);
    assert!(!text.contains(value));
    assert_eq!(SecretFetchError::PrivateAddress.code(), "private_address");
    assert_eq!(
        SecretFetchError::PrivateAddress.to_string(),
        "The resolved address is not public."
    );
}

#[tokio::test]
async fn mixed_answers_are_refused_as_one_dns_decision() {
    let v = vault("api.example", "marker-secret");
    let calls = Arc::new(AtomicUsize::new(0));
    let r = FakeResolver {
        addresses: vec![
            "8.8.8.8:443".parse().unwrap(),
            "10.0.0.1:443".parse().unwrap(),
        ],
        calls: calls.clone(),
    };
    let error = fetch_with_policy(
        &v,
        &r,
        request("https://api.example/v1"),
        is_public_address,
        |client| client,
    )
    .await
    .unwrap_err();
    assert_eq!(error, SecretFetchError::PrivateAddress);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

async fn tls_server(
    response: &'static [u8],
) -> (
    SocketAddr,
    reqwest::Certificate,
    tokio::task::JoinHandle<Option<String>>,
) {
    tls_server_for(vec![response]).await
}

/// One connection for each response, in this order.
#[allow(deprecated)]
async fn tls_server_for(
    responses: Vec<&'static [u8]>,
) -> (
    SocketAddr,
    reqwest::Certificate,
    tokio::task::JoinHandle<Option<String>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let key =
        rcgen::generate_simple_self_signed(["api.example", "files.example"].map(str::to_owned))
            .unwrap();
    let root = reqwest::Certificate::from_der(key.cert.der()).unwrap();
    let certs = vec![rustls_pki_types::CertificateDer::from(
        key.cert.der().to_vec(),
    )];
    let private = rustls_pki_types::PrivateKeyDer::Pkcs8(
        rustls_pki_types::PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()),
    );
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(certs, private)
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let seen_sni = Arc::new(Mutex::new(None));
    let task_sni = seen_sni.clone();
    let task = tokio::spawn(async move {
        for response in responses {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = acceptor.accept(socket).await.ok()?;
            *task_sni.lock().await = stream.get_ref().1.server_name().map(str::to_owned);
            let mut request = vec![0u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            assert!(
                request.contains("Bearer marker-secret"),
                "every hop sends the key"
            );
            stream.write_all(response).await.unwrap();
            stream.shutdown().await.unwrap();
        }
        seen_sni.lock().await.clone()
    });
    (address, root, task)
}

fn trust(root: reqwest::Certificate) -> impl Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    move |client| client.add_root_certificate(root.clone())
}

fn local_request(address: SocketAddr, path: &str) -> (FakeVault, FakeResolver, SecretFetchRequest) {
    let origin = format!("https://api.example:{}", address.port());
    let mut request = request(&format!("{origin}{path}"));
    request.headers = BTreeMap::from([(
        String::from("authorization"),
        String::from("Bearer {{secret}}"),
    )]);
    let vault = vault(&origin, "marker-secret");
    let resolver = FakeResolver {
        addresses: vec![address],
        calls: Arc::new(AtomicUsize::new(0)),
    };
    (vault, resolver, request)
}

#[tokio::test]
async fn pinned_address_tls_name_and_response_surfaces_are_scrubbed() {
    let (address, root, server) = tls_server(
        b"HTTP/1.1 200 OK\r\nX-Leak: marker-secret\r\nContent-Length: 13\r\n\r\nmarker-secret",
    )
    .await;
    let (vault, resolver, request) = local_request(address, "/v1");
    let response = fetch_with_policy(&vault, &resolver, request, |_| true, trust(root))
        .await
        .unwrap();
    assert_eq!(response.body, "[REDACTED]");
    assert_eq!(
        response.headers.get("x-leak"),
        Some(&String::from("[REDACTED]"))
    );
    assert_eq!(
        response.final_url,
        format!("https://api.example:{}/v1", address.port())
    );
    assert_eq!(server.await.unwrap(), Some(String::from("api.example")));
}

#[tokio::test]
async fn redirect_gzip_226_and_nul_guards_fail_closed() {
    let (address, root, server) = tls_server(
        b"HTTP/1.1 302 Found\r\nLocation: https://other.example/final\r\nContent-Length: 0\r\n\r\n",
    )
    .await;
    let (vault, resolver, request) = local_request(address, "/redirect");
    assert_eq!(
        fetch_with_policy(&vault, &resolver, request, |_| true, trust(root))
            .await
            .unwrap_err(),
        SecretFetchError::RedirectRefused
    );
    let _ = server.await;

    let (address, root, server) =
        tls_server(b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n").await;
    let (vault, resolver, request) = local_request(address, "/gzip");
    assert_eq!(
        fetch_with_policy(&vault, &resolver, request, |_| true, trust(root))
            .await
            .unwrap_err(),
        SecretFetchError::EncodingRefused
    );
    let _ = server.await;

    let (address, root, server) =
        tls_server(b"HTTP/1.1 226 IM Used\r\nContent-Length: 0\r\n\r\n").await;
    let (vault, resolver, request) = local_request(address, "/diff");
    assert_eq!(
        fetch_with_policy(&vault, &resolver, request, |_| true, trust(root))
            .await
            .unwrap_err(),
        SecretFetchError::UnsupportedResponse
    );
    let _ = server.await;

    let (address, root, server) =
        tls_server(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n\0").await;
    let (vault, resolver, request) = local_request(address, "/nul");
    assert_eq!(
        fetch_with_policy(&vault, &resolver, request, |_| true, trust(root))
            .await
            .unwrap_err(),
        SecretFetchError::InvalidBody
    );
    let _ = server.await;
}

const TO_SELF: &[u8] = b"HTTP/1.1 302 Found\r\nLocation: /next#part\r\nContent-Length: 0\r\n\r\n";
const DONE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\nmarker-secret";

#[tokio::test]
async fn a_redirect_is_followed_only_to_a_place_the_secret_may_go() {
    let to_listed =
        b"HTTP/1.1 307 Moved\r\nLocation: https://files.example/a\r\nContent-Length: 0\r\n\r\n";
    let to_other =
        b"HTTP/1.1 302 Found\r\nLocation: https://other.example/a\r\nContent-Length: 0\r\n\r\n";
    let to_http =
        b"HTTP/1.1 302 Found\r\nLocation: http://files.example/a\r\nContent-Length: 0\r\n\r\n";
    let to_user =
        b"HTTP/1.1 302 Found\r\nLocation: https://u@files.example/a\r\nContent-Length: 0\r\n\r\n";
    let nowhere = b"HTTP/1.1 304 Not Modified\r\nLocation: /next\r\n\r\n";
    // How often a name is looked up, and whether the last hop answers. Everything else is refused.
    for (case, responses, lookups, answered) in [
        ("same site", vec![TO_SELF, DONE], 2, true),
        ("listed host", vec![to_listed, DONE], 2, true),
        (
            "five times",
            [vec![TO_SELF; 5], vec![DONE]].concat(),
            6,
            true,
        ),
        ("six times", vec![TO_SELF; 6], 6, false),
        ("private address", vec![to_listed], 2, false),
        ("other host", vec![to_other], 1, false),
        ("no https", vec![to_http], 1, false),
        ("user name", vec![to_user], 1, false),
        ("not a redirect to follow", vec![nowhere], 1, false),
        ("changes something", vec![TO_SELF], 1, false),
        ("with a body", vec![TO_SELF], 1, false),
        ("no allowed hosts", vec![TO_SELF], 1, false),
    ] {
        let (address, root, server) = tls_server_for(responses).await;
        let (mut vault, resolver, mut request) = local_request(address, "/v1");
        let method = match case {
            "five times" => "HEAD",
            "changes something" => "POST",
            _ => "GET",
        };
        request.method = Some(method.into());
        request.body = (case == "with a body").then(|| "text".into());
        if case != "no allowed hosts" {
            vault.binding.as_mut().unwrap().allowed_hosts = vec!["files.example".into()];
        }
        let calls = resolver.calls.clone();
        let public = |_| case != "private address" || calls.load(Ordering::SeqCst) == 1;
        let result = fetch_with_policy(&vault, &resolver, request, &public, trust(root)).await;
        assert_eq!(calls.load(Ordering::SeqCst), lookups, "{case}");
        let end = if case == "listed host" {
            "https://files.example/a"
        } else {
            "/next"
        };
        match result {
            Ok(response) => {
                assert!(answered && response.status == 200, "{case}");
                assert!(response.final_url.ends_with(end), "{case}");
                assert!(!response.body.contains("marker"), "{case}");
            }
            // Never an error that says nothing was sent.
            Err(error) => assert_eq!(
                (error, answered),
                (SecretFetchError::RedirectRefused, false),
                "{case}"
            ),
        }
        server.abort();
    }
}

#[tokio::test]
async fn a_use_that_cannot_be_written_down_is_not_sent() {
    for (uses, value, sent, left, error) in [
        (0, "marker-secret", 0, 0, SecretFetchError::VaultUnavailable),
        (1, "marker-secret", 1, 0, SecretFetchError::RedirectRefused),
        // Too short to be found in an answer again, so it is neither sent nor written down.
        (1, "7 chars", 0, 1, SecretFetchError::SecretTooShort),
    ] {
        let (address, root, server) = tls_server_for(vec![TO_SELF, DONE]).await;
        let (mut vault, resolver, request) = local_request(address, "/v1");
        vault.binding.as_mut().unwrap().allowed_hosts = vec!["files.example".into()];
        vault.uses_left.store(uses, Ordering::SeqCst);
        vault.value = Some(value);
        let connections = Arc::new(AtomicUsize::new(0));
        let count = connections.clone();
        let trusted = trust(root);
        let client = move |builder| {
            count.fetch_add(1, Ordering::SeqCst);
            trusted(builder)
        };
        let result = fetch_with_policy(&vault, &resolver, request, |_| true, client).await;
        assert_eq!(result.unwrap_err(), error);
        assert_eq!(connections.load(Ordering::SeqCst), sent);
        assert_eq!(vault.uses_left.load(Ordering::SeqCst), left);
        server.abort();
    }
}

/// Another value, or another place, from the second read on.
struct ChangedVault(FakeVault, FakeVault);

impl SecretFetchVault for ChangedVault {
    fn find_binding(&self, name: &str) -> Result<Option<SecretBinding>, SecretFetchError> {
        self.0.find_binding(name)
    }
    fn read_secret_value(
        &self,
        name: &str,
    ) -> Result<Option<(SecretBinding, SecretPlaintext)>, SecretFetchError> {
        let first = self.0.reads.load(Ordering::SeqCst) == 0;
        if first { &self.0 } else { &self.1 }.read_secret_value(name)
    }
    fn record_use(&self, _: &SecretBinding, _: &Url) -> Result<(), SecretFetchError> {
        Ok(())
    }
}

#[tokio::test]
async fn a_secret_changed_between_two_hops_is_not_sent_again() {
    for (value, moved) in [("another-secret", false), ("marker-secret", true)] {
        let (address, root, server) = tls_server_for(vec![TO_SELF, DONE]).await;
        let (mut first, resolver, request) = local_request(address, "/v1");
        first.binding.as_mut().unwrap().allowed_hosts = vec!["files.example".into()];
        let mut second = first.clone();
        second.value = Some(value);
        if moved {
            second.binding.as_mut().unwrap().domain = "new.example".into();
        }
        let vault = ChangedVault(first, second);
        let result = fetch_with_policy(&vault, &resolver, request, |_| true, trust(root)).await;
        // Not host_not_allowed: that says nothing was sent, and the first site has the key.
        assert_eq!(result.unwrap_err(), SecretFetchError::RedirectRefused);
        server.abort();
    }
}

#[tokio::test]
async fn an_untrusted_certificate_ends_the_request_before_it_is_sent() {
    let (address, _root, server) =
        tls_server(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await;
    let (vault, resolver, request) = local_request(address, "/v1");
    assert_eq!(
        fetch_with_policy(&vault, &resolver, request, |_| true, |client| client)
            .await
            .unwrap_err(),
        SecretFetchError::RequestFailed
    );
    assert_eq!(server.await.unwrap(), None);
}

#[test]
fn base64_of_a_longer_text_that_holds_the_secret_is_scrubbed_at_every_alignment() {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
    let secret = b"sk-live-0123456789abcdef";
    let scrubber = SecretScrubber::new(secret, None);
    for before in ["", "a", "ab", "Bearer ", "user:"] {
        for after in ["", "z", "zz", "\"}"] {
            let mut text = before.as_bytes().to_vec();
            text.extend_from_slice(secret);
            text.extend_from_slice(after.as_bytes());
            for encoded in [
                STANDARD.encode(&text),
                STANDARD_NO_PAD.encode(&text),
                URL_SAFE_NO_PAD.encode(&text),
            ] {
                let scrubbed = scrubber.scrub_text(&encoded);
                assert!(scrubbed.contains("[REDACTED]"), "{before:?} {after:?}");
                // At most the characters shared with the neighbouring text are left.
                assert!(
                    scrubbed.len() <= "[REDACTED]".len() + encoded.len() - 28,
                    "{before:?} {after:?}"
                );
            }
        }
    }
}

#[test]
fn escaped_and_mixed_forms_of_a_secret_are_scrubbed() {
    let scrubber = SecretScrubber::new(b"ab/cd+ef\"gh ij&", None);
    for form in [
        r#"ab\/cd+ef\"gh ij&"#,
        "ab%2Fcd%2bef%22gh+ij%26",
        "ab%2fcd%2Bef%22gh%20ij%26",
        "ab&#x2f;cd+ef&quot;gh ij&amp;",
        r"ab/cd\u002Bef\u0022gh ij\u0026",
    ] {
        assert_eq!(scrubber.scrub_text(form), "[REDACTED]", "{form}");
    }
    let halves = SecretScrubber::new(b"abcdefghijklmnop", None);
    assert_eq!(halves.scrub_text("x %61bcdefg%68 y"), "x [REDACTED] y");
    assert_eq!(halves.scrub_text("696A6b6C6d6E6f70"), "[REDACTED]");
    assert_eq!(halves.scrub_text("abcdefg hijklmno"), "abcdefg hijklmno");
}

#[tokio::test]
async fn a_cut_response_keeps_whole_characters_and_an_exact_fit_is_not_cut() {
    let body = "가".repeat(200);
    let response: &'static [u8] = Box::leak(
        format!("HTTP/1.1 200 OK\r\nContent-Length: 600\r\n\r\n{body}")
            .into_bytes()
            .into_boxed_slice(),
    );
    for (max_bytes, truncated) in [(600, false), (599, true), (598, true), (597, true)] {
        let (address, root, server) = tls_server(response).await;
        let (vault, resolver, mut request) = local_request(address, "/v1");
        request.max_bytes = max_bytes;
        let result = fetch_with_policy(&vault, &resolver, request, |_| true, trust(root))
            .await
            .unwrap();
        assert_eq!(result.truncated, truncated, "{max_bytes}");
        assert!(body.starts_with(&result.body), "{max_bytes}");
        assert_eq!(result.body == body, !truncated, "{max_bytes}");
        assert!(!result.body.is_empty(), "{max_bytes}");
        let _ = server.await;
    }
}

#[test]
fn base64_with_escaped_slashes_is_scrubbed() {
    // "ab:12?45678" holds a slash in Base64, and JSON may write it as \/ or \u002f.
    let scrubber = SecretScrubber::new(b"12?45678", Some("ab"));
    let plain = "YWI6MTI/NDU2Nzg=";
    for form in [
        plain.to_owned(),
        plain.replace('/', r"\/"),
        plain.replace('/', r"\u002f"),
        plain.replace('/', "%2F").replace('=', "%3D"),
    ] {
        assert_eq!(scrubber.scrub_text(&form), "[REDACTED]", "{form}");
        for split in 0..form.len() {
            let mut split_scrubber = SecretScrubber::new(b"12?45678", Some("ab"));
            let mut out = Vec::new();
            split_scrubber.push(&form.as_bytes()[..split], &mut out);
            split_scrubber.push(&form.as_bytes()[split..], &mut out);
            split_scrubber.finish(&mut out, false);
            assert_eq!(out, b"[REDACTED]", "{form} at {split}");
        }
    }
}

#[test]
fn a_mixed_case_secret_in_a_header_name_is_scrubbed() {
    let scrubber = SecretScrubber::new(b"MarkerSecretXyZ1", None);
    let name = "x-markersecretxyz1";
    assert_eq!(scrubber.scrub_text(name), name);
    assert_eq!(scrubber.for_header_names().scrub_text(name), "x-[REDACTED]");
}

/// The list names one site and the value was saved for another: replaced between the two reads, or an edited list.
struct ReplacedVault;

impl SecretFetchVault for ReplacedVault {
    fn find_binding(&self, name: &str) -> Result<Option<SecretBinding>, SecretFetchError> {
        vault("api.example", "").find_binding(name)
    }
    fn read_secret_value(
        &self,
        name: &str,
    ) -> Result<Option<(SecretBinding, SecretPlaintext)>, SecretFetchError> {
        vault("new.example", "value-for-the-new-site").read_secret_value(name)
    }
    fn record_use(&self, _: &SecretBinding, _: &Url) -> Result<(), SecretFetchError> {
        Ok(())
    }
}

#[tokio::test]
async fn a_value_saved_for_another_site_is_not_sent_to_the_listed_one() {
    let resolver = FakeResolver {
        addresses: vec!["127.0.0.1:1".parse().unwrap()],
        calls: Arc::new(AtomicUsize::new(0)),
    };
    let request = request("https://api.example/v1");
    let refused = fetch_with_policy(
        &ReplacedVault,
        &resolver,
        request,
        |_| true,
        |client| client,
    )
    .await;
    assert_eq!(refused.unwrap_err(), SecretFetchError::HostNotAllowed);
}

#[tokio::test]
async fn a_long_username_is_refused_before_the_vault_is_read() {
    let mut request = request("https://api.example/v1");
    request.username = Some("A".repeat(257));
    let vault = vault("api.example", "marker-secret");
    assert_eq!(
        fetch_secret(&vault, request).await.unwrap_err(),
        SecretFetchError::HeaderRefused
    );
}

#[test]
fn a_path_prefix_may_end_in_a_slash_and_the_root_allows_every_path() {
    for (path, prefix, allowed) in [
        ("/v1/items", "/", true),
        ("/", "/", true),
        ("/v1/items", "/v1/", true),
        ("/v1/", "/v1/", true),
        ("/v10/items", "/v1/", false),
        ("/v10", "/v1", false),
    ] {
        assert_eq!(
            validate_path_prefix(path, prefix).is_ok(),
            allowed,
            "{path} {prefix}"
        );
    }
}

#[tokio::test]
async fn a_repeated_response_header_keeps_every_value() {
    let (address, root, server) = tls_server(
        b"HTTP/1.1 200 OK\r\nLink: <a>\r\nLink: <marker-secret>\r\nContent-Length: 0\r\n\r\n",
    )
    .await;
    let (vault, resolver, request) = local_request(address, "/v1");
    let response = fetch_with_policy(&vault, &resolver, request, |_| true, trust(root))
        .await
        .unwrap();
    assert_eq!(
        response.headers.get("link").map(String::as_str),
        Some("<a>, <[REDACTED]>")
    );
    let _ = server.await;
}
