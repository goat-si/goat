//! TLS for the public listener from `--cert`/`--key` (`relaycmd.go:563-572`: `tls.LoadX509KeyPair`, TLS 1.2 and
//! up), and the server config both TLS modes share. `--autocert` builds its config in [`super::acme`].
//!
//! Go's `http.Server` also offers HTTP/2 over TLS; this listener offers HTTP/1.1 only (every relay route is
//! HTTP/1.1, and WebSocket upgrades need it), so ALPN names `http/1.1` alone.

use std::path::Path;
use std::sync::Arc;

use rustls::ServerConfig;
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};

use super::files::go_path_error;
use crate::Error;

/// The ALPN protocol the listener speaks.
pub const ALPN_HTTP1: &[u8] = b"http/1.1";

/// The crypto provider of every relay TLS config (ring, as `goat2-pen-net`).
#[allow(deprecated)] // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
pub fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// `tls.LoadX509KeyPair`: a PEM certificate chain and its PEM private key (PKCS#8, SEC1 or PKCS#1), checked to
/// belong together. Errors read as Go's.
pub fn load_key_pair(cert_file: &Path, key_file: &Path) -> Result<Arc<CertifiedKey>, Error> {
    let cert_pem = std::fs::read(cert_file)
        .map_err(|e| Error::Config(go_path_error("open", cert_file, &e)))?;
    let key_pem =
        std::fs::read(key_file).map_err(|e| Error::Config(go_path_error("open", key_file, &e)))?;
    certified_key(&cert_pem, &key_pem)
}

/// [`load_key_pair`] over the files' bytes.
pub fn certified_key(cert_pem: &[u8], key_pem: &[u8]) -> Result<Arc<CertifiedKey>, Error> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
        .filter_map(Result::ok)
        .collect();
    if certs.is_empty() {
        return Err(Error::Config(
            "tls: failed to find any PEM data in certificate input".to_owned(),
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem).map_err(|e| {
        Error::Config(match e {
            rustls_pki_types::pem::Error::NoItemsFound => {
                "tls: failed to find any PEM data in key input".to_owned()
            }
            _ => "tls: failed to parse private key".to_owned(),
        })
    })?;
    let signer = provider()
        .key_provider
        .load_private_key(key)
        .map_err(|_| Error::Config("tls: failed to parse private key".to_owned()))?;
    let ck = CertifiedKey::new(certs, signer);
    ck.keys_match()
        .map_err(|_| Error::Config("tls: private key does not match public key".to_owned()))?;
    Ok(Arc::new(ck))
}

/// Serves one certificate to every client, whatever name it asks for (Go's `tls.Config{Certificates: [cert]}`).
#[derive(Debug)]
struct OneCert(Arc<CertifiedKey>);

impl ResolvesServerCert for OneCert {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

/// A TLS 1.2-and-up server config that picks its certificate with `resolver` and offers `alpn`.
pub fn server_config(
    resolver: Arc<dyn ResolvesServerCert>,
    alpn: &[&[u8]],
) -> Result<Arc<ServerConfig>, Error> {
    let mut cfg = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| Error::Config(format!("tls: {e}")))?
        .with_no_client_auth()
        .with_cert_resolver(resolver);
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(Arc::new(cfg))
}

/// The public listener's config for `--cert`/`--key`.
pub fn static_server_config(cert_file: &Path, key_file: &Path) -> Result<Arc<ServerConfig>, Error> {
    let ck = load_key_pair(cert_file, key_file)?;
    server_config(Arc::new(OneCert(ck)), &[ALPN_HTTP1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn self_signed(names: &[&str]) -> (String, String) {
        let ck = rcgen::generate_simple_self_signed(
            names.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        )
        .unwrap();
        (ck.cert.pem(), ck.signing_key.serialize_pem())
    }

    #[test]
    fn p3d_a_matching_pair_loads_and_go_errors_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = self_signed(&["127.0.0.1"]);
        let (_, other_key) = self_signed(&["127.0.0.1"]);
        let c = dir.path().join("cert.pem");
        let k = dir.path().join("key.pem");
        let k2 = dir.path().join("other.pem");
        std::fs::write(&c, &cert).unwrap();
        std::fs::write(&k, &key).unwrap();
        std::fs::write(&k2, &other_key).unwrap();
        assert!(static_server_config(&c, &k).is_ok());
        let err = |a: &Path, b: &Path| static_server_config(a, b).unwrap_err().to_string();
        assert_eq!(err(&c, &k2), "tls: private key does not match public key");
        assert_eq!(
            err(&k, &k),
            "tls: failed to find any PEM data in certificate input"
        );
        assert_eq!(err(&c, &c), "tls: failed to find any PEM data in key input");
        let missing = dir.path().join("missing.pem");
        assert!(err(&missing, &k).starts_with(&format!("open {}: ", missing.display())));
        let junk = dir.path().join("junk.pem");
        std::fs::write(
            &junk,
            "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        assert_eq!(err(&c, &junk), "tls: failed to parse private key");
    }

    #[test]
    fn p3d_a_sec1_ec_key_as_go_writes_it_loads() {
        // Go's selfSigned test helper writes "EC PRIVATE KEY" (SEC1); rcgen writes PKCS#8. Convert by re-encoding
        // through ring is not possible, so use a fixed SEC1 P-256 key and a certificate made from it.
        let key_pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let params = rcgen::CertificateParams::new(vec!["relay.test".to_owned()]).unwrap();
        let cert = params.self_signed(&key_pair).unwrap();
        let pkcs8 = key_pair.serialize_der();
        let sec1 = sec1_from_pkcs8_p256(&pkcs8);
        let sec1_pem = format!(
            "-----BEGIN EC PRIVATE KEY-----\n{}\n-----END EC PRIVATE KEY-----\n",
            base64_lines(&sec1)
        );
        assert!(certified_key(cert.pem().as_bytes(), sec1_pem.as_bytes()).is_ok());
    }

    /// The SEC1 `ECPrivateKey` inside a P-256 PKCS#8 `PrivateKeyInfo` (its OCTET STRING payload).
    fn sec1_from_pkcs8_p256(pkcs8: &[u8]) -> Vec<u8> {
        // PrivateKeyInfo ::= SEQUENCE { version INTEGER, algorithm SEQUENCE, privateKey OCTET STRING }.
        let mut i = 0;
        let read_len = |b: &[u8], i: &mut usize| -> usize {
            let first = b[*i];
            *i += 1;
            if first < 0x80 {
                return first as usize;
            }
            let n = (first & 0x7f) as usize;
            let mut len = 0usize;
            for _ in 0..n {
                len = (len << 8) | b[*i] as usize;
                *i += 1;
            }
            len
        };
        assert_eq!(pkcs8[i], 0x30);
        i += 1;
        read_len(pkcs8, &mut i);
        for _ in 0..2 {
            i += 1;
            let l = read_len(pkcs8, &mut i);
            i += l;
        }
        assert_eq!(pkcs8[i], 0x04);
        i += 1;
        let l = read_len(pkcs8, &mut i);
        pkcs8[i..i + l].to_vec()
    }

    fn base64_lines(der: &[u8]) -> String {
        use base64::Engine;
        let b = base64::engine::general_purpose::STANDARD.encode(der);
        b.as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    }
}
