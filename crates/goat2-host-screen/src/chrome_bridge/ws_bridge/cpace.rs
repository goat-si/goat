//! CPace over Ristretto255 with SHA-512 (draft-irtf-cfrg-cpace-14), responder side: a short code becomes a strong key,
//! and a peer that does not know the code gets one guess per run and nothing to test offline.

use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use curve25519_dalek::traits::IsIdentity as _;
use sha2::{Digest as _, Sha512};
use zeroize::Zeroizing;

pub(super) struct Cpace<'a> {
    pub(super) code: &'a [u8],
    pub(super) channel: &'a [u8],
    pub(super) sid: &'a [u8],
    pub(super) ada: &'a [u8],
    pub(super) adb: &'a [u8],
}

/// The draft's `lv_cat`: each part after its LEB128 length.
fn lv_cat(parts: &[&[u8]]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(256));
    for part in parts {
        let mut len = part.len();
        while len >= 0x80 {
            out.push((len & 0x7f) as u8 | 0x80);
            len >>= 7;
        }
        out.push(len as u8);
        out.extend_from_slice(part);
    }
    out
}

pub(super) fn generator(input: &Cpace<'_>) -> RistrettoPoint {
    let dsi: &[u8] = b"CPaceRistretto255";
    // Pads the code to fill SHA-512's first 128-byte block (draft section 7.1).
    let pad = [0u8; 127];
    let pad = &pad[..127usize.saturating_sub(lv_cat(&[dsi, input.code]).len())];
    let hash = Sha512::digest(lv_cat(&[dsi, input.code, pad, input.channel, input.sid]).as_slice());
    RistrettoPoint::from_uniform_bytes(&hash.into())
}

/// The responder's share and key. None for a share that is no group element or gives the identity.
pub(super) fn respond(
    input: &Cpace<'_>,
    yb: &Scalar,
    ya: &[u8],
) -> Option<([u8; 32], Zeroizing<[u8; 64]>)> {
    let peer = CompressedRistretto::from_slice(ya).ok()?.decompress()?;
    let share = (generator(input) * yb).compress().to_bytes();
    let key = key(input, &(peer * yb), ya, &share)?;
    Some((share, key))
}

/// Both sides' key. None when the shared point is the identity.
pub(super) fn key(
    input: &Cpace<'_>,
    shared: &RistrettoPoint,
    ya: &[u8],
    yb: &[u8],
) -> Option<Zeroizing<[u8; 64]>> {
    if shared.is_identity() {
        return None;
    }
    let shared = Zeroizing::new(shared.compress().to_bytes());
    let transcript = [
        b"CPaceRistretto255_ISK",
        input.sid,
        shared.as_slice(),
        ya,
        input.ada,
        yb,
        input.adb,
    ];
    Some(Zeroizing::new(
        Sha512::digest(lv_cat(&transcript).as_slice()).into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes<const N: usize>(text: &str) -> [u8; N] {
        std::array::from_fn(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
    }

    /// Draft appendix B.3, and the inputs of B.3.11 that must abort.
    #[test]
    fn answers_the_draft_vector_and_refuses_invalid_shares() {
        let sid: [u8; 16] = bytes("7e4b4791d6a8ef019b936c79fb7f2c57");
        let input = Cpace {
            code: b"Password",
            channel: b"oc\x0bB_responder\x0bA_initiator",
            sid: &sid,
            ada: b"ADa",
            adb: b"ADb",
        };
        let yb = Scalar::from_bytes_mod_order(bytes(
            "d2316b454718c35362d83d69df6320f38578ed5984651435e2949762d900b80d",
        ));
        let ya: [u8; 32] =
            bytes("d40fb265a7abeaee7939d91a585fe59f7053f982c296ec413c624c669308f87a");
        let (share, key) = respond(&input, &yb, &ya).unwrap();
        assert_eq!(
            share,
            bytes::<32>("08bcf6e9777a9c313a3db6daa510f2d398403319c2341bd506a92e672eb7e307")
        );
        assert_eq!(
            *key,
            bytes::<64>(
                "4c5469a16b2364c4b944ebc1a79e51d1674ad47db26e8718154f59faebfaa52d8346f30aa58377117eb20d527f2cbc5c76381f7fd372e89df8239f87f2e02ed1"
            )
        );
        let not_a_point: [u8; 32] =
            bytes("2b3c6b8c4f3800e7aef6864025b4ed79bd599117e427c41bd47d93d654b4a51c");
        for refused in [&not_a_point[..], &[0; 32], &ya[..31]] {
            assert!(respond(&input, &yb, refused).is_none());
        }
    }
}
