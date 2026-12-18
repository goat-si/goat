//! Phone-side service cores ported from the Go mobile library (deleted in mobile Pen L3-B; Go oracle `pen/internal/phoneoracle`): sleep ingress v2
//! ([sleep]) and the offline trust outbox v3 ([outbox]).
//!
//! [sleep] and [outbox] are pure logic: no I/O and no wall clock. Callers pass the time (`now_ms`, Unix milliseconds) and,
//! for vectors and tests only, an [Entropy] source; the plain functions use the OS CSPRNG. Every
//! byte layout and exported JSON state is byte-compatible with the Go implementation.
//!
//! The L2-A services (pairing, account sign-in and admission, the account room, push) do network I/O:
//!
//! - [pairing]: the service invite pairing handle (`ServicePair`: ordered HTTP/1.1 over the framed pairing stream,
//!   8 MiB answers, 202 then a long poll), the pairing exchange and the probe that recovers a lost 200.
//! - [login]: device login start, poll and slow down, the Apple exchange, and the account phone admission entry point.
//! - [room]: the room key fetched over a framed listed stream (memory only) and the account room's encrypted presence.
//! - [push]: push device registration and the silent badge sync payload.
//!
//! No secret (room key, entitlement, push token, assertion, device code) is ever written to a log, an error text or a
//! `Debug` output. The buffers this crate owns that hold one (request bodies, bridge JSON, parsed wire strings, the
//! room's keys) are zeroized when dropped; transient copies inside serde_json, hyper and the TLS stack are not.
//!
//! The phone's HTTP side of Pen (L2-B), ported from the Go mobile bridge:
//!
//! - [tunnel_v2]: the relay's multiplexed client tunnel (`GET /v2/tunnel/<nodeId>`), falling back to a
//!   `/v1/client/<nodeId>` socket where the relay answers 404.
//! - [http_pool]: HTTP/1.1 keep-alive sessions over Pen byte streams, at most 2 live and 1 idle per node key, and the
//!   fetch-to-file and upload exchanges built on them.
//! - [owner_gen]: owner generations, so work made with a signed-out phone key never touches a newer key's work.
//! - [media_proxy]: the loopback Range proxy native players stream from.
//!
//! These four run on the caller's tokio runtime and never start a thread of their own.

mod common;
pub mod http_pool;
pub mod login;
pub mod media_proxy;
pub mod outbox;
pub mod owner_gen;
pub mod pairing;
pub mod push;
pub mod room;
pub mod sleep;
pub mod tunnel_v2;

pub use common::{BoxFuture, Cancel, ClockReading, SvcClock, SystemSvcClock, ct_eq};
pub(crate) use common::{lock, random_token};

use std::io;
use std::marker::PhantomData;

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::{PublicKey, SecretKey};
use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::pen::identity::fill_random;

/// Length of an uncompressed SEC 1 P-256 public key (`0x04 | x | y`).
pub const P256_UNCOMPRESSED_LEN: usize = 65;
/// AES-256-GCM nonce length.
pub const GCM_NONCE_LEN: usize = 12;
/// AES-256-GCM tag length.
pub const GCM_TAG_LEN: usize = 16;

/// The randomness source failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("svc: randomness source failed")]
pub struct EntropyError;

/// A source of random bytes. Production code uses [OsEntropy] (through the functions without an
/// `_with_entropy` suffix); a deterministic implementation exists only in tests, to pin vectors.
pub trait Entropy {
    /// Fill `buf` completely or fail.
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError>;
}

/// The operating system CSPRNG.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        fill_random(buf).map_err(|_| EntropyError)
    }
}

type HmacSha256 = Hmac<Sha256>;

fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let Ok(mut mac) = <HmacSha256 as Mac>::new_from_slice(key) else {
        unreachable!("HMAC accepts any key length");
    };
    for part in parts {
        mac.update(part);
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&mac.finalize().into_bytes());
    out
}

/// RFC 5869 HKDF-SHA256 with a 32-byte output (one expand block), as Go's
/// `hkdf.Key(sha256.New, ikm, salt, info, 32)`. An empty salt is the same as 32 zero bytes (HMAC
/// pads its key with zeros), as in Go.
pub(crate) fn hkdf_sha256_32(ikm: &[u8], salt: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let prk = hmac_sha256(salt, &[ikm]);
    hmac_sha256(prk.as_ref(), &[info, &[1u8]])
}

/// A P-256 private key from exactly 32 big-endian bytes in `[1, n)` (Go
/// `ecdh.P256().NewPrivateKey`). Shorter input is refused here: `SecretKey::from_slice` would
/// left-pad it.
pub(crate) fn p256_secret(bytes: &[u8]) -> Option<SecretKey> {
    if bytes.len() != 32 {
        return None;
    }
    SecretKey::from_slice(bytes).ok()
}

/// A P-256 public key from exactly 65 bytes of uncompressed SEC 1 encoding on the curve, not the
/// identity (Go `ecdh.P256().NewPublicKey`). Compressed points are refused.
pub(crate) fn p256_public(bytes: &[u8]) -> Option<PublicKey> {
    if bytes.len() != P256_UNCOMPRESSED_LEN || bytes[0] != 0x04 {
        return None;
    }
    PublicKey::from_sec1_bytes(bytes).ok()
}

/// The uncompressed SEC 1 encoding of a public key.
pub(crate) fn p256_uncompressed(key: &PublicKey) -> [u8; P256_UNCOMPRESSED_LEN] {
    let point = key.as_affine().to_sec1_point(false);
    let mut out = [0u8; P256_UNCOMPRESSED_LEN];
    out.copy_from_slice(point.as_bytes());
    out
}

/// The ECDH shared secret: the x coordinate of `secret * public` (Go `PrivateKey.ECDH`).
pub(crate) fn p256_ecdh(secret: &SecretKey, public: &PublicKey) -> Zeroizing<[u8; 32]> {
    let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), public.as_affine());
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(shared.raw_secret_bytes());
    out
}

/// A fresh P-256 key from 32 random bytes; a candidate outside `[1, n)` (probability about 2^-32)
/// is drawn again, a bounded number of times.
pub(crate) fn p256_generate(entropy: &mut dyn Entropy) -> Result<SecretKey, EntropyError> {
    for _ in 0..16 {
        let mut candidate = Zeroizing::new([0u8; 32]);
        entropy.fill(candidate.as_mut())?;
        if let Some(key) = p256_secret(candidate.as_ref()) {
            return Ok(key);
        }
    }
    Err(EntropyError)
}

/// AES-256-GCM seal: returns `ciphertext | tag`.
pub(crate) fn gcm_seal(
    key: &[u8; 32],
    nonce: &[u8; GCM_NONCE_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> Vec<u8> {
    let cipher = Aes256Gcm::new(key.into());
    let Ok(sealed) = cipher.encrypt(
        nonce.into(),
        Payload {
            msg: plaintext,
            aad,
        },
    ) else {
        unreachable!("AES-GCM sealing is infallible for inputs under 64 GiB");
    };
    sealed
}

/// AES-256-GCM open of `ciphertext | tag`; `None` when the tag does not verify.
pub(crate) fn gcm_open(
    key: &[u8; 32],
    nonce: &[u8],
    aad: &[u8],
    sealed: &[u8],
) -> Option<Zeroizing<Vec<u8>>> {
    let nonce: &[u8; GCM_NONCE_LEN] = nonce.try_into().ok()?;
    let cipher = Aes256Gcm::new(key.into());
    cipher
        .decrypt(nonce.into(), Payload { msg: sealed, aad })
        .ok()
        .map(Zeroizing::new)
}

/// A serde_json formatter that escapes strings like Go's `encoding/json` (`json.Marshal`):
/// `<`, `>`, `&`, U+2028 and U+2029 become `\u003c`, `\u003e`, `\u0026`, `\u2028`, `\u2029`.
/// Control characters already match (`\b \f \n \r \t`, else `\u00XX` in lowercase hex).
struct GoJsonFormatter;

impl serde_json::ser::Formatter for GoJsonFormatter {
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        let mut start = 0;
        for (i, c) in fragment.char_indices() {
            let escaped: &[u8] = match c {
                '<' => b"\\u003c",
                '>' => b"\\u003e",
                '&' => b"\\u0026",
                '\u{2028}' => b"\\u2028",
                '\u{2029}' => b"\\u2029",
                _ => continue,
            };
            writer.write_all(&fragment.as_bytes()[start..i])?;
            writer.write_all(escaped)?;
            start = i + c.len_utf8();
        }
        writer.write_all(&fragment.as_bytes()[start..])
    }
}

/// Serializes `value` to the exact bytes Go's `json.Marshal` writes for the same struct (compact,
/// struct field order, Go string escaping). The buffer is zeroized on drop: states hold keys.
pub(crate) fn to_go_json<T: Serialize>(value: &T) -> Result<Zeroizing<Vec<u8>>, serde_json::Error> {
    // Size first, then write into an exact allocation: a growing Vec would leave unzeroized copies of
    // the secret bytes behind in the buffers it reallocates away from.
    let mut counter = ByteCounter(0);
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut counter,
        GoJsonFormatter,
    ))?;
    let mut out = Zeroizing::new(Vec::with_capacity(counter.0));
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut *out,
        GoJsonFormatter,
    ))?;
    Ok(out)
}

struct ByteCounter(usize);

impl io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Deserializes `T` only from a JSON object. Serde's derived structs also accept a positional
/// array, which Go's decoder refuses.
pub(crate) struct MapOnly<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for MapOnly<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = T;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map))
            }
        }
        d.deserialize_map(ObjectVisitor(PhantomData)).map(MapOnly)
    }
}

/// A JSON array of at most `max` objects (`null`: empty), each decoded as `T`. The bound is
/// enforced while decoding, so a large body of small items is refused before it is materialized.
fn bounded_objects<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
    max: usize,
) -> Result<Vec<T>, D::Error> {
    struct Items<T> {
        max: usize,
        _item: PhantomData<T>,
    }
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Items<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "an array of at most {} objects or null", self.max)
        }
        fn visit_none<E: serde::de::Error>(self) -> Result<Vec<T>, E> {
            Ok(Vec::new())
        }
        fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Vec<T>, D2::Error> {
            d.deserialize_seq(self)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            while let Some(MapOnly(item)) = seq.next_element::<MapOnly<T>>()? {
                if out.len() == self.max {
                    return Err(serde::de::Error::custom("too many items"));
                }
                out.push(item);
            }
            Ok(out)
        }
    }
    d.deserialize_option(Items {
        max,
        _item: PhantomData,
    })
}

/// [bounded_objects] with the relay batch and queue bound (256).
pub(crate) fn objects_max_256<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    bounded_objects(d, 256)
}

/// [bounded_objects] with the replay record bound (4096).
pub(crate) fn objects_max_4096<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    bounded_objects(d, 4096)
}

/// Deserializes an optional string straight into a zeroizing buffer.
pub(crate) fn secret_string<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Zeroizing<String>>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.map(Zeroizing::new))
}

/// Serde for byte fields that Go encodes as padded standard base64 (`[]byte`). JSON `null`
/// decodes to empty, as Go decodes it to a nil slice. The encoded string is zeroized.
pub(crate) mod go_bytes {
    use super::*;

    pub fn serialize<S: Serializer>(bytes: &Zeroizing<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        let encoded = Zeroizing::new(STANDARD.encode(bytes.as_slice()));
        s.serialize_str(&encoded)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Zeroizing<Vec<u8>>, D::Error> {
        let encoded = secret_string(d)?;
        match encoded {
            None => Ok(Zeroizing::new(Vec::new())),
            Some(s) => STANDARD
                .decode(s.as_bytes())
                .map(Zeroizing::new)
                .map_err(|_| serde::de::Error::custom("invalid base64")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
            .collect()
    }

    #[test]
    fn hkdf_matches_rfc5869_case_1_first_block() {
        // RFC 5869 A.1: IKM 22 x 0x0b, salt 000102..0c, info f0..f9; OKM starts with this block.
        let okm = hkdf_sha256_32(
            &[0x0b; 22],
            &unhex("000102030405060708090a0b0c"),
            &unhex("f0f1f2f3f4f5f6f7f8f9"),
        );
        assert_eq!(
            okm.as_ref(),
            unhex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf").as_slice()
        );
    }

    #[test]
    fn go_json_escapes_like_encoding_json() {
        let out =
            to_go_json(&serde_json::json!({"a": "x<y>&z\u{2028}\u{2029}\u{8}\u{c}\n\u{1f}é"}))
                .expect("json");
        assert_eq!(
            std::str::from_utf8(&out).expect("utf8"),
            r#"{"a":"x\u003cy\u003e\u0026z\u2028\u2029\b\f\n\u001fé"}"#
        );
    }

    #[test]
    fn p256_parsers_refuse_what_go_refuses() {
        assert!(p256_secret(&[0u8; 32]).is_none(), "zero scalar");
        assert!(p256_secret(&[0xff; 32]).is_none(), "scalar >= n");
        assert!(
            p256_secret(&[1u8; 31]).is_none(),
            "31 bytes would be left-padded by from_slice"
        );
        let key = p256_secret(&[1u8; 32]).expect("valid scalar");
        let public = p256_uncompressed(&key.public_key());
        assert_eq!(public[0], 4);
        assert!(p256_public(&public).is_some());
        let compressed = key.public_key().as_affine().to_sec1_point(true);
        assert!(
            p256_public(compressed.as_bytes()).is_none(),
            "compressed point"
        );
        let mut off_curve = public;
        off_curve[64] ^= 1;
        assert!(p256_public(&off_curve).is_none(), "point off the curve");
    }
}
