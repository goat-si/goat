//! One ACME order for the host: autocert's authorizedCert and verifyRFC (autocert.go:652-758) with acmeClient and
//! accountKey (autocert.go:933-1010), on instant-acme.
//!
//! - The account key is "acme_account+key" (or the legacy "acme_account.key") from the cache, or a new P-256 key
//!   written there first; the account is registered with termsOfServiceAgreed (Prompt: AcceptTOS) and no contact,
//!   and an existing registration of that key is reused (RFC 8555 7.3.1; Go treats 409 as success). The account
//!   stays registered for the life of the loop, as Go keeps m.client.
//! - The order names the host only. A pending authorization is answered with tls-alpn-01, the only challenge type
//!   the Manager tries (no HTTPHandler is installed, autocert.go:770-777); without that type the order fails with
//!   Go's "no viable challenge type found". The challenge certificate is served until the order is ready (Go
//!   deletes it when verifyRFC returns).
//! - The CSR is for the host as subject CN and only SAN (certRequest, autocert.go:1059-1067), signed with the
//!   current certificate's key when there is one (renewal keeps dr.key) or a new P-256 key.
//! - The returned chain must pass validCert before it is served or cached.
//! - When the order fails, its pending authorizations are deactivated, best effort (deactivatePendingAuthz,
//!   autocert.go:787-801).

use instant_acme::{
    Account, AuthorizationStatus, ChallengeType, Identifier, Key, NewOrder, Order, OrderStatus,
    RetryPolicy,
};
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use zeroize::Zeroizing;

use super::cache::{self, ACCOUNT_KEY, LEGACY_ACCOUNT_KEY, ValidCert};
use super::challenge::{ChallengeGuard, challenge_cert};
use super::manager::AutocertManager;

fn acme_error(what: &'static str) -> impl Fn(instant_acme::Error) -> String {
    move |e| format!("acme/autocert: {what}: {e}")
}

/// Orders, authorizes and downloads a certificate for the manager's host; registers the account first if needed.
pub(super) async fn obtain(
    m: &AutocertManager,
    account: &mut Option<Account>,
) -> Result<ValidCert, String> {
    let account = match account {
        Some(account) => account,
        None => account.insert(register(m).await?),
    };
    let identifiers = [Identifier::Dns(m.host.clone())];
    let mut order = account
        .new_order(&NewOrder::new(&identifiers))
        .await
        .map_err(acme_error("creating the order"))?;
    let result = fulfil(m, &mut order).await;
    if result.is_err() {
        deactivate_pending(&mut order).await;
    }
    result
}

async fn register(m: &AutocertManager) -> Result<Account, String> {
    let pkcs8 = account_key(m)?;
    let key = Key::from_pkcs8_der(PrivatePkcs8KeyDer::from(pkcs8.as_slice()))
        .map_err(|_| "acme/autocert: the account key cannot sign".to_owned())?;
    let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.to_vec()));
    let (account, _credentials) = Account::builder_with_http(Box::new(m.http.clone()))
        .create_from_key((key, der), m.directory_url.clone())
        .await
        .map_err(acme_error("registering the account"))?;
    Ok(account)
}

/// accountKey (autocert.go:933-974): the cached key, or a new one cached before it is used.
fn account_key(m: &AutocertManager) -> Result<Zeroizing<Vec<u8>>, String> {
    let read = |name: &str| m.cache.get(name).map_err(|e| format!("acme/autocert: {e}"));
    let data = match read(ACCOUNT_KEY)? {
        Some(data) => Some(data),
        None => read(LEGACY_ACCOUNT_KEY)?,
    };
    if let Some(data) = data {
        return cache::parse_account_key(&data);
    }
    let pkcs8 = cache::generate_p256_pkcs8()?;
    let text = cache::encode_account_key(&pkcs8)?;
    m.cache
        .put(ACCOUNT_KEY, &text)
        .map_err(|e| format!("acme/autocert: {e}"))?;
    m.log(format_args!("created a new ACME account key"));
    Ok(pkcs8)
}

async fn fulfil(m: &AutocertManager, order: &mut Order) -> Result<ValidCert, String> {
    let url = order.url().to_owned();
    let retries = RetryPolicy::new()
        .initial_delay(m.timings.poll_initial)
        .backoff(2.0)
        .timeout(m.timings.poll_timeout);
    let status = order.state().status;
    let challenge = match status {
        OrderStatus::Ready => None,
        OrderStatus::Pending => authorize(m, order).await?,
        other => {
            return Err(format!(
                "acme/autocert: invalid new order status {:?}; order URL: {url:?}",
                lower(other)
            ));
        }
    };
    let status = order
        .poll_ready(&retries)
        .await
        .map_err(acme_error("waiting for the order"))?;
    drop(challenge);
    if status != OrderStatus::Ready {
        let reason = match refusal(order).await {
            Some(problem) => format!(": {problem}"),
            None => String::new(),
        };
        return Err(format!(
            "acme/autocert: order {url:?} is {}{reason}",
            lower(status)
        ));
    }

    let key_pkcs8 = match m.slots.current() {
        Some(current) => current.key_pkcs8.clone(),
        None => cache::generate_p256_pkcs8()?,
    };
    let csr = certificate_request(&m.host, &key_pkcs8)?;
    order
        .finalize_csr(&csr)
        .await
        .map_err(acme_error("finalizing the order"))?;
    let pem = order
        .poll_certificate(&retries)
        .await
        .map_err(acme_error("downloading the certificate"))?;
    let chain = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "acme/autocert: the CA sent a corrupt certificate chain".to_owned())?;
    cache::valid_cert(&m.host, chain, key_pkcs8, m.clock.now(), &m.provider)
}

/// Answers each pending authorization with tls-alpn-01; the guard keeps the challenge certificate served.
async fn authorize<'m>(
    m: &'m AutocertManager,
    order: &mut Order,
) -> Result<Option<ChallengeGuard<'m>>, String> {
    let mut guard = None;
    let mut authorizations = order.authorizations();
    while let Some(next) = authorizations.next().await {
        let mut authz = next.map_err(acme_error("fetching the authorization"))?;
        if authz.status != AuthorizationStatus::Pending {
            continue;
        }
        let url = authz.url().to_owned();
        let Some(mut challenge) = authz.challenge(ChallengeType::TlsAlpn01) else {
            return Err(format!(
                "acme/autocert: unable to satisfy {url:?} for domain {:?}: no viable challenge type found",
                m.host
            ));
        };
        match challenge.identifier().identifier {
            Identifier::Dns(name) if name.eq_ignore_ascii_case(&m.host) => {}
            _ => {
                return Err(format!(
                    "acme/autocert: authorization {url:?} is not for {:?}",
                    m.host
                ));
            }
        }
        let digest = challenge.key_authorization().digest();
        let cert = challenge_cert(&m.host, digest.as_ref(), m.clock.now(), &m.provider)?;
        guard = Some(m.slots.serve_challenge(cert));
        challenge
            .set_ready()
            .await
            .map_err(acme_error("answering the challenge"))?;
    }
    Ok(guard)
}

/// certRequest: subject CN = host, SAN dNSName = host, signed with the certificate key.
fn certificate_request(host: &str, key_pkcs8: &[u8]) -> Result<Vec<u8>, String> {
    let key = KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(key_pkcs8),
        &PKCS_ECDSA_P256_SHA256,
    )
    .map_err(|_| "acme/autocert: the certificate key cannot sign".to_owned())?;
    let mut params = CertificateParams::new(vec![host.to_owned()])
        .map_err(|e| format!("acme/autocert: CSR: {e}"))?;
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, host);
    params.distinguished_name = name;
    let csr = params
        .serialize_request(&key)
        .map_err(|e| format!("acme/autocert: CSR: {e}"))?;
    Ok(csr.der().to_vec())
}

/// The CA's explanation of a failed order: the first challenge error of its authorizations (for TLS-ALPN-01, what
/// the CA's validation handshake saw), which Go returns from WaitAuthorization.
async fn refusal(order: &mut Order) -> Option<String> {
    let mut authorizations = order.authorizations();
    while let Some(Ok(mut authz)) = authorizations.next().await {
        if let Ok(state) = authz.refresh().await
            && let Some(problem) = state.challenges.iter().find_map(|c| c.error.as_ref())
        {
            return Some(problem.to_string());
        }
    }
    None
}

/// Relinquishes the order's authorizations that are still pending; errors are ignored, as in Go.
async fn deactivate_pending(order: &mut Order) {
    let mut authorizations = order.authorizations();
    while let Some(Ok(mut authz)) = authorizations.next().await {
        if matches!(authz.refresh().await, Ok(state) if state.status == AuthorizationStatus::Pending)
        {
            let _ = authz.deactivate().await;
        }
    }
}

/// An ACME status as the wire spells it ("pending", "invalid").
fn lower(status: OrderStatus) -> String {
    format!("{status:?}").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::acme::testdata::HOST;

    #[test]
    fn p3d_issue_csr_names_the_host_and_carries_the_key() {
        let key = cache::generate_p256_pkcs8().unwrap();
        let csr = certificate_request(HOST, &key).unwrap();
        // CertificationRequest { info { version, subject, spki, attributes }, alg, signature }
        let mut outer =
            super::super::der::Reader::new(super::super::der::single(&csr, 0x30).unwrap());
        let mut info = super::super::der::Reader::new(outer.read_tag(0x30).unwrap());
        assert_eq!(info.read_tag(0x02).unwrap(), [0]);
        let subject = info.read_tag(0x30).unwrap();
        assert!(
            subject.windows(HOST.len()).any(|w| w == HOST.as_bytes()),
            "CN = host"
        );
        let spki = info.read_tag(0x30).unwrap();
        let kp = KeyPair::from_pkcs8_der_and_sign_algo(
            &PrivatePkcs8KeyDer::from(key.as_slice()),
            &PKCS_ECDSA_P256_SHA256,
        )
        .unwrap();
        assert!(
            spki.ends_with(kp.public_key_raw()),
            "the CSR carries the certificate key"
        );
        let attributes = info.read_tag(0xa0).unwrap();
        assert!(
            attributes.windows(HOST.len()).any(|w| w == HOST.as_bytes()),
            "SAN = host"
        );
    }
}
