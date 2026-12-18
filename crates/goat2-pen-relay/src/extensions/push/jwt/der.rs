//! Just enough DER to classify a private key the way Go's `x509.ParsePKCS8PrivateKey` and
//! `x509.ParsePKCS1PrivateKey` would, so the APNs and FCM providers can give Go's error texts
//! (`push_apns.go:113-127`, `push_fcm.go:148-178`). ring does the real parsing and signing; this reader only finds
//! the algorithm, the curve, the RSA modulus size and whether an EC key carries its public key. It reads definite
//! lengths only and refuses anything malformed or truncated.

/// One DER element: its tag byte and its contents.
struct Tlv<'a> {
    tag: u8,
    value: &'a [u8],
}

const TAG_INTEGER: u8 = 0x02;
const TAG_OCTET_STRING: u8 = 0x04;
const TAG_NULL: u8 = 0x05;
const TAG_OID: u8 = 0x06;
const TAG_SEQUENCE: u8 = 0x30;
const TAG_CONTEXT_0: u8 = 0xa0;
const TAG_CONTEXT_1: u8 = 0xa1;

/// A cursor over consecutive DER elements.
struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(input: &'a [u8]) -> Self {
        Reader { rest: input }
    }

    fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    fn peek_tag(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    fn next(&mut self) -> Option<Tlv<'a>> {
        let (&tag, after_tag) = self.rest.split_first()?;
        // Multi-byte tags never occur in the structures read here.
        if tag & 0x1f == 0x1f {
            return None;
        }
        let (&first, mut after_len) = after_tag.split_first()?;
        let len = if first < 0x80 {
            usize::from(first)
        } else {
            let n = usize::from(first & 0x7f);
            if n == 0 || n > 4 || after_len.len() < n {
                return None;
            }
            let mut len = 0usize;
            for &b in &after_len[..n] {
                len = (len << 8) | usize::from(b);
            }
            after_len = &after_len[n..];
            len
        };
        if after_len.len() < len {
            return None;
        }
        let (value, rest) = after_len.split_at(len);
        self.rest = rest;
        Some(Tlv { tag, value })
    }

    fn read_tag(&mut self, tag: u8) -> Option<&'a [u8]> {
        let tlv = self.next()?;
        (tlv.tag == tag).then_some(tlv.value)
    }
}

/// rsaEncryption, 1.2.840.113549.1.1.1.
const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
/// id-ecPublicKey, 1.2.840.10045.2.1.
const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
/// Ed25519, 1.3.101.112.
const OID_ED25519: &[u8] = &[0x2b, 0x65, 0x70];
/// X25519, 1.3.101.110.
const OID_X25519: &[u8] = &[0x2b, 0x65, 0x6e];
/// prime256v1 (P-256), 1.2.840.10045.3.1.7.
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
/// secp224r1, secp384r1, secp521r1: the other curves Go's x509 parses.
const OID_P224: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x21];
const OID_P384: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
const OID_P521: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x23];

/// What a PKCS#8 document holds, as far as the providers care.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pkcs8Key {
    /// An RSA key whose modulus has this many bits.
    Rsa { bits: usize },
    /// An EC P-256 key; `has_public_key` says whether its ECPrivateKey carries the optional public key,
    /// which ring requires.
    EcP256 { has_public_key: bool },
    /// A key Go's x509 parses but that is neither RSA nor EC P-256 (P-224, P-384, P-521, Ed25519, X25519).
    OtherSupported,
}

/// Classifies a PKCS#8 `PrivateKeyInfo`. `None` when it is malformed or holds a key Go's
/// `ParsePKCS8PrivateKey` refuses (an unknown algorithm or curve): Go's "not valid PKCS#8".
pub(crate) fn classify_pkcs8(der: &[u8]) -> Option<Pkcs8Key> {
    let mut outer = Reader::new(der);
    let info = outer.read_tag(TAG_SEQUENCE)?;
    if !outer.is_empty() {
        return None;
    }
    let mut info = Reader::new(info);
    info.read_tag(TAG_INTEGER)?;
    let mut alg = Reader::new(info.read_tag(TAG_SEQUENCE)?);
    let oid = alg.read_tag(TAG_OID)?;
    let params = alg.next();
    let private_key = info.read_tag(TAG_OCTET_STRING)?;
    match oid {
        OID_RSA => {
            // Parameters are NULL or absent.
            if let Some(p) = &params
                && (p.tag != TAG_NULL || !p.value.is_empty())
            {
                return None;
            }
            rsa_modulus_bits(private_key).map(|bits| Pkcs8Key::Rsa { bits })
        }
        OID_EC => {
            let (inner_curve, has_public_key) = ec_private_key(private_key)?;
            let curve = match &params {
                Some(p) if p.tag == TAG_OID => p.value,
                // Go takes the curve from the ECPrivateKey when the algorithm names none.
                None => inner_curve?,
                Some(_) => return None,
            };
            match curve {
                OID_P256 => Some(Pkcs8Key::EcP256 { has_public_key }),
                OID_P224 | OID_P384 | OID_P521 => Some(Pkcs8Key::OtherSupported),
                _ => None,
            }
        }
        OID_ED25519 | OID_X25519 => {
            // The private key is an OCTET STRING holding the 32-byte seed.
            let mut r = Reader::new(private_key);
            let seed = r.read_tag(TAG_OCTET_STRING)?;
            (seed.len() == 32 && r.is_empty()).then_some(Pkcs8Key::OtherSupported)
        }
        _ => None,
    }
}

/// An RFC 5915 ECPrivateKey: its named curve (when present) and whether the optional public key is there.
fn ec_private_key(der: &[u8]) -> Option<(Option<&[u8]>, bool)> {
    let mut outer = Reader::new(der);
    let mut key = Reader::new(outer.read_tag(TAG_SEQUENCE)?);
    if key.read_tag(TAG_INTEGER)? != [1] {
        return None;
    }
    key.read_tag(TAG_OCTET_STRING)?;
    let mut curve = None;
    if key.peek_tag() == Some(TAG_CONTEXT_0) {
        let mut p = Reader::new(key.read_tag(TAG_CONTEXT_0)?);
        curve = Some(p.read_tag(TAG_OID)?);
    }
    let has_public_key = key.peek_tag() == Some(TAG_CONTEXT_1);
    Some((curve, has_public_key))
}

/// The bit length of a PKCS#1 `RSAPrivateKey`'s modulus, or `None` when the document is not one.
pub(crate) fn rsa_modulus_bits(der: &[u8]) -> Option<usize> {
    let mut outer = Reader::new(der);
    let mut key = Reader::new(outer.read_tag(TAG_SEQUENCE)?);
    key.read_tag(TAG_INTEGER)?;
    let modulus = key.read_tag(TAG_INTEGER)?;
    // The remaining seven integers must be there too (e, d, p, q, dp, dq, qinv).
    for _ in 0..7 {
        key.read_tag(TAG_INTEGER)?;
    }
    let significant: &[u8] = match modulus.iter().position(|&b| b != 0) {
        Some(i) => &modulus[i..],
        None => return Some(0),
    };
    let lead = significant[0];
    Some((significant.len() - 1) * 8 + (8 - lead.leading_zeros() as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3d_der_refuses_truncated_and_trailing_input() {
        assert!(classify_pkcs8(&[]).is_none());
        assert!(classify_pkcs8(&[0x30, 0x05, 0x02, 0x01]).is_none());
        assert!(classify_pkcs8(&[0x30, 0x00, 0x00]).is_none());
        assert!(classify_pkcs8(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]).is_none());
        assert!(rsa_modulus_bits(&[0x30, 0x03, 0x02, 0x01, 0x00]).is_none());
    }

    #[test]
    fn p3d_der_reads_a_modulus_bit_length() {
        // SEQUENCE { INTEGER 0, INTEGER 0x00 0x81 0x00 (16 bits), seven INTEGER 1 }.
        let mut body = vec![0x02, 0x01, 0x00, 0x02, 0x03, 0x00, 0x81, 0x00];
        for _ in 0..7 {
            body.extend_from_slice(&[0x02, 0x01, 0x01]);
        }
        let mut der = vec![0x30, body.len() as u8];
        der.extend_from_slice(&body);
        assert_eq!(rsa_modulus_bits(&der), Some(16));
    }
}
