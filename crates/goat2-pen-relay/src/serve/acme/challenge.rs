//! TLS-ALPN-01 (RFC 8737) and the certificate resolver.
//!
//! The challenge certificate is what acme.Client.TLSALPN01ChallengeCert builds (golang.org/x/crypto v0.58.0
//! acme/acme.go:611-642,748-807): a self-signed P-256 certificate, serial 1, valid from now for 24 hours, basic
//! constraints CA:false, key usage digitalSignature and keyEncipherment, extended key usage serverAuth, subject CN
//! and SAN dNSName = the host, and the critical id-pe-acmeIdentifier extension whose value is the DER OCTET STRING
//! of SHA-256(key authorization).
//!
//! The resolver is GetCertificate (autocert.go:250-317) for HostWhitelist(host): a ClientHello without SNI is
//! refused ("missing server name"); one offering exactly the single ALPN protocol acme-tls/1 (wantsTokenCert,
//! autocert.go:319-325) gets the pending challenge certificate for the host or nothing; every other ClientHello gets
//! the current certificate when its server name is the host, compared after ASCII lowercasing (idna.Lookup.ToASCII
//! lowercases), and nothing otherwise. Returning nothing ends the handshake, as Go's error does.

use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use rcgen::{
    CertificateParams, CustomExtension, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, SerialNumber,
};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use zeroize::Zeroizing;

use super::cache::{ValidCert, generate_p256_pkcs8};

/// acme.ALPNProto (acme.go:55): the ALPN protocol of TLS-ALPN-01.
pub const ACME_TLS_ALPN: &[u8] = b"acme-tls/1";

/// A certificate being served, with what the renewal loop needs from it.
pub(crate) struct Installed {
    pub certified: Arc<CertifiedKey>,
    pub not_before: SystemTime,
    pub not_after: SystemTime,
    /// The certificate's key, reused for the next order as autocert's renewal does (renewal.go dr.key).
    pub key_pkcs8: Zeroizing<Vec<u8>>,
    /// When the renewal starts (autocert's domainRenewal.next, computed once per certificate).
    pub renew_at: SystemTime,
}

impl Installed {
    pub(crate) fn new(valid: ValidCert, renew_at: SystemTime) -> Self {
        Self {
            certified: valid.certified,
            not_before: valid.not_before,
            not_after: valid.not_after,
            key_pkcs8: valid.key_pkcs8,
            renew_at,
        }
    }
}

/// What the resolver serves, shared with the manager. Locks are held only to clone an Arc.
#[derive(Default)]
pub(crate) struct Slots {
    current: RwLock<Option<Arc<Installed>>>,
    challenge: RwLock<Option<Arc<CertifiedKey>>>,
}

impl Slots {
    pub(crate) fn current(&self) -> Option<Arc<Installed>> {
        self.current
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn set_current(&self, installed: Installed) {
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(installed));
    }

    fn challenge(&self) -> Option<Arc<CertifiedKey>> {
        self.challenge
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Serves cert to acme-tls/1 ClientHellos until the returned guard is dropped (putCertToken and its cleanup,
    /// autocert.go:804-847). Dropping covers every exit of an order, including a timeout or abort.
    pub(crate) fn serve_challenge(&self, cert: Arc<CertifiedKey>) -> ChallengeGuard<'_> {
        *self.challenge.write().unwrap_or_else(|e| e.into_inner()) = Some(cert);
        ChallengeGuard(self)
    }
}

/// Clears the challenge certificate when dropped.
pub(crate) struct ChallengeGuard<'a>(&'a Slots);

impl Drop for ChallengeGuard<'_> {
    fn drop(&mut self) {
        *self.0.challenge.write().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// The rustls side of autocert's GetCertificate for one host.
pub(crate) struct Resolver {
    pub host: String,
    pub slots: Arc<Slots>,
}

impl std::fmt::Debug for Resolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutocertResolver")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl ResolvesServerCert for Resolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let name = hello.server_name()?.to_ascii_lowercase();
        if name != self.host {
            return None;
        }
        if wants_token_cert(hello.alpn()) {
            return self.slots.challenge();
        }
        self.slots.current().map(|c| c.certified.clone())
    }
}

/// wantsTokenCert: the ClientHello offers exactly one ALPN protocol, acme-tls/1.
fn wants_token_cert<'a>(alpn: Option<impl Iterator<Item = &'a [u8]>>) -> bool {
    let Some(mut protocols) = alpn else {
        return false;
    };
    protocols.next() == Some(ACME_TLS_ALPN) && protocols.next().is_none()
}

/// The TLS-ALPN-01 certificate for host answering a challenge whose key authorization hashes to digest.
pub(crate) fn challenge_cert(
    host: &str,
    digest: &[u8],
    now: SystemTime,
    provider: &CryptoProvider,
) -> Result<Arc<CertifiedKey>, String> {
    if digest.len() != 32 {
        return Err("acme/autocert: key authorization digest is not SHA-256".into());
    }
    let pkcs8 = generate_p256_pkcs8()?;
    let key = KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(pkcs8.as_slice()),
        &PKCS_ECDSA_P256_SHA256,
    )
    .map_err(|e| format!("acme/autocert: challenge key: {e}"))?;
    let mut params = CertificateParams::new(vec![host.to_owned()])
        .map_err(|e| format!("acme/autocert: challenge certificate: {e}"))?;
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, host);
    params.distinguished_name = name;
    params.serial_number = Some(SerialNumber::from_slice(&[1]));
    set_validity(&mut params, now, now + Duration::from_secs(24 * 3600));
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.custom_extensions = vec![CustomExtension::new_acme_identifier(digest)];
    let cert = params
        .self_signed(&key)
        .map_err(|e| format!("acme/autocert: challenge certificate: {e}"))?;
    // CertifiedKey::from_der would check that the key matches by parsing the certificate with webpki, which
    // refuses the critical acmeIdentifier extension it does not know; the key and certificate were made together.
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.to_vec()));
    let signer = provider
        .key_provider
        .load_private_key(key)
        .map_err(|e| format!("acme/autocert: challenge key: {e}"))?;
    Ok(Arc::new(CertifiedKey::new(
        vec![cert.der().clone()],
        signer,
    )))
}

/// Sets rcgen's validity (time::OffsetDateTime, a type this crate does not name) from wall-clock times, to the
/// second.
pub(crate) fn set_validity(
    params: &mut CertificateParams,
    not_before: SystemTime,
    not_after: SystemTime,
) {
    use chrono::{Datelike as _, Timelike as _};
    let conv = |t: SystemTime| {
        let dt: chrono::DateTime<chrono::Utc> = t.into();
        rcgen::date_time_ymd(dt.year(), dt.month() as u8, dt.day() as u8)
            + Duration::from_secs(u64::from(dt.num_seconds_from_midnight()))
    };
    params.not_before = conv(not_before);
    params.not_after = conv(not_after);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::acme::der;
    use crate::serve::acme::testdata::{HOST, utc};
    use sha2::Digest as _;

    #[test]
    fn p3d_challenge_cert_carries_the_rfc8737_fields() {
        let provider = rustls::crypto::ring::default_provider();
        let key_auth = "token-abc.thumbprint-xyz";
        let digest = sha2::Sha256::digest(key_auth.as_bytes());
        let now = utc(2026, 10, 1);
        let certified = challenge_cert(HOST, &digest, now, &provider).unwrap();
        assert_eq!(certified.cert.len(), 1, "a single self-signed certificate");
        // The key is the certificate's (keys_match cannot parse the critical extension, so compare SPKIs here).
        let spki = certified.key.public_key().unwrap();
        assert!(
            certified.cert[0]
                .as_ref()
                .windows(spki.len())
                .any(|w| w == spki.as_ref())
        );
        let cert = certified.cert[0].as_ref();
        assert_eq!(
            der::cert_validity(cert),
            Ok((now, now + Duration::from_secs(24 * 3600)))
        );

        let exts = der::cert_extensions(cert).unwrap();
        let acme: Vec<_> = exts
            .iter()
            .filter(|e| e.oid == der::OID_ACME_IDENTIFIER)
            .collect();
        assert_eq!(acme.len(), 1);
        assert!(
            acme[0].critical,
            "RFC 8737: the acmeIdentifier extension MUST be critical"
        );
        let mut want = vec![0x04, 0x20];
        want.extend_from_slice(&digest);
        assert_eq!(
            acme[0].value, want,
            "extnValue = DER OCTET STRING of SHA-256(key authorization)"
        );

        // SAN = exactly the host (dNSName), checked by the rustls verifier's name check as well.
        let san = exts.iter().find(|e| e.oid == [0x55, 0x1d, 0x11]).unwrap();
        let mut want_san = Vec::new();
        let mut name = Vec::new();
        der::push_tlv(&mut name, 0x82, HOST.as_bytes());
        der::push_tlv(&mut want_san, der::TAG_SEQUENCE, &name);
        assert_eq!(san.value, want_san);

        assert!(
            challenge_cert(HOST, &digest[..31], now, &provider).is_err(),
            "no panic on a short digest"
        );
    }

    #[test]
    fn p3d_challenge_alpn_rule_is_exactly_one_protocol() {
        let check = |protocols: Option<Vec<&[u8]>>| {
            wants_token_cert(protocols.as_ref().map(|p| p.iter().copied()))
        };
        assert!(check(Some(vec![ACME_TLS_ALPN])));
        assert!(!check(Some(vec![ACME_TLS_ALPN, b"http/1.1"])));
        assert!(!check(Some(vec![b"http/1.1", ACME_TLS_ALPN])));
        assert!(!check(Some(vec![b"http/1.1"])));
        assert!(!check(Some(vec![])));
        assert!(!check(None));
    }

    #[test]
    fn p3d_challenge_guard_clears_the_slot() {
        let provider = rustls::crypto::ring::default_provider();
        let slots = Slots::default();
        let cert = challenge_cert(HOST, &[7; 32], utc(2026, 10, 1), &provider).unwrap();
        {
            let _guard = slots.serve_challenge(cert);
            assert!(slots.challenge().is_some());
        }
        assert!(slots.challenge().is_none());
    }
}
