//! Helpers shared by the `p3d_acme*` integration tests (included with #[path]): the Go-written cache
//! fixture, a fixed clock, a log collector, loopback TLS probes and a small DER walker that is independent of the
//! crate's own parser, so the tests do not check the implementation with itself.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use goat2_pen_relay::serve::LogSink;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const HOST: &str = "relay.example.test";

/// A cache file written by Go: P-256 key, x509.MarshalECPrivateKey and pem.Encode exactly as autocert's cachePut
/// and encodeECDSAKey do (golang.org/x/crypto v0.58.0 acme/autocert/autocert.go:517-558), generated with go1.22
/// for this test. The leaf names relay.example.test and is valid from 2026-09-01 to 2026-11-30 (90 days), signed by
/// "Pen Fixture CA" (the second block). Throw-away keys, used nowhere else.
pub const GO_CACHE_FILE: &str = "-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIDz82FLX7ZJZKewzeRhVex7wU6qTsAVUnR8rZp1KRRoYoAoGCCqGSM49\nAwEHoUQDQgAEQ48NdOb//WKtQPb9W5c4fuB1CrSt2GZrvIGGGUeuzlzXFn36aSQo\n4yyXtA5xuNF5umgbfMv/YKwCGViVpVEoYA==\n-----END EC PRIVATE KEY-----\n-----BEGIN CERTIFICATE-----\nMIIBozCCAUigAwIBAgIBCDAKBggqhkjOPQQDAjAvMRQwEgYDVQQKEwtQZW4gRml4\ndHVyZTEXMBUGA1UEAxMOUGVuIEZpeHR1cmUgQ0EwHhcNMjYwOTAxMDAwMDAwWhcN\nMjYxMTMwMDAwMDAwWjAdMRswGQYDVQQDExJyZWxheS5leGFtcGxlLnRlc3QwWTAT\nBgcqhkjOPQIBBggqhkjOPQMBBwNCAARDjw105v/9Yq1A9v1blzh+4HUKtK3YZmu8\ngYYZR67OXNcWffppJCjjLJe0DnG40Xm6aBt8y/9grAIZWJWlUShgo2cwZTAOBgNV\nHQ8BAf8EBAMCB4AwEwYDVR0lBAwwCgYIKwYBBQUHAwEwHwYDVR0jBBgwFoAU64Tw\nnv7s7d4fsNZnigjpiE4WDBswHQYDVR0RBBYwFIIScmVsYXkuZXhhbXBsZS50ZXN0\nMAoGCCqGSM49BAMCA0kAMEYCIQCCUkNxQl+Rd4L369y8bxVGiJqdLnATgNpNYlI0\nbTVcXgIhAMzb/KXe5oEdSSjEDjX5lGK09mldk9B1yKKTj423DzLT\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nMIIBkDCCATWgAwIBAgIBBzAKBggqhkjOPQQDAjAvMRQwEgYDVQQKEwtQZW4gRml4\ndHVyZTEXMBUGA1UEAxMOUGVuIEZpeHR1cmUgQ0EwHhcNMjYwMTAxMDAwMDAwWhcN\nMzAwMTAxMDAwMDAwWjAvMRQwEgYDVQQKEwtQZW4gRml4dHVyZTEXMBUGA1UEAxMO\nUGVuIEZpeHR1cmUgQ0EwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAARjFTO4pKsz\nKQ6i4Pu62I+6c5ONU2pDaFgEhF+RGVkmT3wS9v3EIR5z5V1AAR45vMRc+FQpSzZi\nqdUz6T+Kx27zo0IwQDAOBgNVHQ8BAf8EBAMCAoQwDwYDVR0TAQH/BAUwAwEB/zAd\nBgNVHQ4EFgQU64Twnv7s7d4fsNZnigjpiE4WDBswCgYIKoZIzj0EAwIDSQAwRgIh\nANY0wg3kUb+WW7nUqlEWxdPsH1Sy9cfYM/xJWMqD5r2PAiEApP/EpBrAhsvruqEl\n7sNthv3RJ2s6WL5dnrzbZd+WJoQ=\n-----END CERTIFICATE-----\n";

/// An account key as autocert's accountKey writes it (autocert.go:933-974): P-256, SEC1 "EC PRIVATE KEY".
pub const GO_ACCOUNT_KEY: &str = "-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIJDr2gJTkdCXBgHzTxiRJrpPE0f85yO0kpkkSEeuqaDioAoGCCqGSM49\nAwEHoUQDQgAEGHulh2EvxPM3niWDsapDUU2thJtcM4O5f5bJUJ/DOrLizok/eAK/\n3KTAyNm/7+LKfkmRRhkjzzsRY2o6n7OwHA==\n-----END EC PRIVATE KEY-----\n";

/// A wall clock the test sets.
#[derive(Debug)]
pub struct FixedClock(pub Mutex<SystemTime>);

impl FixedClock {
    pub fn at(t: SystemTime) -> Arc<Self> {
        Arc::new(Self(Mutex::new(t)))
    }
}

impl goat2_pen_relay::Clock for FixedClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

/// Midnight UTC of the given day.
pub fn utc(year: i32, month: u32, day: u32) -> SystemTime {
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day).unwrap();
    SystemTime::from(date.and_hms_opt(0, 0, 0).unwrap().and_utc())
}

/// A log sink that keeps every line.
pub fn collect_log() -> (LogSink, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink_lines = lines.clone();
    let sink: LogSink =
        Arc::new(move |line: &str| sink_lines.lock().unwrap().push(line.to_owned()));
    (sink, lines)
}

/// The PEM blocks of a text: (label, DER).
pub fn pem_blocks(text: &str) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut label: Option<String> = None;
    let mut b64 = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("-----BEGIN ") {
            label = Some(rest.trim_end_matches("-----").to_owned());
            b64.clear();
        } else if line.starts_with("-----END ") {
            let der = base64::engine::general_purpose::STANDARD
                .decode(&b64)
                .unwrap();
            out.push((label.take().unwrap(), der));
        } else if label.is_some() {
            b64.push_str(line.trim());
        }
    }
    out
}

/// Accepts any server certificate (the probes check which certificate the resolver chose, not whether it chains to
/// a root) but still verifies the handshake signature against the certificate's P-256 key with ring, so a probe
/// proves the server holds the key. webpki is not used: like a CA's validator, the probe must accept the critical
/// acmeIdentifier extension of a TLS-ALPN-01 certificate, which webpki refuses.
#[derive(Debug)]
pub struct AnyCert;

impl AnyCert {
    pub fn new() -> Arc<Self> {
        Arc::new(Self)
    }

    fn verify(
        cert: &CertificateDer<'_>,
        message: &[u8],
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        if dss.scheme != SignatureScheme::ECDSA_NISTP256_SHA256 {
            return Err(rustls::Error::General(format!(
                "unexpected scheme {:?}",
                dss.scheme
            )));
        }
        let key = ring::signature::UnparsedPublicKey::new(
            &ring::signature::ECDSA_P256_SHA256_ASN1,
            cert_public_key(cert.as_ref()),
        );
        key.verify(message, dss.signature())
            .map(|()| HandshakeSignatureValid::assertion())
            .map_err(|_| rustls::Error::General("bad handshake signature".into()))
    }
}

impl ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Self::verify(cert, message, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Self::verify(cert, message, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

/// What a finished handshake showed.
#[derive(Debug)]
pub struct Probe {
    pub alpn: Option<Vec<u8>>,
    pub chain: Vec<CertificateDer<'static>>,
    pub version: Option<rustls::ProtocolVersion>,
}

/// A client config for the probes: any certificate, the given ALPN list and protocol versions.
pub fn probe_config(
    alpn: &[&[u8]],
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Arc<rustls::ClientConfig> {
    let mut config =
        rustls::ClientConfig::builder_with_provider(goat2_pen_relay::serve::tls::provider())
            .with_protocol_versions(versions)
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(AnyCert::new())
            .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Arc::new(config)
}

/// One TLS handshake against addr naming server_name (an IP address sends no SNI).
pub async fn probe_with(
    addr: SocketAddr,
    server_name: &str,
    config: Arc<rustls::ClientConfig>,
) -> Result<Probe, String> {
    let name = ServerName::try_from(server_name.to_owned()).map_err(|e| e.to_string())?;
    let tcp = TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
    let connector = tokio_rustls::TlsConnector::from(config);
    let mut tls = tokio::time::timeout(Duration::from_secs(10), connector.connect(name, tcp))
        .await
        .map_err(|_| "handshake timed out".to_owned())?
        .map_err(|e| e.to_string())?;
    let (_, conn) = tls.get_ref();
    let probe = Probe {
        alpn: conn.alpn_protocol().map(|p| p.to_vec()),
        chain: conn
            .peer_certificates()
            .map(|c| c.to_vec())
            .unwrap_or_default(),
        version: conn.protocol_version(),
    };
    let _ = tls.shutdown().await;
    Ok(probe)
}

/// One TLS 1.2-or-1.3 handshake offering alpn.
pub async fn probe(addr: SocketAddr, server_name: &str, alpn: &[&[u8]]) -> Result<Probe, String> {
    probe_with(
        addr,
        server_name,
        probe_config(alpn, rustls::DEFAULT_VERSIONS),
    )
    .await
}

/// A loopback TLS listener on config: each connection finishes its handshake, then waits for the client to close.
pub async fn serve_tls(config: Arc<rustls::ServerConfig>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(tcp).await {
                    let mut buf = [0u8; 64];
                    let _ = tls.read(&mut buf).await;
                }
            });
        }
    });
    addr
}

// A small DER walker for the checks (single-byte tags, definite lengths).

/// (tag, value, rest) of the first TLV in input.
pub fn tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (first as usize, rest)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n]
            .iter()
            .fold(0usize, |acc, b| (acc << 8) | *b as usize);
        (len, &rest[n..])
    };
    if rest.len() < len {
        return None;
    }
    Some((tag, &rest[..len], &rest[len..]))
}

/// The TLVs inside a constructed value.
pub fn items(mut value: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    while let Some((tag, v, rest)) = tlv(value) {
        out.push((tag, v));
        value = rest;
    }
    out
}

fn tbs(cert: &[u8]) -> Vec<(u8, &[u8])> {
    let (_, body, _) = tlv(cert).unwrap();
    let parts = items(body);
    items(parts[0].1)
}

/// A certificate's extensions: (OID content bytes, critical, extnValue content).
pub fn cert_extensions(cert: &[u8]) -> Vec<(Vec<u8>, bool, Vec<u8>)> {
    let mut out = Vec::new();
    for (tag, value) in tbs(cert) {
        if tag != 0xa3 {
            continue;
        }
        let (_, exts, _) = tlv(value).unwrap();
        for (_, ext) in items(exts) {
            let parts = items(ext);
            let (critical, value) = if parts.len() == 3 {
                (parts[1].1 == [0xff], parts[2].1)
            } else {
                (false, parts[1].1)
            };
            out.push((parts[0].1.to_vec(), critical, value.to_vec()));
        }
    }
    out
}

/// OID 1.3.6.1.5.5.7.1.31, id-pe-acmeIdentifier (RFC 8737 section 6.1).
pub const OID_ACME_IDENTIFIER: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x01, 0x1f];
/// OID 2.5.29.17, subjectAltName.
pub const OID_SAN: &[u8] = &[0x55, 0x1d, 0x11];

/// The dNSName entries of a certificate's subjectAltName.
pub fn cert_dns_names(cert: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    for (oid, _, value) in cert_extensions(cert) {
        if oid == OID_SAN {
            let (_, general_names, _) = tlv(&value).unwrap();
            for (tag, name) in items(general_names) {
                if tag == 0x82 {
                    names.push(String::from_utf8(name.to_vec()).unwrap());
                }
            }
        }
    }
    names
}

/// The raw public key (uncompressed EC point) of a certificate.
pub fn cert_public_key(cert: &[u8]) -> Vec<u8> {
    let fields = tbs(cert);
    let at = if fields[0].0 == 0xa0 { 6 } else { 5 };
    let spki = items(fields[at].1);
    spki[1].1[1..].to_vec()
}

/// The raw public key of a PKCS#10 request.
pub fn csr_public_key(csr: &[u8]) -> Vec<u8> {
    let (_, body, _) = tlv(csr).unwrap();
    let info = items(items(body)[0].1);
    let spki = items(info[2].1);
    spki[1].1[1..].to_vec()
}

/// The raw public key of a SEC1 ECPrivateKey (its [1] publicKey).
pub fn sec1_public_key(sec1: &[u8]) -> Vec<u8> {
    let (_, body, _) = tlv(sec1).unwrap();
    let field = items(body)
        .into_iter()
        .find(|(tag, _)| *tag == 0xa1)
        .unwrap()
        .1;
    let (_, bits, _) = tlv(field).unwrap();
    bits[1..].to_vec()
}

/// RFC 7638 thumbprint of a P-256 key given as an uncompressed point, base64url without padding.
pub fn jwk_thumbprint(point: &[u8]) -> String {
    use sha2::Digest as _;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let json = format!(
        r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#,
        b64.encode(&point[1..33]),
        b64.encode(&point[33..65])
    );
    b64.encode(sha2::Sha256::digest(json.as_bytes()))
}

/// File mode bits (unix).
#[cfg(unix)]
pub fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}
