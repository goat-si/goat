//! P3-D --autocert, the parts that need no CA: prepare_cache (relaycmd.go:409-427, ported from
//! relaycmd_test.go TestAutocertCacheIsAPrivateDirectory), the autocert DirCache layout read from a Go-written file,
//! and which certificate the resolver serves for a ClientHello, through real loopback TLS handshakes
//! (autocert.go:250-325 GetCertificate, HostWhitelist; relaycmd_test.go TestAutocertIssuesForItsOneHostOnly).

#[path = "p3d_acme_support.rs"]
mod support;

use std::sync::Arc;

use goat2_pen_relay::serve::acme::{
    ACME_TLS_ALPN, AutocertManager, AutocertOptions, prepare_cache,
};
use support::*;

fn options_at(now: std::time::SystemTime) -> AutocertOptions {
    AutocertOptions {
        clock: FixedClock::at(now),
        ..AutocertOptions::default()
    }
}

fn write_cache_file(dir: &std::path::Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

#[cfg(unix)]
#[test]
fn p3d_prepare_cache_restricts_a_loose_directory() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::tempdir().unwrap();
    let loose = tmp.path().join("acme");
    std::fs::create_dir(&loose).unwrap();
    std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
    prepare_cache(&loose).unwrap();
    assert_eq!(mode(&loose), 0o700, "cache is not private to its owner");
}

#[cfg(unix)]
#[test]
fn p3d_prepare_cache_creates_a_private_directory_with_its_parents() {
    let tmp = tempfile::tempdir().unwrap();
    let fresh = tmp.path().join("new").join("acme");
    prepare_cache(&fresh).unwrap();
    assert!(fresh.is_dir());
    assert_eq!(mode(&fresh), 0o700, "new cache is not private to its owner");
    // os.MkdirAll(dir, 0o700) gives the parents it creates the same mode.
    assert_eq!(mode(&tmp.path().join("new")), 0o700);
    // A private directory is left as it is.
    prepare_cache(&fresh).unwrap();
    assert_eq!(mode(&fresh), 0o700);
}

#[test]
fn p3d_prepare_cache_refuses_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("file");
    std::fs::write(&file, b"").unwrap();
    let err = prepare_cache(&file).expect_err("a file was accepted as the cache directory");
    // os.MkdirAll on an existing file fails first, with a *PathError (Go's text).
    assert_eq!(
        err.to_string(),
        format!("mkdir {}: not a directory", file.display())
    );
}

#[cfg(windows)]
#[test]
fn p3d_prepare_cache_refuses_on_windows() {
    let tmp = tempfile::tempdir().unwrap();
    let err = prepare_cache(&tmp.path().join("acme")).expect_err("Windows ACLs are not checked");
    assert!(err.to_string().contains("cannot be made private"), "{err}");
}

#[test]
fn p3d_acme_refuses_hosts_that_are_not_dns_names() {
    let tmp = tempfile::tempdir().unwrap();
    for bad in [
        "1.2.3.4",
        "localhost",
        "a.example:443",
        "a.example/x",
        "",
        "[::1]",
    ] {
        let err = AutocertManager::new(bad, tmp.path(), None).expect_err(bad);
        assert_eq!(
            err.to_string(),
            format!("--autocert wants a DNS name such as 203-0-113-7.sslip.io, not {bad:?}")
        );
    }
    // HostWhitelist converts with idna.Lookup.ToASCII, which lowercases.
    let m = AutocertManager::new("Relay.Example.TEST", tmp.path(), None).unwrap();
    assert_eq!(m.host(), HOST);
}

#[tokio::test]
async fn p3d_acme_loads_a_go_written_cache_file_and_serves_it() {
    let tmp = tempfile::tempdir().unwrap();
    write_cache_file(tmp.path(), HOST, GO_CACHE_FILE);
    let (log, lines) = collect_log();
    let m =
        AutocertManager::with_options(HOST, tmp.path(), Some(log), options_at(utc(2026, 10, 1)))
            .unwrap();
    assert_eq!(
        m.certificate_validity(),
        Some((utc(2026, 9, 1), utc(2026, 11, 30)))
    );
    let addr = serve_tls(m.server_config()).await;

    let fixture = pem_blocks(GO_CACHE_FILE);
    for alpn in [
        &[][..],
        &[b"http/1.1".as_slice()][..],
        &[b"h2".as_slice(), b"http/1.1".as_slice()][..],
    ] {
        let p = probe(addr, HOST, alpn).await.unwrap();
        let chain: Vec<&[u8]> = p.chain.iter().map(|c| c.as_ref()).collect();
        assert_eq!(
            chain,
            vec![fixture[1].1.as_slice(), fixture[2].1.as_slice()],
            "the cached chain, in order"
        );
    }
    let joined = lines.lock().unwrap().join("\n");
    assert!(joined.contains("using the cached certificate"), "{joined}");
    assert!(!joined.contains("PRIVATE"), "{joined}");
}

#[tokio::test]
async fn p3d_acme_serves_only_its_one_host() {
    let tmp = tempfile::tempdir().unwrap();
    write_cache_file(tmp.path(), HOST, GO_CACHE_FILE);
    let m = AutocertManager::with_options(HOST, tmp.path(), None, options_at(utc(2026, 10, 1)))
        .unwrap();
    let addr = serve_tls(m.server_config()).await;

    assert!(probe(addr, HOST, &[]).await.is_ok());
    // Server names are compared case-insensitively (idna.Lookup.ToASCII lowercases).
    assert!(probe(addr, "RELAY.example.TEST", &[]).await.is_ok());
    // HostWhitelist: any other name is refused, and so is a ClientHello without SNI ("missing server name").
    assert!(
        probe(addr, "attacker.example", &[]).await.is_err(),
        "another host got a certificate"
    );
    assert!(probe(addr, "sub.relay.example.test", &[]).await.is_err());
    assert!(
        probe(addr, "127.0.0.1", &[]).await.is_err(),
        "a ClientHello without SNI got a certificate"
    );
    // acme-tls/1 alone asks for the challenge certificate; with no order running there is none.
    assert!(probe(addr, HOST, &[ACME_TLS_ALPN]).await.is_err());
    // Offering acme-tls/1 among others is a normal client (wantsTokenCert wants exactly one protocol).
    let p = probe(addr, HOST, &[b"http/1.1", ACME_TLS_ALPN])
        .await
        .unwrap();
    assert_eq!(p.alpn.as_deref(), Some(&b"http/1.1"[..]));
}

#[tokio::test]
async fn p3d_acme_ignores_an_expired_or_foreign_cached_certificate() {
    let tmp = tempfile::tempdir().unwrap();
    write_cache_file(tmp.path(), HOST, GO_CACHE_FILE);
    // After notAfter: autocert's validCert says "expired certificate" and cacheGet turns it into a cache miss.
    let (log, lines) = collect_log();
    let m =
        AutocertManager::with_options(HOST, tmp.path(), Some(log), options_at(utc(2026, 12, 18)))
            .unwrap();
    assert_eq!(m.certificate_validity(), None);
    let joined = lines.lock().unwrap().join("\n");
    assert!(joined.contains("expired certificate"), "{joined}");
    let addr = serve_tls(m.server_config()).await;
    assert!(
        probe(addr, HOST, &[]).await.is_err(),
        "no certificate, no handshake"
    );

    // Before notBefore.
    let m =
        AutocertManager::with_options(HOST, tmp.path(), None, options_at(utc(2026, 8, 1))).unwrap();
    assert_eq!(m.certificate_validity(), None);

    // The same file under another host's name: VerifyHostname fails.
    let other = "other.example.test";
    write_cache_file(tmp.path(), other, GO_CACHE_FILE);
    let m = AutocertManager::with_options(other, tmp.path(), None, options_at(utc(2026, 10, 1)))
        .unwrap();
    assert_eq!(m.certificate_validity(), None);
}

#[tokio::test]
async fn p3d_acme_ignores_a_cached_file_whose_key_does_not_match() {
    let tmp = tempfile::tempdir().unwrap();
    // The account key in front of the fixture chain: a valid P-256 key, but not the leaf's.
    let account = GO_ACCOUNT_KEY;
    let chain_start = GO_CACHE_FILE.find("-----BEGIN CERTIFICATE-----").unwrap();
    write_cache_file(
        tmp.path(),
        HOST,
        &format!("{account}{}", &GO_CACHE_FILE[chain_start..]),
    );
    let (log, lines) = collect_log();
    let m =
        AutocertManager::with_options(HOST, tmp.path(), Some(log), options_at(utc(2026, 10, 1)))
            .unwrap();
    assert_eq!(m.certificate_validity(), None);
    let joined = lines.lock().unwrap().join("\n");
    assert!(
        joined.contains("private key does not match public key"),
        "{joined}"
    );

    // Leftover text after the chain is corrupt (autocert.go:500-503).
    write_cache_file(tmp.path(), HOST, &format!("{GO_CACHE_FILE}garbage\n"));
    let m = AutocertManager::with_options(HOST, tmp.path(), None, options_at(utc(2026, 10, 1)))
        .unwrap();
    assert_eq!(m.certificate_validity(), None);

    // No key block at all.
    write_cache_file(tmp.path(), HOST, &GO_CACHE_FILE[chain_start..]);
    let m = AutocertManager::with_options(HOST, tmp.path(), None, options_at(utc(2026, 10, 1)))
        .unwrap();
    assert_eq!(m.certificate_validity(), None);
}

#[cfg(unix)]
#[test]
fn p3d_acme_fails_at_start_when_the_cache_file_cannot_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    // A directory where the certificate file should be: reading it fails with an error other than "not found".
    std::fs::create_dir(tmp.path().join(HOST)).unwrap();
    let err =
        AutocertManager::new(HOST, tmp.path(), None).expect_err("an unreadable cache was ignored");
    assert!(err.to_string().contains(HOST), "{err}");
}

#[tokio::test]
async fn p3d_acme_server_config_is_tls12_plus_with_autocert_alpn() {
    let tmp = tempfile::tempdir().unwrap();
    write_cache_file(tmp.path(), HOST, GO_CACHE_FILE);
    let m = AutocertManager::with_options(HOST, tmp.path(), None, options_at(utc(2026, 10, 1)))
        .unwrap();
    let config = m.server_config();
    assert_eq!(
        config.alpn_protocols,
        vec![b"http/1.1".to_vec(), b"acme-tls/1".to_vec()]
    );
    assert!(
        Arc::ptr_eq(&config, &m.server_config()),
        "one config for the listener's life"
    );
    let addr = serve_tls(config).await;
    let p = probe_with(addr, HOST, probe_config(&[], &[&rustls::version::TLS12]))
        .await
        .unwrap();
    assert_eq!(p.version, Some(rustls::ProtocolVersion::TLSv1_2));
    let p = probe_with(addr, HOST, probe_config(&[], &[&rustls::version::TLS13]))
        .await
        .unwrap();
    assert_eq!(p.version, Some(rustls::ProtocolVersion::TLSv1_3));
}

#[test]
fn p3d_acme_defaults_are_lets_encrypt_production() {
    let o = AutocertOptions::default();
    // autocert.DefaultACMEDirectory (autocert.go:39).
    assert_eq!(
        o.directory_url,
        "https://acme-v02.api.letsencrypt.org/directory"
    );
    assert!(!o.roots.is_empty(), "webpki roots");
    assert_eq!(
        o.timings.first_retry,
        std::time::Duration::from_secs(60),
        "createCertRetryAfter"
    );
    assert_eq!(
        o.timings.renew_retry,
        std::time::Duration::from_secs(30 * 60),
        "renewal.go:78"
    );
    assert_eq!(
        o.timings.issue_timeout,
        std::time::Duration::from_secs(10 * 60),
        "renewal.go:72"
    );
}
