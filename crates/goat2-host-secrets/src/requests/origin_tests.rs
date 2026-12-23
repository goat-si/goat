use super::normalize_secret_origin;

#[test]
fn origins_require_https_except_loopback() {
    for (input, expected) in [
        ("HTTPS://Example.COM:443/a", Some("https://example.com")),
        ("https://example.com:8443", Some("https://example.com:8443")),
        ("HTTP://LOCALHOST:80", Some("http://localhost")),
        ("http://localhost:8080", Some("http://localhost:8080")),
        ("http://127.0.0.1", Some("http://127.0.0.1")),
        ("http://[::1]:1234", Some("http://[::1]:1234")),
        ("http://example.com", None),
        ("http://localhost.evil.com", None),
        ("http://127.0.0.1.nip.io", None),
        ("http://0.0.0.0", None),
        ("http://192.168.0.1", None),
        ("http://localhost@evil.com", None),
    ] {
        assert_eq!(
            normalize_secret_origin(input).as_deref(),
            expected,
            "{input}"
        );
    }
}
