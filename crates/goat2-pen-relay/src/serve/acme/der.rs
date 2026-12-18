//! A minimal DER reader and writer for the few structures --autocert needs and no declared crate parses: a
//! certificate's validity and extensions (for golang.org/x/crypto/acme/autocert's validCert,
//! autocert.go:1099-1157), and the conversion between SEC1 "EC PRIVATE KEY", which Go writes
//! (x509.MarshalECPrivateKey in encodeECDSAKey, autocert.go:552-558), and PKCS#8, which ring, rcgen and instant-acme
//! read. Single-byte tags and definite lengths only (DER); anything else is an error, never a panic.

use std::time::SystemTime;

use zeroize::Zeroizing;

/// Why a DER structure was refused. The text names the structure, never its bytes.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct DerError(pub &'static str);

#[cfg(test)]
pub(crate) const TAG_BOOLEAN: u8 = 0x01;
pub(crate) const TAG_INTEGER: u8 = 0x02;
#[cfg(test)]
pub(crate) const TAG_BIT_STRING: u8 = 0x03;
pub(crate) const TAG_OCTET_STRING: u8 = 0x04;
pub(crate) const TAG_OID: u8 = 0x06;
pub(crate) const TAG_UTC_TIME: u8 = 0x17;
pub(crate) const TAG_GENERALIZED_TIME: u8 = 0x18;
pub(crate) const TAG_SEQUENCE: u8 = 0x30;
pub(crate) const TAG_CONTEXT_0: u8 = 0xa0;
pub(crate) const TAG_CONTEXT_1: u8 = 0xa1;
#[cfg(test)]
pub(crate) const TAG_CONTEXT_3: u8 = 0xa3;

/// 1.2.840.10045.2.1, id-ecPublicKey.
pub(crate) const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
/// 1.2.840.10045.3.1.7, prime256v1 (P-256).
pub(crate) const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
/// 1.3.6.1.5.5.7.1.31, id-pe-acmeIdentifier (RFC 8737 section 6.1; Go's idPeACMEIdentifier, acme.go:60).
#[cfg(test)]
pub(crate) const OID_ACME_IDENTIFIER: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x01, 0x1f];

/// Reads TLVs one after another from a byte slice.
pub(crate) struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(input: &'a [u8]) -> Self {
        Self { rest: input }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    pub(crate) fn peek_tag(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    /// The next TLV: its tag and its value.
    pub(crate) fn read(&mut self) -> Result<(u8, &'a [u8]), DerError> {
        let (&tag, rest) = self.rest.split_first().ok_or(DerError("truncated DER"))?;
        if tag & 0x1f == 0x1f {
            return Err(DerError("multi-byte DER tag"));
        }
        let (&first, rest) = rest.split_first().ok_or(DerError("truncated DER"))?;
        let (len, rest) = if first < 0x80 {
            (usize::from(first), rest)
        } else {
            let n = usize::from(first & 0x7f);
            if n == 0 || n > 4 {
                return Err(DerError("unsupported DER length"));
            }
            let (bytes, rest) = rest.split_at_checked(n).ok_or(DerError("truncated DER"))?;
            let len = bytes
                .iter()
                .fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
            if len < 0x80 || bytes[0] == 0 {
                return Err(DerError("non-minimal DER length"));
            }
            (len, rest)
        };
        let (value, rest) = rest
            .split_at_checked(len)
            .ok_or(DerError("truncated DER"))?;
        self.rest = rest;
        Ok((tag, value))
    }

    /// The next TLV's value, which must carry tag.
    pub(crate) fn read_tag(&mut self, tag: u8) -> Result<&'a [u8], DerError> {
        match self.read()? {
            (t, value) if t == tag => Ok(value),
            _ => Err(DerError("unexpected DER tag")),
        }
    }

    /// The next TLV's value if it carries tag; nothing is consumed otherwise.
    pub(crate) fn optional(&mut self, tag: u8) -> Result<Option<&'a [u8]>, DerError> {
        if self.peek_tag() == Some(tag) {
            self.read_tag(tag).map(Some)
        } else {
            Ok(None)
        }
    }
}

/// The value of the one TLV that makes up input, which must carry tag and have nothing after it.
pub(crate) fn single(input: &[u8], tag: u8) -> Result<&[u8], DerError> {
    let mut r = Reader::new(input);
    let value = r.read_tag(tag)?;
    if !r.is_empty() {
        return Err(DerError("trailing data after DER value"));
    }
    Ok(value)
}

/// Appends one TLV to out.
pub(crate) fn push_tlv(out: &mut Vec<u8>, tag: u8, value: &[u8]) {
    out.push(tag);
    let len = value.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let skip = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (bytes.len() - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
    out.extend_from_slice(value);
}

/// One TLV in a buffer that is wiped when dropped (key material passes through here).
fn tlv(tag: u8, value: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(value.len() + 6));
    push_tlv(&mut out, tag, value);
    out
}

fn concat(parts: &[&[u8]]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(parts.iter().map(|p| p.len()).sum()));
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

/// The AlgorithmIdentifier of a P-256 key: SEQUENCE { id-ecPublicKey, prime256v1 }.
fn p256_algorithm() -> Zeroizing<Vec<u8>> {
    tlv(
        TAG_SEQUENCE,
        &concat(&[&tlv(TAG_OID, OID_EC_PUBLIC_KEY), &tlv(TAG_OID, OID_P256)]),
    )
}

/// The fields of a SEC1 ECPrivateKey (RFC 5915 section 3) on a P-256 key.
struct Sec1Fields<'a> {
    private_key: &'a [u8],
    /// The [1] publicKey field's value (a BIT STRING TLV).
    public_key: Option<&'a [u8]>,
}

fn sec1_fields(sec1: &[u8]) -> Result<Sec1Fields<'_>, DerError> {
    let mut r = Reader::new(single(sec1, TAG_SEQUENCE)?);
    if r.read_tag(TAG_INTEGER)? != [1] {
        return Err(DerError("unsupported EC private key version"));
    }
    let private_key = r.read_tag(TAG_OCTET_STRING)?;
    if let Some(parameters) = r.optional(TAG_CONTEXT_0)?
        && single(parameters, TAG_OID)? != OID_P256
    {
        return Err(DerError("EC private key is not on P-256"));
    }
    let public_key = r.optional(TAG_CONTEXT_1)?;
    if !r.is_empty() {
        return Err(DerError("trailing data in EC private key"));
    }
    Ok(Sec1Fields {
        private_key,
        public_key,
    })
}

/// SEC1 ECPrivateKey (Go's "EC PRIVATE KEY") to PKCS#8 PrivateKeyInfo for ring, rcgen and instant-acme. The SEC1
/// key is wrapped as it is: ring reads the inner [0] parameters when present and requires [1] publicKey, both of
/// which Go's MarshalECPrivateKey writes.
pub(crate) fn sec1_to_pkcs8(sec1: &[u8]) -> Result<Zeroizing<Vec<u8>>, DerError> {
    sec1_fields(sec1)?;
    let body = concat(&[
        &tlv(TAG_INTEGER, &[0]),
        &p256_algorithm(),
        &tlv(TAG_OCTET_STRING, sec1),
    ]);
    Ok(tlv(TAG_SEQUENCE, &body))
}

/// The inner SEC1 key of a P-256 PKCS#8 key; an error for any other algorithm or curve.
fn pkcs8_inner(pkcs8: &[u8]) -> Result<&[u8], DerError> {
    let mut r = Reader::new(single(pkcs8, TAG_SEQUENCE)?);
    let version = r.read_tag(TAG_INTEGER)?;
    if version != [0] && version != [1] {
        return Err(DerError("unsupported PKCS#8 version"));
    }
    let mut alg = Reader::new(r.read_tag(TAG_SEQUENCE)?);
    if alg.read_tag(TAG_OID)? != OID_EC_PUBLIC_KEY {
        return Err(DerError("PKCS#8 key is not an EC key"));
    }
    if alg.read_tag(TAG_OID)? != OID_P256 || !alg.is_empty() {
        return Err(DerError("PKCS#8 EC key is not on P-256"));
    }
    r.read_tag(TAG_OCTET_STRING)
}

/// Whether pkcs8 is a well-formed P-256 PKCS#8 key with its public key (what Go's cache and rcgen need).
pub(crate) fn check_p256_pkcs8(pkcs8: &[u8]) -> Result<(), DerError> {
    let fields = sec1_fields(pkcs8_inner(pkcs8)?)?;
    fields
        .public_key
        .map(|_| ())
        .ok_or(DerError("EC private key without its public key"))
}

/// A P-256 PKCS#8 key to the SEC1 ECPrivateKey Go writes: version 1, privateKey, [0] prime256v1, [1] publicKey
/// (x509.MarshalECPrivateKey).
pub(crate) fn pkcs8_to_sec1(pkcs8: &[u8]) -> Result<Zeroizing<Vec<u8>>, DerError> {
    let fields = sec1_fields(pkcs8_inner(pkcs8)?)?;
    let public_key = fields
        .public_key
        .ok_or(DerError("EC private key without its public key"))?;
    let body = concat(&[
        &tlv(TAG_INTEGER, &[1]),
        &tlv(TAG_OCTET_STRING, fields.private_key),
        &tlv(TAG_CONTEXT_0, &tlv(TAG_OID, OID_P256)),
        &tlv(TAG_CONTEXT_1, public_key),
    ]);
    Ok(tlv(TAG_SEQUENCE, &body))
}

/// The fields of a certificate's TBSCertificate, positioned after the validity.
struct Tbs<'a> {
    not_before: SystemTime,
    not_after: SystemTime,
    /// What follows the validity: subject, subjectPublicKeyInfo, the unique IDs and [3] extensions.
    #[cfg_attr(not(test), allow(dead_code))]
    rest: Reader<'a>,
}

fn tbs(cert: &[u8]) -> Result<Tbs<'_>, DerError> {
    let mut outer = Reader::new(single(cert, TAG_SEQUENCE)?);
    let mut r = Reader::new(outer.read_tag(TAG_SEQUENCE)?);
    r.optional(TAG_CONTEXT_0)?; // version
    r.read_tag(TAG_INTEGER)?; // serialNumber
    r.read_tag(TAG_SEQUENCE)?; // signature
    r.read_tag(TAG_SEQUENCE)?; // issuer
    let mut validity = Reader::new(r.read_tag(TAG_SEQUENCE)?);
    let not_before = read_time(&mut validity)?;
    let not_after = read_time(&mut validity)?;
    if !validity.is_empty() {
        return Err(DerError("trailing data in certificate validity"));
    }
    Ok(Tbs {
        not_before,
        not_after,
        rest: r,
    })
}

/// A certificate's notBefore and notAfter.
pub(crate) fn cert_validity(cert: &[u8]) -> Result<(SystemTime, SystemTime), DerError> {
    let t = tbs(cert)?;
    Ok((t.not_before, t.not_after))
}

/// One certificate extension.
#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Extension {
    pub oid: Vec<u8>,
    pub critical: bool,
    /// The extnValue OCTET STRING's content.
    pub value: Vec<u8>,
}

/// A certificate's extensions, in order.
#[cfg(test)]
pub(crate) fn cert_extensions(cert: &[u8]) -> Result<Vec<Extension>, DerError> {
    let mut r = tbs(cert)?.rest;
    let mut out = Vec::new();
    while !r.is_empty() {
        let (tag, value) = r.read()?;
        if tag != TAG_CONTEXT_3 {
            continue;
        }
        let mut exts = Reader::new(single(value, TAG_SEQUENCE)?);
        while !exts.is_empty() {
            let mut ext = Reader::new(exts.read_tag(TAG_SEQUENCE)?);
            let oid = ext.read_tag(TAG_OID)?.to_vec();
            let critical = ext.optional(TAG_BOOLEAN)? == Some(&[0xff][..]);
            let value = ext.read_tag(TAG_OCTET_STRING)?.to_vec();
            out.push(Extension {
                oid,
                critical,
                value,
            });
        }
    }
    Ok(out)
}

/// UTCTime "YYMMDDHHMMSSZ" (years 1950-2049, RFC 5280 section 4.1.2.5.1) or GeneralizedTime "YYYYMMDDHHMMSSZ"
/// (section 4.1.2.5.2), the only forms RFC 5280 allows and Go's x509 accepts.
fn read_time(r: &mut Reader<'_>) -> Result<SystemTime, DerError> {
    let (tag, value) = r.read()?;
    let (year, rest) = match (tag, value.len()) {
        (TAG_UTC_TIME, 13) => {
            let yy = digits(&value[..2])?;
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &value[2..])
        }
        (TAG_GENERALIZED_TIME, 15) => (digits(&value[..4])?, &value[4..]),
        _ => return Err(DerError("unsupported certificate time")),
    };
    if rest[10] != b'Z' {
        return Err(DerError("certificate time is not UTC"));
    }
    let field = |i: usize| digits(&rest[i..i + 2]);
    let date = chrono::NaiveDate::from_ymd_opt(year as i32, field(0)?, field(2)?)
        .ok_or(DerError("invalid certificate date"))?;
    let time = date
        .and_hms_opt(field(4)?, field(6)?, field(8)?)
        .ok_or(DerError("invalid certificate time"))?;
    Ok(SystemTime::from(time.and_utc()))
}

fn digits(bytes: &[u8]) -> Result<u32, DerError> {
    bytes.iter().try_fold(0u32, |acc, b| match b {
        b'0'..=b'9' => Ok(acc * 10 + u32::from(b - b'0')),
        _ => Err(DerError("invalid certificate time")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::acme::testdata::{fixture_blocks, utc};

    #[test]
    fn p3d_der_reads_the_go_fixture_validity() {
        let blocks = fixture_blocks();
        assert_eq!(
            cert_validity(&blocks[1].1),
            Ok((utc(2026, 9, 1), utc(2026, 11, 30)))
        );
        assert_eq!(
            cert_validity(&blocks[2].1),
            Ok((utc(2026, 1, 1), utc(2030, 1, 1)))
        );
        // The leaf's extensions as Go wrote them: keyUsage (critical), extKeyUsage, authorityKeyIdentifier, SAN.
        let exts = cert_extensions(&blocks[1].1).unwrap();
        let oids: Vec<(&[u8], bool)> = exts
            .iter()
            .map(|e| (e.oid.as_slice(), e.critical))
            .collect();
        assert_eq!(
            oids,
            vec![
                (&[0x55, 0x1d, 0x0f][..], true),
                (&[0x55, 0x1d, 0x25][..], false),
                (&[0x55, 0x1d, 0x23][..], false),
                (&[0x55, 0x1d, 0x11][..], false)
            ]
        );
    }

    #[test]
    fn p3d_der_converts_go_sec1_keys_for_ring_and_back() {
        let blocks = fixture_blocks();
        let sec1 = &blocks[0].1;
        let pkcs8 = sec1_to_pkcs8(sec1).unwrap();
        check_p256_pkcs8(&pkcs8).unwrap();
        let rng = ring::rand::SystemRandom::new();
        ring::signature::EcdsaKeyPair::from_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            &pkcs8,
            &rng,
        )
        .expect("ring reads a wrapped Go key");
        // Back to SEC1: byte for byte what Go's MarshalECPrivateKey wrote.
        assert_eq!(pkcs8_to_sec1(&pkcs8).unwrap().as_slice(), sec1.as_slice());
    }

    #[test]
    fn p3d_der_converts_ring_pkcs8_keys_to_go_sec1() {
        let rng = ring::rand::SystemRandom::new();
        let doc = ring::signature::EcdsaKeyPair::generate_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .unwrap();
        let sec1 = pkcs8_to_sec1(doc.as_ref()).unwrap();
        // version 1, privateKey, [0] prime256v1, [1] publicKey, as Go writes it.
        let mut r = Reader::new(single(&sec1, TAG_SEQUENCE).unwrap());
        assert_eq!(r.read_tag(TAG_INTEGER).unwrap(), [1]);
        assert_eq!(r.read_tag(TAG_OCTET_STRING).unwrap().len(), 32);
        assert_eq!(
            single(r.read_tag(TAG_CONTEXT_0).unwrap(), TAG_OID).unwrap(),
            OID_P256
        );
        assert_eq!(
            single(r.read_tag(TAG_CONTEXT_1).unwrap(), TAG_BIT_STRING)
                .unwrap()
                .len(),
            66
        );
        assert!(r.is_empty());
        // And round trips to a key ring accepts with the same public key.
        let again = sec1_to_pkcs8(&sec1).unwrap();
        let a = ring::signature::EcdsaKeyPair::from_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            doc.as_ref(),
            &rng,
        )
        .unwrap();
        let b = ring::signature::EcdsaKeyPair::from_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            &again,
            &rng,
        )
        .unwrap();
        use ring::signature::KeyPair as _;
        assert_eq!(a.public_key().as_ref(), b.public_key().as_ref());
    }

    #[test]
    fn p3d_der_refuses_other_curves_and_garbage() {
        let rng = ring::rand::SystemRandom::new();
        let p384 = ring::signature::EcdsaKeyPair::generate_pkcs8(
            &ring::signature::ECDSA_P384_SHA384_FIXED_SIGNING,
            &rng,
        )
        .unwrap();
        assert_eq!(
            check_p256_pkcs8(p384.as_ref()),
            Err(DerError("PKCS#8 EC key is not on P-256"))
        );
        assert!(pkcs8_to_sec1(p384.as_ref()).is_err());
        let ed = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        assert_eq!(
            check_p256_pkcs8(ed.as_ref()),
            Err(DerError("PKCS#8 key is not an EC key"))
        );
        for garbage in [
            &[][..],
            &[0x30][..],
            &[0x30, 0x85, 0, 0, 0, 0, 1][..],
            &[0x30, 0x81, 0x05, 1, 2, 3, 4, 5][..],
        ] {
            assert!(sec1_to_pkcs8(garbage).is_err());
            assert!(cert_validity(garbage).is_err());
        }
        // A cut certificate is an error, never a panic.
        let blocks = fixture_blocks();
        for cut in 0..blocks[1].1.len() {
            assert!(cert_validity(&blocks[1].1[..cut]).is_err());
        }
    }

    #[test]
    fn p3d_der_reads_both_time_forms() {
        let mut der = Vec::new();
        push_tlv(&mut der, TAG_UTC_TIME, b"491231235959Z");
        push_tlv(&mut der, TAG_UTC_TIME, b"500101000000Z");
        push_tlv(&mut der, TAG_GENERALIZED_TIME, b"20991231235959Z");
        push_tlv(&mut der, TAG_UTC_TIME, b"491231235959+");
        let mut r = Reader::new(&der);
        assert_eq!(
            read_time(&mut r),
            Ok(utc(2050, 1, 1) - std::time::Duration::from_secs(1))
        );
        assert_eq!(read_time(&mut r), Ok(utc(1950, 1, 1)));
        assert_eq!(
            read_time(&mut r),
            Ok(utc(2100, 1, 1) - std::time::Duration::from_secs(1))
        );
        assert!(read_time(&mut r).is_err());
    }

    #[test]
    fn p3d_der_writes_long_lengths() {
        let mut out = Vec::new();
        push_tlv(&mut out, TAG_OCTET_STRING, &[7; 300]);
        assert_eq!(&out[..4], &[0x04, 0x82, 0x01, 0x2c]);
        assert_eq!(single(&out, TAG_OCTET_STRING).unwrap(), &[7; 300][..]);
    }
}
