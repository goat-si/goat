//! Infallible HMAC-SHA256 construction.
//!
//! `Hmac::<Sha256>::new_from_slice` accepts every key length but returns a `Result`. RFC 2104
//! defines the key as hashed when longer than the 64-byte SHA-256 block and zero-padded to the
//! block otherwise; doing that here and calling the fixed-size `KeyInit::new` gives the same MAC
//! without a fallible call.

use hmac::Hmac;
use hmac::digest::KeyInit;
use sha2::{Digest, Sha256};

pub(crate) type HmacSha256 = Hmac<Sha256>;

/// An HMAC-SHA256 keyed with `key` of any length (RFC 2104 key reduction).
pub(crate) fn hmac_sha256(key: &[u8]) -> HmacSha256 {
    let mut block = hmac::digest::Key::<HmacSha256>::default();
    if key.len() > block.len() {
        let digest = Sha256::digest(key);
        for (slot, byte) in block.iter_mut().zip(digest.iter()) {
            *slot = *byte;
        }
    } else {
        for (slot, byte) in block.iter_mut().zip(key.iter()) {
            *slot = *byte;
        }
    }
    <HmacSha256 as KeyInit>::new(&block)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmac::Mac;

    #[test]
    fn matches_new_from_slice_for_every_key_length_class() {
        for len in [0usize, 1, 32, 63, 64, 65, 200] {
            let key: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
            let mut ours = hmac_sha256(&key);
            ours.update(b"goat2 gateway message");
            let mut reference = <HmacSha256 as Mac>::new_from_slice(&key).expect("any key length");
            reference.update(b"goat2 gateway message");
            assert_eq!(
                ours.finalize().into_bytes(),
                reference.finalize().into_bytes(),
                "key length {len}"
            );
        }
    }
}
